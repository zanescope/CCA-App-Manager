//! Native confirmation state. The WebView receives a random, client-bound receipt;
//! the engine digest and the provider credential stay in this process until confirm or expiry.
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::{Deserialize, Deserializer};
use ts_rs::TS;
use workbench::{
    ConnectionClient, ConnectionSelection, CredentialVault, ErrorCode, IpcError, OfficialProfile,
    ProviderProfile, SystemVault, WorkbenchError,
};
use zeroize::Zeroizing;

use crate::flavor::BuildFlavor;
mod cc_switch;

#[cfg(windows)]
pub(crate) fn release_import_registration() -> std::io::Result<()> {
    cc_switch::release_registration(BuildFlavor::embedded())
}
pub mod connection_import;
use connection_import::{ImportApiKey, ImportDraft, PendingConnectionImport};

const PREVIEW_LIFETIME: Duration = Duration::from_secs(300);

// Keep the request input-only: it cannot be serialized, logged with Debug, or put in an event.
#[derive(Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename = "ConnectionRequest")]
#[allow(
    clippy::large_enum_variant,
    reason = "Flat input-only IPC schema, immediately converted to the boxed selection"
)]
pub enum ConnectionRequestWire {
    Official,
    SavedProvider,
    Provider {
        #[serde(rename = "baseUrl")]
        base_url: String,
        model: String,
        #[serde(rename = "apiKey")]
        #[ts(type = "string")]
        api_key: Zeroizing<String>,
        #[serde(rename = "profileId")]
        #[ts(optional = nullable)]
        profile_id: Option<String>,
        #[serde(rename = "profileName")]
        #[ts(optional = nullable)]
        profile_name: Option<String>,
        #[serde(rename = "sonnetModel")]
        #[ts(optional = nullable)]
        sonnet_model: Option<String>,
        #[serde(rename = "opusModel")]
        #[ts(optional = nullable)]
        opus_model: Option<String>,
        #[serde(rename = "haikuModel")]
        #[ts(optional = nullable)]
        haiku_model: Option<String>,
        #[serde(rename = "subagentModel")]
        #[ts(optional = nullable)]
        subagent_model: Option<String>,
        #[serde(rename = "wireProtocol")]
        #[ts(optional = nullable)]
        wire_protocol: Option<String>,
        #[serde(rename = "contextWindow")]
        #[ts(optional = nullable)]
        context_window: Option<u32>,
    },
}

// A serde error can include the rejected value or an unknown key. Suppress that detail at
// deserialization, before Tauri can return its default "invalid args" error to the WebView.
pub struct ConnectionRequest(OwnedSelection);
impl<'de> Deserialize<'de> for ConnectionRequest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let wire = ConnectionRequestWire::deserialize(d)
            .map_err(|_| serde::de::Error::custom("连接请求格式无效"))?;
        Ok(Self(match wire {
            ConnectionRequestWire::Official => OwnedSelection::Official,
            ConnectionRequestWire::SavedProvider => OwnedSelection::SavedProvider {
                from_official: false,
                imported: false,
            },
            ConnectionRequestWire::Provider {
                base_url,
                model,
                api_key,
                profile_id,
                profile_name,
                sonnet_model,
                opus_model,
                haiku_model,
                subagent_model,
                wire_protocol,
                context_window,
            } => OwnedSelection::Provider(
                Box::new(ProviderProfile {
                    base_url: if base_url
                        .trim()
                        .get(..7)
                        .is_some_and(|s| s.eq_ignore_ascii_case("http://"))
                    {
                        format!("http://{}", &base_url.trim()[7..])
                    } else {
                        base_url
                    },
                    model,
                    sonnet_model,
                    opus_model,
                    haiku_model,
                    subagent_model,
                    wire_protocol,
                    context_window,
                }),
                api_key,
                ProfileIdentity {
                    id: profile_id,
                    name: profile_name,
                },
            ),
        }))
    }
}

#[derive(Default)]
pub(crate) struct ProfileIdentity {
    pub id: Option<String>,
    pub name: Option<String>,
}

