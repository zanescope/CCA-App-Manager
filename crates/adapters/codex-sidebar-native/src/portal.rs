//! The trusted preload submits a replacement only after an explicit confirmation.
//! The native module owns the destination, validation and guarded commit.
use connections::{
    vault::SystemVault, Client as ConnectionClient, EndpointPolicy, ProviderProfile,
};
use serde::Deserialize;
use serde_json::{json, Value};
use workbench::{coordinator::OperationCoordinator, PortalProbeKind, PortalProbeResult};
use zeroize::Zeroizing;

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum PortalClient {
    Codex,
    Claude,
    Antigravity,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Command {
    portal_client: PortalClient,
    action: Action,
    reason: Option<String>,
    submission: Option<Submission>,
    route: Option<LiveRoute>,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Action {
    Setup,
    Standby,
    Replace,
    Balance,
    Verification,
    Policy,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    revision: String,
    key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BuildFlavor {
    flavor_id: String,
    allowed_endpoint_hosts: Vec<String>,
    default_preset_id: Option<String>,
    presets: Vec<Preset>,
    client_portal: Option<Portal>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Portal {
    display_name: String,
    clients: Clients,
}
#[derive(Deserialize)]
struct Clients {
    codex: bool,
    claude: bool,
    antigravity: bool,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Preset {
    id: String,
    #[serde(default)]
    clients: Vec<String>,
    base_url: String,
    model: String,
    sonnet_model: Option<String>,
    opus_model: Option<String>,
    haiku_model: Option<String>,
    subagent_model: Option<String>,
    wire_protocol: Option<String>,
}
#[derive(Deserialize)]
struct Account {
    balance: Option<Balance>,
    validation: Option<Endpoint>,
}
#[derive(Deserialize)]
struct Balance {
    endpoint: Endpoint,
}
#[derive(Deserialize)]
struct Endpoint {
    url: String,
}

// A receipt is scoped to one plugin, validation policy, effective gateway and key.
// Never reuse the balance identity: it includes the slot and transaction revision.
struct Verification<'a> {
    vault: &'a dyn connections::vault::CredentialVault,
    slot: String,
}
impl<'a> Verification<'a> {
    fn new(
        vault: &'a dyn connections::vault::CredentialVault,
        flavor: &str,
        client: &str,
        check: &str,
    ) -> Self {
        let scope = tx_engine::sha256_hex(
            format!("portal-verification-v1\0{flavor}\0{client}\0{check}").as_bytes(),
        );
        Self {
            vault,
            slot: format!("portal-verification-{scope}"),
        }
    }
    fn receipt(url: &url::Url, key: &str) -> String {
        let fingerprint = tx_engine::sha256_hex(key.as_bytes());
        format!(
            "{}:{}",
            fingerprint,
            tx_engine::sha256_hex(url.as_str().trim_end_matches('/').as_bytes())
        )
    }
    fn matches(&self, url: &url::Url, key: &str) -> bool {
        self.vault
            .get(&self.slot)
            .ok()
            .flatten()
            .is_some_and(|v| v.as_slice() == Self::receipt(url, key).as_bytes())
    }
    fn remember(&self, url: &url::Url, key: &str) {
        // A failed receipt write must never undo a committed credential.
        let _ = self
            .vault
            .put(&self.slot, Self::receipt(url, key).as_bytes());
    }
    fn revoke(&self, key: &str) {
        let prefix = format!("{}:", tx_engine::sha256_hex(key.as_bytes()));
        if self
            .vault
            .get(&self.slot)
            .ok()
            .flatten()
            .is_some_and(|v| v.as_slice().starts_with(prefix.as_bytes()))
        {
            let _ = self.vault.remove(&self.slot);
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveRoute {
    gateway: String,
    key: Option<String>,
    fingerprint: Option<String>,
}

fn effective_gateway(client: PortalClient, profile: &ProviderProfile) -> Option<url::Url> {
    let base = profile.base_url.trim_end_matches('/');
    let bare = base.strip_suffix("/v1").unwrap_or(base);
    let gateway = match client {
        PortalClient::Codex => format!("{bare}/v1"),
        PortalClient::Claude => bare.to_owned(),
        PortalClient::Antigravity if profile.wire_protocol.as_deref() == Some("genai") => {
            base.strip_suffix("/v1beta").unwrap_or(base).to_owned()
        }
        PortalClient::Antigravity if url::Url::parse(base).ok()?.path() == "/" => {
            format!("{base}/v1")
        }
        PortalClient::Antigravity => base.to_owned(),
    };
    url::Url::parse(&gateway).ok()
}

pub(super) fn execute(cmd: Command) -> Value {
    if cmd.action == Action::Policy {
        return json!(env!("CCA_NATIVE_POLICY"));
    }
    run(cmd).unwrap_or(Value::Null)
}
fn run(cmd: Command) -> Option<Value> {
    let (flavor, account): (BuildFlavor, Account) =
        serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/policy.json"))).ok()?;
    let portal = flavor.client_portal.as_ref()?;
    let client = cmd.portal_client;
    let (app, name, enabled) = match client {
        PortalClient::Codex => (ConnectionClient::Codex, "codex", portal.clients.codex),
        PortalClient::Claude => (
            ConnectionClient::ClaudeDesktop,
            "claude",
            portal.clients.claude,
        ),
        PortalClient::Antigravity => (
            ConnectionClient::Antigravity,
            "antigravity",
            portal.clients.antigravity,
        ),
    };
    if !enabled
        || flavor
            .flavor_id
            .eq_ignore_ascii_case(workbench::default_flavor_id())
    {
        return None;
    }
    let policy = EndpointPolicy {
        allow_custom_endpoints: false,
        allowed_hosts: flavor.allowed_endpoint_hosts.iter().cloned().collect(),
        codex_provider_name: Some(portal.display_name.clone()),
    };
    let shared = tx_engine::SharedStateRoot::default_persistent().ok()?;
    let privacy = workbench::PrivacyMode::new(shared.base_dir());
    let state = OperationCoordinator::new(
        shared,
        workbench::path_guard::PathGuard::new(),
        workbench::audit_store::AuditStore::open(
            workbench::audit_store::AuditStore::default_log_path().ok()?,
        ),
        flavor.flavor_id.clone(),
    )
    .with_antigravity_route_mirror(portal.clients.antigravity);
    let endpoint = &account.balance.as_ref()?.endpoint.url;
    let base = url::Url::parse(endpoint).ok()?;
    let validation = account
        .validation
        .filter(|v| same_origin(&base, &v.url))
        .map(|v| v.url);
    let runtime = || {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .ok()
    };
    let proof = Verification::new(
        &SystemVault,
        &flavor.flavor_id,
        name,
        validation.as_deref().unwrap_or(endpoint),
    );
    if cmd.action == Action::Verification {
        let live = cmd.route?;
        let url = url::Url::parse(&live.gateway).ok()?;
        if url.scheme() != "https"
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.origin() != base.origin()
        {
            return None;
        }
        let raw = Zeroizing::new(live.key.unwrap_or_default());
        let saved;
        let key = if let Some(fingerprint) = live.fingerprint {
            if !matches!(client, PortalClient::Claude) || !raw.is_empty() {
                return None;
            }
            saved = state
                .profile_balance_credential(app, None, endpoint, &policy, &SystemVault)
                .ok()??;
            if tx_engine::sha256_hex(saved.key().as_bytes()) != fingerprint {
                return None;
            }
            saved.key()
        } else {
            raw.as_str()
        };
        if key.is_empty()
            || key.len() > 2048
            || !key.bytes().all(|b| b.is_ascii_graphic())
            || key.starts_with("__sealed__:")
        {
            return None;
        }
        if proof.matches(&url, key) {
            return Some(json!("valid"));
        }
        // Only the compiled same-origin validation endpoint may receive the
        // credential. Neither the renderer nor a config file can pick a URL.
        let check = validation.as_ref()?;
        let result = runtime()?.block_on(workbench::probe_portal_account(
            check,
            key,
            PortalProbeKind::KeyValidation,
        ));
        return Some(json!(match result {
            PortalProbeResult::KeyAccepted => {
                proof.remember(&url, key);
                "verified"
            }
            PortalProbeResult::AuthRejected => {
                proof.revoke(key);
                "invalid"
            }
            _ => "unverified",
        }));
    }
    if cmd.action == Action::Balance {
        let rt = runtime()?;
        let resolve = || {
            if privacy.read().ok()? {
                return None;
            }
            let credential = state
                .profile_balance_credential(app, None, endpoint, &policy, &SystemVault)
                .ok()??;
            (!privacy.read().ok()?).then_some(credential)
        };
        let credential = resolve()?;
        let current = || resolve().is_some_and(|v| v.identity() == credential.identity());
        let reason = [
            "startup", "timer", "open", "focus", "switch", "manual", "turn",
        ]
        .into_iter()
        .find(|&r| Some(r) == cmd.reason.as_deref())
        .unwrap_or("auto");
        let result = rt.block_on(workbench::probe_portal_account(
            endpoint,
            credential.key(),
            PortalProbeKind::PluginBalance {
                client: name,
                reason,
            },
        ));
        if !current() {
            return None;
        }
        let amount = match result {
            PortalProbeResult::Balance { amount_cny } => Some(amount_cny),
            PortalProbeResult::AuthRejected => {
                let validation = validation?;
                let rejected = rt.block_on(workbench::probe_portal_account(
                    &validation,
                    credential.key(),
                    PortalProbeKind::KeyValidation,
                ));
                if rejected == PortalProbeResult::AuthRejected && current() {
                    proof.revoke(credential.key());
                    return Some(json!({"keyStatus":"invalid"}));
                }
                return None;
            }
            _ => None,
        };
        return Some(json!({"identity":credential.identity(),"amountCny":amount}));
    }
    let setup = cmd.action == Action::Setup;
    let Ok(target) = state.portal_key_target(app, &policy, &SystemVault) else {
        return Some(json!("changed"));
    };
    if setup != target.profile().is_none() {
        return Some(json!("changed"));
    }
    let profile = target
        .profile()
        .cloned()
        .or_else(|| preset(&flavor, client))?;
    let base = url::Url::parse(&profile.base_url).ok()?;
    if base.scheme() != "https"
        || !base.username().is_empty()
        || base.password().is_some()
        || !same_origin(&base, endpoint)
    {
        return None;
    }
    // Antigravity selects a saved route in the language server, independently
    // of the file slot. Its main process checks the effective slot.
    if !setup
        && !matches!(app, ConnectionClient::Antigravity)
        && target.live() != (cmd.action == Action::Replace)
    {
        return Some(json!("changed"));
    }
    let Some(submission) = cmd.submission else {
        return Some(json!({"revision": target.revision()}));
    };
    let key = Zeroizing::new(submission.key);
    if submission.revision != target.revision() {
        return Some(json!("changed"));
    }
    if key.is_empty() || key.len() > 2048 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Some(json!("invalid"));
    }
    let key = key.as_str();
    let rt = runtime()?;
    let accepted = rt.block_on(async {
        if let Some(url) = &validation {
            return workbench::probe_portal_account(url, key, PortalProbeKind::KeyValidation).await;
        }
        let protocol = match app {
            ConnectionClient::ClaudeDesktop => "anthropic",
            ConnectionClient::Antigravity if profile.wire_protocol.as_deref() == Some("genai") => {
                "gemini"
            }
            _ => "openai",
        };
        match workbench::verification::verify_endpoint_models_with_redirects(
            profile.base_url.clone(),
            key.to_owned(),
            protocol.into(),
            false,
            Some(app),
            &state,
        )
        .await
        .map(|r| r.auth_evidence)
        {
            Ok(workbench::AuthEvidence::ValidModelList) => PortalProbeResult::KeyAccepted,
            Ok(workbench::AuthEvidence::AuthRejected) => PortalProbeResult::AuthRejected,
            _ => PortalProbeResult::Unavailable,
        }
    });
    match accepted {
        PortalProbeResult::KeyAccepted => {}
        PortalProbeResult::AuthRejected => {
            proof.revoke(key);
            return Some(json!("invalid"));
        }
        PortalProbeResult::PermissionDenied => return Some(json!("denied")),
        _ => return Some(json!("unverified")),
    }
    let result = state.apply_portal_key(app, &target, &profile, key, &policy, &SystemVault);
    if result.is_ok() {
        if let Some(url) = effective_gateway(client, &profile) {
            proof.remember(&url, key);
        }
    }
    Some(json!(match result {
        Ok(true) if setup => "saved",
        Ok(true) => "replaced",
        Ok(false) => "reload",
        Err(_) => "changed",
    }))
}

fn preset(flavor: &BuildFlavor, client: PortalClient) -> Option<ProviderProfile> {
    let name = match client {
        PortalClient::Claude => "claude-desktop",
        PortalClient::Codex => "codex",
        PortalClient::Antigravity => "antigravity",
    };
    let mut choices = flavor
        .presets
        .iter()
        .filter(|p| p.clients.is_empty() || p.clients.iter().any(|c| c == name));
    let eligible = choices.clone();
    let first = choices.next()?;
    let p = if choices.next().is_none() {
        first
    } else if let Some(default) = eligible
        .clone()
        .find(|p| Some(&p.id) == flavor.default_preset_id.as_ref())
    {
        default
    } else if matches!(client, PortalClient::Antigravity) {
        // Same initial protocol as the workbench, only when unambiguous.
        let mut openai =
            eligible.filter(|p| p.wire_protocol.as_deref().unwrap_or("openai") == "openai");
        let p = openai.next()?;
        if openai.next().is_some() {
            return None;
        }
        p
    } else {
        return None;
    };
    Some(ProviderProfile {
        base_url: p.base_url.clone(),
        model: p.model.clone(),
        sonnet_model: p.sonnet_model.clone(),
        opus_model: p.opus_model.clone(),
        haiku_model: p.haiku_model.clone(),
        subagent_model: p.subagent_model.clone(),
        wire_protocol: p.wire_protocol.clone(),
    })
}

fn same_origin(base: &url::Url, endpoint: &str) -> bool {
    url::Url::parse(endpoint).is_ok_and(|url| {
        url.origin() == base.origin() && url.username().is_empty() && url.password().is_none()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct TestVault(std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>);
    impl connections::vault::CredentialVault for TestVault {
        fn get(
            &self,
            id: &str,
        ) -> Result<Option<connections::SecretBytes>, connections::ConnectionError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(id)
                .cloned()
                .map(connections::SecretBytes::new))
        }
        fn put(&self, id: &str, value: &[u8]) -> Result<(), connections::ConnectionError> {
            self.0.lock().unwrap().insert(id.to_owned(), value.to_vec());
            Ok(())
        }
        fn remove(&self, id: &str) -> Result<(), connections::ConnectionError> {
            self.0.lock().unwrap().remove(id);
            Ok(())
        }
    }

    #[test]
    fn verification_follows_the_gateway_across_restarts_but_not_rotations_or_rejections() {
        let vault = TestVault::default();
        let first = url::Url::parse("https://example.org/route/v1").unwrap();
        let other = url::Url::parse("https://example.org/other/v1").unwrap();
        let proof =
            |client| Verification::new(&vault, "brand", client, "https://example.org/check");
        for client in ["claude", "codex", "antigravity"] {
            assert!(!proof(client).matches(&first, "old"));
            proof(client).remember(&first, "old");
            assert!(proof(client).matches(&first, "old"));
            assert!(!proof(client).matches(&first, "new"));
            assert!(!proof(client).matches(&other, "old"));
            assert!(!proof("other").matches(&first, "old"));
            assert!(
                !Verification::new(&vault, "brand", client, "https://example.org/v2/check")
                    .matches(&first, "old")
            );
            proof(client).remember(&first, "new");
            proof(client).revoke("old");
            assert!(proof(client).matches(&first, "new"));
            assert!(!proof(client).matches(&first, "old"));
            proof(client).revoke("new");
            assert!(!proof(client).matches(&first, "new"));
        }
    }

    #[test]
    fn installer_policy_and_native_preset_selection_agree() {
        let _: (BuildFlavor, Account) =
            serde_json::from_slice(include_bytes!(concat!(env!("OUT_DIR"), "/policy.json")))
                .unwrap();
        let mut flavor: BuildFlavor = serde_json::from_value(json!({
            "flavorId":"test", "allowedEndpointHosts":["example.org"],
            "presets":[
                {"id":"one","clients":["antigravity"],"baseUrl":"https://example.org","model":"a","wireProtocol":"genai"},
                {"id":"two","clients":["antigravity"],"baseUrl":"https://example.org","model":"b","wireProtocol":"openai"}
            ]
        })).unwrap();
        assert!(preset(&flavor, PortalClient::Codex).is_none());
        assert_eq!(
            preset(&flavor, PortalClient::Antigravity).unwrap().model,
            "b"
        );
        flavor.default_preset_id = Some("one".into());
        assert_eq!(
            preset(&flavor, PortalClient::Antigravity).unwrap().model,
            "a"
        );
        let origin = url::Url::parse("https://example.org/api").unwrap();
        assert!(!same_origin(&origin, "https://example.org:444/models"));
        assert!(!same_origin(&origin, "https://user@example.org/models"));
        assert!(same_origin(&origin, "https://example.org/models"));
    }

    #[test]
    fn reject_renderer_supplied_credentials_endpoints_and_unknown_actions() {
        for extra in [
            json!({"url":"https://example.org"}),
            json!({"key":"x"}),
            json!({"action":"run"}),
        ] {
            let mut command = json!({"portalClient":"codex","action":"setup"});
            command
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            assert!(serde_json::from_value::<Command>(command).is_err());
        }
        let policy =
            serde_json::from_value(json!({"portalClient":"claude","action":"policy"})).unwrap();
        assert_eq!(execute(policy), json!(env!("CCA_NATIVE_POLICY")));
    }
}
