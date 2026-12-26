//! The trusted preload submits a replacement only after an explicit confirmation.
//! The native module owns the destination, validation and guarded commit.
use connections::{
    vault::{CredentialVault, SystemVault},
    Client as ConnectionClient, EndpointPolicy, ProviderProfile,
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
    operation: Option<Operation>,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Operation {
    Models,
    Apply,
    Discard,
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
    Resume,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Submission {
    revision: String,
    key: String,
    models: Option<ModelSettings>,
    #[serde(default)]
    keep: bool,
}

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct ModelSettings {
    model: String,
    sonnet: Option<String>,
    opus: Option<String>,
    haiku: Option<String>,
    subagent: Option<String>,
}

// Only the encrypted credential store holds a pending key. Never stage the
// endpoint, auth protocol or client files supplied by a renderer.
#[derive(serde::Serialize, Deserialize)]
struct Pending {
    binding: String,
    id: String,
    owner: u32,
    key: String,
    models: Option<ModelSettings>,
}
impl Drop for Pending {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.key);
    }
}
impl Pending {
    fn read(vault: &dyn CredentialVault, slot: &str) -> Option<Option<Self>> {
        match vault.get(slot).ok()? {
            None => Some(None),
            Some(bytes) => serde_json::from_slice(bytes.as_slice()).ok().map(Some),
        }
    }
    fn revision(binding: &str, pending: Option<&Self>) -> String {
        match pending {
            Some(p) => tx_engine::sha256_hex(format!("{binding}/{}", p.id).as_bytes()),
            None => binding.to_owned(),
        }
    }
    fn owner_running(&self) -> bool {
        use windows_sys::Win32::{
            Foundation::{CloseHandle, GetLastError, ERROR_INVALID_PARAMETER},
            System::Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        };
        // A second launcher can run before the host takes its single-instance
        // lock. Do not apply a draft while its original process is still alive.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, self.owner);
            if handle.is_null() {
                return GetLastError() != ERROR_INVALID_PARAMETER;
            }
            let mut code = 0;
            let running = GetExitCodeProcess(handle, &mut code) == 0 || code == 259;
            CloseHandle(handle);
            running
        }
    }
}

impl ModelSettings {
    fn valid(name: &str) -> bool {
        !name.is_empty()
            && name.len() <= 256
            && !name.starts_with("sk-")
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-._:/+@[]".contains(&b))
    }

    fn apply(self, client: PortalClient, profile: &mut ProviderProfile) -> bool {
        let optional = [&self.sonnet, &self.opus, &self.haiku, &self.subagent];
        if !Self::valid(&self.model)
            || optional
                .into_iter()
                .flatten()
                .any(|m| !matches!(client, PortalClient::Claude) || !Self::valid(m))
        {
            return false;
        }
        profile.model = self.model;
        if matches!(client, PortalClient::Claude) {
            profile.sonnet_model = self.sonnet;
            profile.opus_model = self.opus;
            profile.haiku_model = self.haiku;
            profile.subagent_model = self.subagent;
        }
        true
    }

