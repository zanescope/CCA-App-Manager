//! User-scoped, authenticated local transport for the Codex stdio widget.
//! The locator contains only session pairing material. No account snapshot is persisted.
mod endpoint;
mod locator;
#[cfg(windows)]
mod windows;

use crate::{
    commands::read_portal_account,
    connections::ConnectionIpcState,
    flavor::{BuildFlavor, ClientPortal, PortalPresentation},
    portal::{enabled_portal, official_link, saved_provider_link, PortalClient},
    portal_account::{PortalAccountMode, PortalAccountStatus, Read},
    portal_package::package_name,
};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde::Serialize;
use std::{
    future::Future,
    io,
    sync::Arc,
    time::{Duration, Instant},
};
use tauri::{AppHandle, Manager, Runtime};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::Semaphore,
    task::JoinSet,
    time::timeout,
};
use zeroize::Zeroizing;

#[derive(Clone, Copy)]
enum Operation {
    Read,
    Refresh,
    Privacy,
}

const HANDSHAKE: Duration = Duration::from_secs(2);
const RESPONSE: Duration = Duration::from_secs(33);
const MAX_FRAME: usize = 120;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Projection {
    mode: PortalAccountMode,
    balance_cny: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    balance_usd: Option<f64>,
    low_balance: bool,
    hidden: bool,
    homepage_available: bool,
}

impl Projection {
    fn new(status: &PortalAccountStatus, hidden: bool) -> Self {
        let live = status.mode == PortalAccountMode::Live && !hidden;
        Self {
            mode: status.mode,
            balance_cny: status
                .balance_cny
                .filter(|n| live && n.is_finite() && status.balance_usd.is_none()),
            balance_usd: status
                .balance_usd
                .filter(|n| live && n.is_finite() && status.balance_cny.is_none()),
            low_balance: live
                && status.balance_usd.is_none()
                && status.balance_cny.is_some_and(f64::is_finite)
                && status.low_balance,
            hidden,
            homepage_available: status.mode == PortalAccountMode::InvalidKey
                && status.homepage_label.is_some(),
        }
    }
}

/// Read a bounded ASCII request. Reject trailing bytes delivered with the first line, and
/// never interpret additional lines: one connection carries exactly one request.
async fn request(
    stream: &mut (impl AsyncRead + Unpin),
    key: &hmac::Key,
) -> Option<(Operation, String)> {
    let mut buf = [0; MAX_FRAME];
    let mut size = 0;
    while size < buf.len() {
        let read = stream.read(&mut buf[size..]).await.ok()?;
        if read == 0 {
            return None;
        }
        size += read;
        if buf[..size].contains(&b'\n') {
            let text = std::str::from_utf8(&buf[..size]).ok()?.strip_suffix('\n')?;
            let (prefix, proof) = text.rsplit_once(' ')?;
            if proof.len() != 64 || !lower_hex(proof) {
                return None;
            }
            let (verb, nonce) = prefix.rsplit_once(' ')?;
            if nonce.len() != 32 || !lower_hex(nonce) {
                return None;
            }
            let op = match verb {
                "CCA-ACCOUNT/1 READ" => Operation::Read,
                "CCA-ACCOUNT/1 REFRESH" => Operation::Refresh,
                "CCA-ACCOUNT/1 PRIVACY" => Operation::Privacy,
                _ => return None,
            };
            let mut supplied = [0; 32];
            hex::decode_to_slice(proof, &mut supplied).ok()?;
            hmac::verify(key, format!("request\n{prefix}").as_bytes(), &supplied).ok()?;
            return Some((op, nonce.to_owned()));
        }
    }
    None
}

fn lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

struct Service<F, H> {
    read: F,
    hidden: H,
    key: hmac::Key,
    // Leave room for cheap privacy heartbeats while one upstream check is in flight.
    reading: Semaphore,
    last_refresh: std::sync::Mutex<Option<Instant>>,
}