enum OwnedSelection {
    Official,
    SavedProvider { from_official: bool, imported: bool },
    Provider(Box<ProviderProfile>, Zeroizing<String>, ProfileIdentity),
}
impl ConnectionRequest {
    #[cfg(windows)]
    pub(crate) fn session_destination(slot: workbench::ConnectionSlot) -> Self {
        Self(match slot {
            workbench::ConnectionSlot::Official => OwnedSelection::Official,
            workbench::ConnectionSlot::Provider => OwnedSelection::SavedProvider {
                from_official: false,
                imported: false,
            },
        })
    }

    pub(crate) fn selection(&self) -> ConnectionSelection<'_> {
        match &self.0 {
            OwnedSelection::Official => ConnectionSelection::Official(OfficialProfile),
            OwnedSelection::SavedProvider { imported: true, .. } => {
                ConnectionSelection::ImportedSavedProvider
            }
            OwnedSelection::SavedProvider {
                imported: false, ..
            } => ConnectionSelection::SavedProvider,
            OwnedSelection::Provider(profile, key, _) => {
                ConnectionSelection::Provider(profile, key)
            }
        }
    }

    pub(crate) fn profile_identity(&self) -> Option<&ProfileIdentity> {
        match &self.0 {
            OwnedSelection::Provider(_, _, identity) => Some(identity),
            _ => None,
        }
    }

    pub(crate) fn resolve_saved_key(
        &mut self,
        client: ConnectionClient,
        coordinator: &workbench::coordinator::OperationCoordinator,
        policy: &workbench::EndpointPolicy,
        vault: &dyn CredentialVault,
    ) -> Result<(), WorkbenchError> {
        if let OwnedSelection::Provider(profile, key, identity) = &mut self.0 {
            // Keep direct saves and switch previews consistent with public
            // imports. Reject an inapplicable field before resolving a key.
            if client != ConnectionClient::Codex && profile.context_window.is_some() {
                return Err(WorkbenchError::precondition(
                    "仅 Codex 支持设置此上下文窗口。",
                ));
            }
            if key.trim().is_empty() {
                let id = identity
                    .id
                    .as_deref()
                    .ok_or_else(|| WorkbenchError::precondition("请输入 API 密钥。"))?;
                *key = coordinator.connection_profile_key(
                    client,
                    id,
                    &profile.base_url,
                    None,
                    policy,
                    vault,
                )?;
            }
        }
        Ok(())
    }

    pub(crate) fn is_portal_restore(&self) -> bool {
        matches!(
            &self.0,
            OwnedSelection::SavedProvider {
                from_official: true,
                ..
            }
        )
    }
}

struct Ticket {
    receipt: String,
    expires: Instant,
    ready: Option<(ConnectionRequest, String)>,
    _cancel_expiry: tokio::sync::oneshot::Sender<()>,
}

struct Pending {
    draft: ImportDraft,
    expires: Instant,
    receipt: Option<String>,
    _cancel_expiry: tokio::sync::oneshot::Sender<()>,
}

#[derive(Default)]
struct Queue {
    by_client: BTreeMap<ConnectionClient, Ticket>,
    pending: Option<Pending>,
}

impl Queue {
    fn clear_pending(&mut self) {
        if let Some(receipt) = self.pending.take().and_then(|p| p.receipt) {
            self.by_client.retain(|_, t| t.receipt != receipt);
        }
    }

    fn unlink_receipt(&mut self, receipt: &str) {
        if self.pending.as_ref().and_then(|p| p.receipt.as_deref()) == Some(receipt) {
            self.pending = None;
        }
    }

    fn prune(&mut self) {
        let now = Instant::now();
        self.by_client.retain(|_, t| t.expires > now);
        if self.pending.as_ref().is_some_and(|p| {
            p.expires <= now
                || p.receipt
                    .as_ref()
                    .is_some_and(|id| !self.by_client.values().any(|t| &t.receipt == id))
        }) {
            self.clear_pending();
        }
    }
}

#[derive(Clone, Default)]
struct Tickets(Arc<Mutex<Queue>>);