    fn display(
        client: PortalClient,
        profile: &ProviderProfile,
        key: Option<&str>,
    ) -> Option<Value> {
        let mut fields = json!({"model":profile.model});
        if matches!(client, PortalClient::Claude) {
            fields["sonnet"] = json!(profile.sonnet_model);
            fields["opus"] = json!(profile.opus_model);
            fields["haiku"] = json!(profile.haiku_model);
            fields["subagent"] = json!(profile.subagent_model);
        }
        if fields
            .as_object()?
            .values()
            .filter_map(Value::as_str)
            .any(|m| !Self::valid(m) || key.is_some_and(|k| !k.is_empty() && m.contains(k)))
        {
            return None;
        }
        Some(fields)
    }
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
    #[serde(default)]
    available_models: bool,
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
    let lock_file = shared.base_dir().join(format!("portal-edit-{name}.lock"));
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
    let pending_slot = format!("{}-pending", proof.slot);
    let pending = Pending::read(&SystemVault, &pending_slot)?;
    let draft = pending.as_ref();
    let resume = cmd.action == Action::Resume;
    if resume && draft.is_none_or(Pending::owner_running) {
        return Some(json!(if draft.is_some() { "deferred" } else { "none" }));
    }
    let applying = resume || cmd.operation == Some(Operation::Apply);
    let discard = cmd.operation == Some(Operation::Discard);
    let listing = cmd.operation == Some(Operation::Models);
    let setup = cmd.action == Action::Setup;
    let active = cmd.action == Action::Replace || resume;
    let picker = account.available_models && validation.is_some();
    let lock = || {
        let path = tx_engine::checked_path(&lock_file).ok()?;
        let guard = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(path)
            .ok()?;
        guard.try_lock().ok()?;
        let latest = Pending::read(&SystemVault, &pending_slot)?;
        (latest.as_ref().map(|p| &p.id) == draft.map(|p| &p.id)).then_some(guard)
    };
    if discard {
        if cmd.submission.as_ref()?.revision != draft?.id {
            return Some(json!("changed"));
        }
        let _guard = lock()?;
        SystemVault.remove(&pending_slot).ok()?;
        return Some(json!("discarded"));
    }
    if !resume && cmd.reason.as_deref() == Some("review") {
        let draft = draft?;
        let target = state.portal_key_target(app, &policy, &SystemVault).ok();
        let visible = !privacy.read().unwrap_or(true);
        let safe = |model: &&str| {
            visible
                && ModelSettings::valid(model)
                && [
                    target.as_ref().and_then(|t| t.saved_key()),
                    Some(draft.key.as_str()),
                ]
                .into_iter()
                .flatten()
                .all(|key| key.is_empty() || !model.contains(key))
        };
        let old = target
            .as_ref()
            .and_then(|t| t.profile())
            .map(|p| p.model.as_str())
            .filter(safe);
        let new = draft
            .models
            .as_ref()
            .map(|m| m.model.as_str())
            .or(old)
            .filter(safe);
        return Some(json!({"revision":draft.id,"current":old,"next":new,
            "changed":target.as_ref().is_none_or(|t|t.revision()!=draft.binding),
            "keyChanged":target.as_ref().and_then(|t|t.saved_key())!=Some(draft.key.as_str())}));
    }
    let Ok(target) = state.portal_key_target(app, &policy, &SystemVault) else {
        return Some(json!(if cmd.submission.is_some() {
            "changed"
        } else {
            "conflict"
        }));
    };
    if setup != target.profile().is_none() {
        return Some(json!("changed"));
    }
    let mut profile = target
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
    if !setup && !matches!(app, ConnectionClient::Antigravity) && target.live() != active {
        return Some(json!("changed"));
    }
    if applying {
        let draft = draft?;
        if !active
            || draft.binding != target.revision()
            || (!resume && cmd.submission.as_ref()?.revision != draft.id)
        {
            return Some(json!("changed"));
        }
        if let Some(models) = draft.models.clone() {
            if !models.apply(client, &mut profile) {
                return Some(json!("invalid-model"));
            }
        }
        let _guard = lock()?;
        return Some(json!(match state.apply_portal_key(
            app,
            &target,
            &profile,
            &draft.key,
            &policy,
            &SystemVault
        ) {
            Ok(synced) => {
                if let Some(url) = effective_gateway(client, &profile) {
                    proof.remember(&url, &draft.key);
                }
                SystemVault.remove(&pending_slot).ok()?;
                if synced {
                    "replaced"
                } else {
                    "reload"
                }
            }
            Err(_) => "changed",
        }));
    }
    if draft.is_some_and(|d| !active || d.binding != target.revision()) {
        return Some(json!("changed"));
    }
    let revision = Pending::revision(target.revision(), draft);
    let saved_models = draft.and_then(|p| p.models.clone());
    if let Some(models) = saved_models.clone() {
        if !models.apply(client, &mut profile) {
            return None;
        }
    }
    let saved_key = draft.map(|p| p.key.as_str()).or_else(|| target.saved_key());
    let Some(submission) = cmd.submission else {
        let models = if privacy.read().unwrap_or(true) {
            None
        } else {
            ModelSettings::display(client, &profile, saved_key)
        };
        return Some(json!({"revision": revision, "models": models, "picker": picker}));
    };
    if submission.revision != revision {
        return Some(json!("changed"));
    }
    let key = Zeroizing::new(submission.key);
    let model_edit = submission.models.is_some();
    let changes = submission.models.or(saved_models);
    if let Some(models) = changes.clone() {
        if privacy.read().unwrap_or(true) || !models.apply(client, &mut profile) {
            return Some(json!("invalid-model"));
        }
    }
    let key = if key.is_empty() && (model_edit || listing) && !setup {
        saved_key?
    } else {
        key.as_str()
    };
    if key.is_empty() || key.len() > 2048 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Some(json!("invalid"));
    }
    let rt = runtime()?;
    let mut available = Vec::new();
    if listing && (!picker || privacy.read().unwrap_or(true)) {
        return None;
    }
    let accepted = rt.block_on(async {
        if let Some(url) = &validation {
            if picker && !privacy.read().unwrap_or(true) {
                let (status, names) = workbench::portal_models(url, key).await;
                available = names;
                return status;
            }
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
            if target.saved_key() == Some(key) {
                proof.revoke(key);
            }
            return Some(json!("invalid"));
        }
        PortalProbeResult::PermissionDenied => return Some(json!("denied")),
        _ => return Some(json!("unverified")),
    }
    if listing {
        if privacy.read().unwrap_or(true) {
            return None;
        }
        return Some(json!({"available":available}));
    }
    if picker && !privacy.read().unwrap_or(true) {
        let missing = std::iter::once(&profile.model)
            .chain(
                [
                    &profile.sonnet_model,
                    &profile.opus_model,
                    &profile.haiku_model,
                    &profile.subagent_model,
                ]
                .into_iter()
                .filter_map(Option::as_ref),
            )
            .any(|id| !available.contains(id));
        if missing && (model_edit || !submission.keep) {
            return Some(json!("not-listed"));
        }
    }
    let _guard = lock()?;
    if active {
        if state
            .portal_key_target(app, &policy, &SystemVault)
            .ok()?
            .revision()
            != target.revision()
        {
            return Some(json!("changed"));
        }
        let new = Pending {
            binding: target.revision().into(),
            id: tx_engine::sha256_hex(tx_engine::next_tx_id("draft").as_bytes()),
            owner: std::process::id(),
            key: key.to_string(),
            models: changes,
        };
        let bytes = Zeroizing::new(serde_json::to_vec(&new).ok()?);
        SystemVault.put(&pending_slot, &bytes).ok()?;
        return Some(json!("deferred"));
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
        Err(_) => match state.portal_key_target(app, &policy, &SystemVault) {
            Ok(current) if current.revision() != target.revision() => "changed",
            _ => "unavailable",
        },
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

    #[test]
    fn pending_edits_bind_to_both_revisions_and_wait_for_the_owner_to_exit() {
        let vault = TestVault::default();
        let mut staged = Pending {
            binding: "active".into(),
            id: "first".into(),
            owner: std::process::id(),
            key: "synthetic".into(),
            models: None,
        };
        assert!(Pending::read(&vault, "draft").unwrap().is_none());
        vault
            .put("draft", &serde_json::to_vec(&staged).unwrap())
            .unwrap();
        let saved = Pending::read(&vault, "draft").unwrap().unwrap();
        assert!(saved.owner_running());
        let rev = Pending::revision("active", Some(&saved));
        assert_ne!(rev, Pending::revision("active", None));
        assert_ne!(rev, Pending::revision("external", Some(&saved)));
        staged.id = "newer".into();
        assert_ne!(rev, Pending::revision("active", Some(&staged)));
        vault.put("draft", b"malformed").unwrap();
        assert!(Pending::read(&vault, "draft").is_none());
    }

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
    fn model_settings_never_accept_route_fields_or_publish_credentials() {
        let mut profile = ProviderProfile {
            base_url: "https://example.org/v1".into(),
            model: "demo".into(),
            sonnet_model: None,
            opus_model: None,
            haiku_model: None,
            subagent_model: None,
            wire_protocol: None,
        };
        for field in ["baseUrl", "url", "key", "wireProtocol"] {
            assert!(serde_json::from_value::<ModelSettings>(
                json!({"model":"new", (field):"other"})
            )
            .is_err());
        }
        for model in ["", "a,b", "a\nb", "sk-secret", "a b"] {
            assert!(!ModelSettings::valid(model));
        }
        let settings = || {
            serde_json::from_value::<ModelSettings>(json!({"model":"new","opus":"test[1m]"}))
                .unwrap()
        };
        assert!(!settings().apply(PortalClient::Codex, &mut profile));
        assert!(settings().apply(PortalClient::Claude, &mut profile));
        assert_eq!(profile.base_url, "https://example.org/v1");
        assert!(ModelSettings::display(PortalClient::Claude, &profile, Some("test[1m]")).is_none());
        let fields = ModelSettings::display(PortalClient::Claude, &profile, None).unwrap();
        assert_eq!(fields["opus"], "test[1m]");
        assert_eq!(fields["model"], "new");
        assert_eq!(fields.as_object().unwrap().len(), 5);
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
