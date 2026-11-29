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

const PREVIEW_LIFETIME: Duration = Duration::from_secs(300);

// Keep the request input-only: it cannot be serialized, logged with Debug, or put in an event.
#[derive(Deserialize, TS)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
#[ts(rename = "ConnectionRequest")]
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
            ConnectionRequestWire::SavedProvider => OwnedSelection::SavedProvider,
            ConnectionRequestWire::Provider {
                base_url,
                model,
                api_key,
                sonnet_model,
                opus_model,
                haiku_model,
                subagent_model,
            } => OwnedSelection::Provider(
                ProviderProfile {
                    base_url,
                    model,
                    sonnet_model,
                    opus_model,
                    haiku_model,
                    subagent_model,
                },
                api_key,
            ),
        }))
    }
}

enum OwnedSelection {
    Official,
    SavedProvider,
    Provider(ProviderProfile, Zeroizing<String>),
}
impl ConnectionRequest {
    pub(crate) fn selection(&self) -> ConnectionSelection<'_> {
        match &self.0 {
            OwnedSelection::Official => ConnectionSelection::Official(OfficialProfile),
            OwnedSelection::SavedProvider => ConnectionSelection::SavedProvider,
            OwnedSelection::Provider(profile, key) => ConnectionSelection::Provider(profile, key),
        }
    }
}

struct Ticket {
    receipt: String,
    expires: Instant,
    ready: Option<(ConnectionRequest, String)>,
    _cancel_expiry: tokio::sync::oneshot::Sender<()>,
}

#[derive(Clone, Default)]
struct Tickets(Arc<Mutex<BTreeMap<ConnectionClient, Ticket>>>);

pub struct ConnectionIpcState {
    pub(crate) flavor: BuildFlavor,
    pub(crate) vault: Box<dyn CredentialVault>,
    tickets: Tickets,
}

fn expired() -> IpcError {
    WorkbenchError::precondition("预览已失效，请重新预览后确认。").into()
}

impl ConnectionIpcState {
    pub(crate) fn production() -> Self {
        Self::new(BuildFlavor::embedded().clone(), Box::new(SystemVault))
    }
    pub fn new(flavor: BuildFlavor, vault: Box<dyn CredentialVault>) -> Self {
        Self {
            flavor,
            vault,
            tickets: Tickets::default(),
        }
    }

    /// Reserve before planning so a slow, obsolete preview cannot evict a newer receipt.
    pub(crate) fn reserve(&self, client: ConnectionClient) -> String {
        self.tickets.reserve(client, PREVIEW_LIFETIME)
    }
    pub(crate) fn finish(
        &self,
        client: ConnectionClient,
        id: &str,
        selection: ConnectionRequest,
        digest: String,
    ) -> Result<(), IpcError> {
        let mut tickets = self.tickets.0.lock().expect("connection tickets");
        let ticket = tickets
            .get_mut(&client)
            .filter(|t| t.receipt == id && t.expires > Instant::now())
            .ok_or_else(expired)?;
        ticket.ready = Some((selection, digest));
        Ok(())
    }
    pub(crate) fn take(
        &self,
        client: ConnectionClient,
        id: &str,
    ) -> Result<(ConnectionRequest, String), IpcError> {
        let mut tickets = self.tickets.0.lock().expect("connection tickets");
        if tickets.get(&client).is_none_or(|t| t.receipt != id) {
            return Err(expired());
        }
        let ticket = tickets.remove(&client).expect("matched the receipt");
        if ticket.expires <= Instant::now() {
            return Err(expired());
        }
        ticket.ready.ok_or_else(expired)
    }
    pub(crate) fn discard(&self, id: &str) -> bool {
        let mut tickets = self.tickets.0.lock().expect("connection tickets");
        let before = tickets.len();
        tickets.retain(|_, ticket| ticket.receipt != id);
        before != tickets.len()
    }
}

impl Tickets {
    fn reserve(&self, client: ConnectionClient, ttl: Duration) -> String {
        let id = workbench::next_tx_id("preview");
        let (cancel_expiry, cancelled) = tokio::sync::oneshot::channel();
        let expires = Instant::now() + ttl;
        self.0.lock().expect("connection tickets").insert(
            client,
            Ticket {
                receipt: id.clone(),
                expires,
                ready: None,
                _cancel_expiry: cancel_expiry,
            },
        );
        // Dropping a superseded, discarded or consumed ticket cancels its timer. A quiet
        // application still destroys the credential when its deadline passes.
        let tickets = Arc::downgrade(&self.0);
        let receipt = id.clone();
        tauri::async_runtime::spawn(async move {
            let remaining = expires.saturating_duration_since(Instant::now());
            if tokio::time::timeout(remaining, cancelled).await.is_err() {
                if let Some(tickets) = tickets.upgrade() {
                    let mut entries = tickets.lock().expect("connection tickets");
                    if entries.get(&client).is_some_and(|t| t.receipt == receipt) {
                        entries.remove(&client);
                    }
                }
            }
        });
        id
    }
}

/// Driver messages and arbitrary filesystem names are private. Only known local guidance
/// and a stable error code cross the desktop boundary for these commands.
pub(crate) fn public_error(error: WorkbenchError) -> IpcError {
    let message = match error.message.as_str() {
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
        tickets.0.lock().unwrap().get_mut(&client).unwrap().ready =
            Some((selection, "digest".into()));
        assert_eq!(
            tickets.0.lock().unwrap().get(&client).unwrap().receipt,
            current
        );
        let limit = Instant::now() + Duration::from_secs(5);
        while !tickets.0.lock().unwrap().is_empty() && Instant::now() < limit {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(tickets.0.lock().unwrap().is_empty());
    }
}