pub struct ConnectionIpcState {
    pub(crate) flavor: BuildFlavor,
    pub(crate) vault: Box<dyn CredentialVault>,
    pub(crate) account: crate::portal_account::PortalAccount,
    tickets: Tickets,
    cc_switch_preference: Option<std::path::PathBuf>,
}

fn expired() -> IpcError {
    WorkbenchError::precondition("预览已失效，请重新预览后确认。").into()
}

impl ConnectionIpcState {
    pub(crate) fn production() -> Self {
        let policy = serde_json::from_slice(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/portal-account-policy.json"
        )))
        .expect("invalid build-generated account policy");
        Self::new(BuildFlavor::embedded().clone(), Box::new(SystemVault))
            .with_portal_account(crate::portal_account::PortalAccount::system(policy))
    }
    pub fn new(flavor: BuildFlavor, vault: Box<dyn CredentialVault>) -> Self {
        Self {
            flavor,
            vault,
            tickets: Tickets::default(),
            cc_switch_preference: None,
            account: crate::portal_account::PortalAccount::system(Default::default()),
        }
    }

    pub fn with_portal_account(mut self, account: crate::portal_account::PortalAccount) -> Self {
        self.account = account;
        self
    }

    /// Reserve before planning so a slow, obsolete preview cannot evict a newer receipt.
    pub(crate) fn reserve(&self, client: ConnectionClient) -> String {
        self.tickets.reserve(client, PREVIEW_LIFETIME)
    }

    /// Native OS delivery only. A renderer can inspect the safe description, never enqueue
    /// raw links. A single lock orders replacement, preview publication, and receipt use.
    pub fn receive_connection_link(&self, raw: &str) -> bool {
        self.enqueue_connection_link(raw).is_some()
    }

    pub(crate) fn enqueue_connection_link(&self, raw: &str) -> Option<String> {
        let compatible =
            raw.starts_with("ccswitch://v1/import?") || raw.starts_with("cca://v1/import");
        if !compatible && !raw.get(..4).is_some_and(|s| s.eq_ignore_ascii_case("cca:")) {
            return None;
        }
        let mut queue = self.tickets.lock();
        let draft = if compatible {
            if !self.cc_switch_enabled() {
                return None;
            }
            let selected_handler = raw.starts_with("ccswitch://v1/import?")
                && self.cc_switch_is_default() == Some(true);
            ImportDraft::from_cc_switch_link(raw, &self.flavor, selected_handler)?
        } else {
            ImportDraft::from_link(raw, &self.flavor)
        };
        Some(self.enqueue_draft(&mut queue, draft))
    }

    fn enqueue_draft(&self, queue: &mut Queue, draft: ImportDraft) -> String {
        queue.clear_pending();
        let expires = Instant::now() + PREVIEW_LIFETIME;
        let id = draft.public.id.clone();
        queue.pending = Some(Pending {
            draft,
            expires,
            receipt: None,
            _cancel_expiry: self.tickets.expiry_timer(expires),
        });
        id
    }

    pub(crate) fn pending_import(&self) -> Option<PendingConnectionImport> {
        self.tickets
            .lock()
            .pending
            .as_ref()
            .map(|p| p.draft.public.clone())
    }

    pub(crate) fn discard_import(&self, id: &str) -> bool {
        let mut queue = self.tickets.lock();
        if queue
            .pending
            .as_ref()
            .is_some_and(|p| p.draft.public.id == id)
        {
            queue.clear_pending();
            return true;
        }
        false
    }

    /// Consume only the exact library-only draft the user confirmed. No caller
    /// can substitute a client, destination, key or existing profile ID.
    pub(crate) fn take_library_import(
        &self,
        id: &str,
        key_name: Option<&str>,
    ) -> Result<(ConnectionClient, ConnectionRequest), IpcError> {
        let mut queue = self.tickets.lock();
        if !queue.pending.as_ref().is_some_and(|p| {
            p.draft.public.id == id
                && p.draft.public.has_api_key == Some(true)
                && p.receipt.is_none()
        }) {
            return Err(expired());
        }
        let draft = queue.pending.take().ok_or_else(expired)?.draft;
        if !self.cc_switch_enabled() {
            return Err(expired());
        }
        draft.into_library_request(key_name).ok_or_else(expired)
    }

    pub(crate) fn begin_import(
        &self,
        id: &str,
        key: Option<ImportApiKey>,
    ) -> Result<(ConnectionClient, String, ConnectionRequest), IpcError> {
        let mut queue = self.tickets.lock();
        let pending = queue
            .pending
            .as_ref()
            .filter(|p| p.draft.public.id == id && p.receipt.is_none())
            .ok_or_else(expired)?;
        let selection = pending.draft.selection(key)?;
        let client = pending.draft.public.client.ok_or_else(expired)?;
        let expires = pending.expires;
        let receipt = self.tickets.reserve_locked(&mut queue, client, expires);
        queue
            .pending
            .as_mut()
            .expect("reserved current import")
            .receipt = Some(receipt.clone());
        Ok((client, receipt, selection))
    }

    pub(crate) fn preview_failed(&self, id: &str) {
        let mut queue = self.tickets.lock();
        queue.by_client.retain(|_, t| t.receipt != id);
        if let Some(p) = queue
            .pending
            .as_mut()
            .filter(|p| p.receipt.as_deref() == Some(id))
        {
            p.receipt = None;
        }
    }
    pub(crate) fn finish(
        &self,
        client: ConnectionClient,
        id: &str,
        selection: ConnectionRequest,
        digest: String,
    ) -> Result<(), IpcError> {
        let mut queue = self.tickets.lock();
        let ticket = queue
            .by_client
            .get_mut(&client)
            .filter(|t| t.receipt == id)
            .ok_or_else(expired)?;
        ticket.ready = Some((selection, digest));
        Ok(())
    }
    pub(crate) fn peek_provider_verification(
        &self,
        client: ConnectionClient,
        id: &str,
    ) -> Result<(String, Zeroizing<String>, &'static str), IpcError> {
        let queue = self.tickets.lock();
        let ticket = queue
            .by_client
            .get(&client)
            .filter(|t| t.receipt == id)
            .ok_or_else(expired)?;
        let (request, _) = ticket.ready.as_ref().ok_or_else(expired)?;
        match &request.0 {
            OwnedSelection::Provider(profile, key, _) => {
                let protocol = match client {
                    ConnectionClient::ClaudeCode | ConnectionClient::ClaudeDesktop => "anthropic",
                    ConnectionClient::Codex => "openai",
                    ConnectionClient::Antigravity => {
                        if profile.wire_protocol.as_deref().map(str::trim) == Some("genai") {
                            "gemini"
                        } else {
                            "openai"
                        }
                    }
                };
                Ok((
                    profile.base_url.clone(),
                    Zeroizing::new(key.as_str().to_owned()),
                    protocol,
                ))
            }
            _ => Err(WorkbenchError::precondition("仅第三方服务商配置需要验证密钥。").into()),
        }
    }
    pub(crate) fn take(
        &self,
        client: ConnectionClient,
        id: &str,
    ) -> Result<(ConnectionRequest, String), IpcError> {
        let mut queue = self.tickets.lock();
        if queue.by_client.get(&client).is_none_or(|t| t.receipt != id) {
            return Err(expired());
        }
        let ticket = queue
            .by_client
            .remove(&client)
            .expect("matched the receipt");
        queue.unlink_receipt(id);
        ticket.ready.ok_or_else(expired)
    }
    pub(crate) fn discard(&self, id: &str) -> bool {
        let mut queue = self.tickets.lock();
        let before = queue.by_client.len();
        queue.by_client.retain(|_, ticket| ticket.receipt != id);
        queue.unlink_receipt(id);
        before != queue.by_client.len()
    }
}