impl<F, H, Fut> Service<F, H>
where
    F: Fn(Read) -> Fut,
    Fut: Future<Output = Option<PortalAccountStatus>>,
    H: Fn() -> bool,
{
    fn new(secret: &str, read: F, hidden: H) -> Self {
        Self {
            read,
            hidden,
            key: hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()),
            reading: Semaphore::new(1),
            last_refresh: Default::default(),
        }
    }

    async fn handle(&self, mut stream: impl AsyncRead + AsyncWrite + Unpin) -> Option<()> {
        let (op, nonce) = timeout(HANDSHAKE, request(&mut stream, &self.key))
            .await
            .ok()??;
        let body = match op {
            Operation::Privacy => {
                serde_json::to_string(&serde_json::json!({"hidden":(self.hidden)()})).ok()?
            }
            Operation::Read | Operation::Refresh => {
                let _permit = self.reading.try_acquire().ok()?;
                let mut intent = Read::Automatic;
                if matches!(op, Operation::Refresh) {
                    let mut last = self.last_refresh.lock().ok()?;
                    if last.is_none_or(|at| at.elapsed() >= Duration::from_secs(2)) {
                        *last = Some(Instant::now());
                        intent = Read::Manual;
                    }
                }
                let status = timeout(RESPONSE, (self.read)(intent)).await.ok()??;
                // Recheck after all asynchronous I/O. A privacy change during a probe masks this very reply.
                serde_json::to_string(&Projection::new(&status, (self.hidden)())).ok()?
            }
        };
        let signed = format!("response\n{nonce}\n{body}");
        let tag = hmac::sign(&self.key, signed.as_bytes());
        let frame = format!("{} {body}\n", hex::encode(tag.as_ref()));
        timeout(HANDSHAKE, stream.write_all(frame.as_bytes()))
            .await
            .ok()?
            .ok()?;
        stream.shutdown().await.ok()
    }
}

pub(crate) struct Bridge {
    _locator: locator::Registration,
    task: tauri::async_runtime::JoinHandle<()>,
}
impl Drop for Bridge {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn bridge_portal(flavor: &BuildFlavor) -> Option<&ClientPortal> {
    let portal = enabled_portal(flavor, PortalClient::Codex)?;
    (portal.presentations.codex == Some(PortalPresentation::Sidebar)
        && (portal.status_enabled
            || official_link(flavor, PortalClient::Codex).is_some()
            || saved_provider_link(flavor, PortalClient::Codex).is_some()))
    .then_some(portal)
}

pub(crate) fn start<R: Runtime>(app: &AppHandle<R>) -> Option<Bridge> {
    let state = app.state::<ConnectionIpcState>();
    let portal = bridge_portal(&state.flavor)?;
    let status_enabled = portal.status_enabled;
    let id = package_name(&state.flavor, &portal.portal_id);
    let home = std::env::home_dir()?;
    let mut random = [0; 16];
    SystemRandom::new().fill(&mut random).ok()?;
    let secret = Zeroizing::new(hex::encode(random));
    let tag = instance_tag(&id, &secret);
    let endpoint =
        tauri::async_runtime::block_on(async { endpoint::Listener::bind(&tag[..32]) }).ok()?;
    let registration = locator::Registration::publish(&home, &id, &secret).ok()?;
    let read_app = app.clone();
    let privacy_app = app.clone();
    let service = Arc::new(Service::new(
        &secret,
        move |intent| {
            let app = read_app.clone();
            async move {
                read_portal_account(
                    PortalClient::Codex,
                    intent,
                    &app,
                    &app.state::<ConnectionIpcState>(),
                )
                .await
                .ok()
            }
        },
        move || {
            !status_enabled
                || privacy_app
                    .state::<workbench::PrivacyMode>()
                    .sidebar_hidden()
        },
    ));
    let task = tauri::async_runtime::spawn(async move {
        let _ = serve(endpoint, service).await;
    });
    Some(Bridge {
        _locator: registration,
        task,
    })
}

fn instance_tag(id: &str, instance: &str) -> String {
    workbench::sha256_hex(format!("cca-sidebar/1:{id}:{instance}").as_bytes())
}

async fn serve<F, H, Fut>(
    mut endpoint: endpoint::Listener,
    service: Arc<Service<F, H>>,
) -> io::Result<()>
where
    F: Fn(Read) -> Fut + Send + Sync + 'static,
    H: Fn() -> bool + Send + Sync + 'static,
    Fut: Future<Output = Option<PortalAccountStatus>> + Send + 'static,
{
    let mut connections = JoinSet::new();
    loop {
        if connections.len() >= 4 {
            connections.join_next().await;
            continue;
        }
        tokio::select! {
            Some(_) = connections.join_next(), if !connections.is_empty()=>{},
            stream=endpoint.accept()=>{
                let stream=stream?;
                let service=service.clone();
                connections.spawn(async move {service.handle(stream).await;});
            }
        }
    }
}

#[cfg(test)]
mod tests;