impl Tickets {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        let mut queue = self.0.lock().expect("connection tickets");
        queue.prune();
        queue
    }
    fn reserve(&self, client: ConnectionClient, ttl: Duration) -> String {
        self.reserve_locked(&mut self.lock(), client, Instant::now() + ttl)
    }
    fn reserve_locked(
        &self,
        queue: &mut Queue,
        client: ConnectionClient,
        expires: Instant,
    ) -> String {
        let id = workbench::next_tx_id("preview");
        if let Some(old) = queue.by_client.insert(
            client,
            Ticket {
                receipt: id.clone(),
                expires,
                ready: None,
                _cancel_expiry: self.expiry_timer(expires),
            },
        ) {
            queue.unlink_receipt(&old.receipt);
        }
        id
    }
    fn expiry_timer(&self, expires: Instant) -> tokio::sync::oneshot::Sender<()> {
        let (cancel_expiry, cancelled) = tokio::sync::oneshot::channel();
        // Dropping a superseded, discarded or consumed ticket cancels its timer. A quiet
        // application still destroys the credential when its deadline passes.
        let tickets = Arc::downgrade(&self.0);
        tauri::async_runtime::spawn(async move {
            let remaining = expires.saturating_duration_since(Instant::now());
            if tokio::time::timeout(remaining, cancelled).await.is_err() {
                if let Some(tickets) = tickets.upgrade() {
                    tickets.lock().expect("connection tickets").prune();
                }
            }
        });
        cancel_expiry
    }
}

/// Driver messages and arbitrary filesystem names are private. Only known local guidance
/// and a stable error code cross the desktop boundary for these commands.
pub(crate) fn public_error(error: WorkbenchError) -> IpcError {
    let message = match error.message.as_str() {
        "请先切回官方，再删除最后一个档案。" => {
            "请先切回官方，再删除最后一个档案。"
        }
        "该档案当前正在使用中，请先切回官方或切换到其他档案后再删除。" => {
            "该档案当前正在使用中，请先切回官方或切换到其他档案后再删除。"
        }
        "Claude 会话目录或选择已变化，请重新预览。" => {
            "Claude 会话目录或选择已变化，请重新预览。"
        }
        "线路已切换，但 Claude 会话同步未完成。请核对账号和组织后重新预览。" => {
            "线路已切换，但 Claude 会话同步未完成。请核对账号和组织后重新预览。"
        }
        "此发行版未授权这个服务商地址。" => "此发行版未授权这个服务商地址。",
        "配置在预览后发生变化，请重新预览或核对未决切换。" => {
            "配置在预览后发生变化，请重新预览或核对未决切换。"
        }
        "管理员配置接管了 Claude Desktop，或系统无法确认本地配置的优先级。" => {
            "管理员配置接管了 Claude Desktop，或系统无法确认本地配置的优先级。"
        }
        _ => match error.code {
            ErrorCode::ProcessRunning => "请先退出使用此配置的客户端，再重试。",
            ErrorCode::OperationBusy => "已有操作正在运行，请稍后重试。",
            ErrorCode::ManualReviewRequired => "存在未完成的切换或需要核对的配置，请检查恢复状态。",
            ErrorCode::UnsafePath => "配置目录未通过本机路径检查。",
            ErrorCode::Permission => "当前用户无权读写此连接配置。",
            ErrorCode::CredentialStoreFull => {
                "系统凭据库空间不足，无法保存连接数据。请释放凭据库空间后重试。"
            }
            ErrorCode::CredentialStoreUnavailable => {
                "系统凭据库不可用，请检查解锁状态和访问权限后重试。"
            }
            ErrorCode::OperationCancelled => "切换已取消。",
            ErrorCode::PreconditionFailed => "无法验证连接配置或预览，请核对后重新预览。",
            _ => "连接操作未能完成，请检查系统凭据库和本机配置后重试。",
        },
    };
    IpcError {
        code: error.code,
        message: message.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_previous_preview_cannot_overwrite_a_newer_native_receipt() {
        let service = ConnectionIpcState::production();
        let client = ConnectionClient::Codex;
        let old = service.reserve(client);
        let new = service.reserve(client);
        let official = || ConnectionRequest(OwnedSelection::Official);
        assert!(service
            .finish(client, &old, official(), "old".into())
            .is_err());
        assert!(!service.discard(&old));
        service
            .finish(client, &new, official(), "new".into())
            .unwrap();
        assert_eq!(service.take(client, &new).unwrap().1, "new");
        assert!(service.take(client, &new).is_err());
    }

    #[test]
    fn credentials_expire_in_an_idle_webview() {
        let tickets = Tickets::default();
        let client = ConnectionClient::Codex;
        let selection:ConnectionRequest=serde_json::from_str(r#"{"kind":"provider","baseUrl":"https://example.test","apiKey":"dummy","model":"sample"}"#).unwrap();
        let current = tickets.reserve(client, Duration::from_secs(1));
        tickets
            .0
            .lock()
            .unwrap()
            .by_client
            .get_mut(&client)
            .unwrap()
            .ready = Some((selection, "digest".into()));
        assert_eq!(
            tickets
                .0
                .lock()
                .unwrap()
                .by_client
                .get(&client)
                .unwrap()
                .receipt,
            current
        );
        let limit = Instant::now() + Duration::from_secs(5);
        while !tickets.0.lock().unwrap().by_client.is_empty() && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(tickets.0.lock().unwrap().by_client.is_empty());
    }

    #[test]
    fn confirmed_cc_switch_import_is_single_use_and_revocable() {
        let root = tempfile::tempdir().unwrap();
        // A temporary preference directory alone does not isolate the Windows ProgID.
        let mut state = ConnectionIpcState::production();
        state.flavor.flavor_id = workbench::next_tx_id("cc-switch-test");
        let mut state = state.with_import_preferences(root.path());
        state.flavor.allow_custom_endpoints = true;
        state.flavor.allowed_endpoint_hosts = vec!["gateway.test".into()];
        state.set_cc_switch_enabled(true).unwrap();
        let stage = || {
            // Simulate a delivery after the OS has confirmed the user's choice,
            // without touching the real system associations or credential store.
            let draft = ImportDraft::from_cc_switch_link(
                "ccswitch://v1/import?resource=provider&app=codex&endpoint=https%3A%2F%2Fgateway.test%2Fv1&model=demo&apiKey=fixture%2Bkey&enabled=true",
                &state.flavor,
                true,
            ).unwrap();
            state.enqueue_draft(&mut state.tickets.lock(), draft)
        };
        let first = stage();
        assert!(state.begin_import(&first, None).is_err());
        let second = stage();
        assert!(state.take_library_import(&first, None).is_err());
        let (client, request) = state
            .take_library_import(&second, Some(" Test-Server "))
            .unwrap();
        let identity = request.profile_identity().unwrap();
        assert_eq!(identity.name.as_deref(), Some("gateway.test · Test-Server"));
        assert!(identity.id.is_none());
        assert_eq!(client, ConnectionClient::Codex);
        let ConnectionSelection::Provider(profile, key) = request.selection() else {
            panic!("expected provider")
        };
        assert_eq!(profile.base_url, "https://gateway.test/v1");
        assert!(key == "fixture+key");
        assert!(state.pending_import().is_none());
        assert!(state.take_library_import(&second, None).is_err());
        assert!(state.tickets.lock().by_client.is_empty());
        let cancelled = stage();
        assert!(state.discard_import(&cancelled));
        assert!(state.take_library_import(&cancelled, None).is_err());
        let expired = stage();
        state.tickets.lock().pending.as_mut().unwrap().expires = Instant::now();
        assert!(state.take_library_import(&expired, None).is_err());
        let disabled = stage();
        state.set_cc_switch_enabled(false).unwrap();
        assert!(state.take_library_import(&disabled, None).is_err());
        assert!(state.pending_import().is_none());
    }

    #[test]
    fn component_preview_only_reserves_the_draft_it_enqueued() {
        let state = ConnectionIpcState::production();
        let link = "cca://switch-mode?app=codex&mode=official";
        let first = state.enqueue_connection_link(link).unwrap();
        let second = state.enqueue_connection_link(link).unwrap();
        assert_ne!(first, second);
        assert!(state.begin_import(&first, None).is_err());
        assert!(state.begin_import(&second, None).is_ok());
    }

    #[test]
    fn replaced_import_cannot_publish_a_late_preview_or_unlink_its_replacement() {
        let state = ConnectionIpcState::production();
        state.receive_connection_link("cca://switch-mode?app=codex&mode=official");
        let first = state.pending_import().unwrap();
        let (client, receipt, old) = state.begin_import(&first.id, None).unwrap();
        state.receive_connection_link("cca://switch-mode?app=claude-code&mode=official");
        let next = state.pending_import().unwrap();
        let (next_client, next_receipt, selection) = state.begin_import(&next.id, None).unwrap();
        assert!(state
            .finish(client, &receipt, old, "obsolete".into())
            .is_err());
        state.preview_failed(&receipt);
        assert!(!state.discard_import(&first.id));
        state
            .finish(next_client, &next_receipt, selection, "current".into())
            .unwrap();
        assert_eq!(state.take(next_client, &next_receipt).unwrap().1, "current");
        assert!(state.pending_import().is_none());
    }

    #[test]
    fn expired_pending_draft_invalidates_its_reserved_confirmation() {
        let mut state = ConnectionIpcState::production();
        state.flavor.flavor_id = "expiry-fixture".into();
        state.flavor.client_portal = Some(serde_json::from_value(serde_json::json!({
            "portalId":"navigation", "displayName":"Portal", "allowedPortalHosts":[], "defaultOptIn":true,
            "clients":{"codex":true,"claude":false,"antigravity":false},
            "actions":[{"kind":"manager_deep_link","id":"switch_official","label":"Official"},
                       {"kind":"manager_deep_link","id":"switch_saved_provider","label":"Saved API"}]
        })).unwrap());
        for link in [
            "cca://switch-mode?app=codex&mode=official",
            concat!(
                "cca://portal?flavor=expiry-fixture&portal=navigation",
                "&app=codex&action=switch_saved_provider",
            ),
        ] {
            state.receive_connection_link(link);
            let draft = state.pending_import().unwrap();
            let (client, receipt, req) = state.begin_import(&draft.id, None).unwrap();
            state
                .finish(client, &receipt, req, "digest".into())
                .unwrap();
            state
                .tickets
                .0
                .lock()
                .unwrap()
                .pending
                .as_mut()
                .unwrap()
                .expires = Instant::now();
            assert!(state.take(client, &receipt).is_err());
            assert!(state.pending_import().is_none());
            assert!(state.begin_import(&draft.id, None).is_err());
        }
    }

    #[test]
    fn peek_provider_verification_is_non_consuming_client_bound_and_maps_protocols() {
        let state = ConnectionIpcState::production();
        let req: ConnectionRequest = serde_json::from_str(
            r#"{"kind":"provider","baseUrl":"https://api.example.test","apiKey":"secret-val","model":"gemini-4-carbon","wireProtocol":"genai"}"#,
        )
        .unwrap();
        let receipt = state.reserve(ConnectionClient::Antigravity);
        state
            .finish(
                ConnectionClient::Antigravity,
                &receipt,
                req,
                "digest".into(),
            )
            .unwrap();

        // Wrong client fails closed.
        assert!(state
            .peek_provider_verification(ConnectionClient::Codex, &receipt)
            .is_err());
        // Correct client returns base_url, api_key, and mapped protocol without consuming receipt.
        let (url, key, proto) = state
            .peek_provider_verification(ConnectionClient::Antigravity, &receipt)
            .unwrap();
        assert_eq!(url, "https://api.example.test");
        assert_eq!(key.as_str(), "secret-val");
        assert_eq!(proto, "gemini");
        // Receipt remains available for `take` (confirm) or `discard`.
        assert_eq!(
            state
                .take(ConnectionClient::Antigravity, &receipt)
                .unwrap()
                .1,
            "digest"
        );
        // After consumption, peek fails closed.
        assert!(state
            .peek_provider_verification(ConnectionClient::Antigravity, &receipt)
            .is_err());

        // Official ticket cannot be verified as provider.
        let official_receipt = state.reserve(ConnectionClient::Codex);
        state
            .finish(
                ConnectionClient::Codex,
                &official_receipt,
                ConnectionRequest(OwnedSelection::Official),
                "d2".into(),
            )
            .unwrap();
        assert!(state
            .peek_provider_verification(ConnectionClient::Codex, &official_receipt)
            .is_err());
    }
}
