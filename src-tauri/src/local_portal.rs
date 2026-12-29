//! Window-scoped API for an explicitly requested, build-authorized desktop component.
use std::ffi::OsString;
use std::sync::Mutex;
#[cfg(any(windows, target_os = "linux"))]
use std::time::Duration;
use std::time::Instant;

use serde::Serialize;
use tauri::{Manager, Runtime, State, Webview, WebviewUrl, WebviewWindowBuilder};

use crate::connections::{connection_import::ConnectionImportKind, ConnectionIpcState};
use crate::flavor::{BuildFlavor, PortalAction};
use crate::portal::{self, PortalClient, PortalDesktop};
use crate::portal_account::{PortalAccountMode, PortalAccountStatus, Read};
use crate::{commands, AppState};
use workbench::{ConnectionSlot, IpcError, PrivacyMode, SwitchPreview};

#[cfg(windows)]
mod windows_profile;

const LABEL: &str = "local-portal";
const SCHEME: &str = "cca-portal:";
const PAGE: &str = "portal-runtime.html";
#[cfg(any(windows, target_os = "linux"))]
const IDLE: Duration = Duration::from_secs(15 * 60);

#[derive(Clone)]
pub struct LocalPortal {
    client: PortalClient,
    kind: ConnectionImportKind,
    /// An internal inbox draft issued by the same build. Never returned to the webview.
    draft_link: String,
}

impl LocalPortal {
    pub fn from_uri(raw: &str, flavor: &BuildFlavor) -> Option<Self> {
        if raw.len() > 8192 {
            return None;
        }
        let (route, query) = raw.split_once('?')?;
        if !matches!(route, "cca-portal://portal" | "cca-portal://portal/") {
            return None;
        }
        let (target, kind) = portal::query_target(query, flavor)?;
        let client = match target {
            workbench::ConnectionClient::Codex => PortalClient::Codex,
            workbench::ConnectionClient::ClaudeDesktop => PortalClient::Claude,
            workbench::ConnectionClient::Antigravity
                if kind == ConnectionImportKind::PortalStatus =>
            {
                PortalClient::Antigravity
            }
            _ => return None,
        };
        Some(Self {
            client,
            kind,
            draft_link: format!("cca://portal?{query}"),
        })
    }

    fn action(&self) -> &'static str {
        match self.kind {
            ConnectionImportKind::Official => "switch_official",
            ConnectionImportKind::SavedProvider => "switch_saved_provider",
            ConnectionImportKind::PortalStatus => "account_status",
            _ => unreachable!("only portal-generated actions can create this target"),
        }
    }

    fn allow_status(&self) -> Result<(), IpcError> {
        (self.kind == ConnectionImportKind::PortalStatus)
            .then_some(())
            .ok_or_else(portal::unavailable)
    }

    fn switch_client(&self) -> Result<workbench::ConnectionClient, IpcError> {
        if self.kind == ConnectionImportKind::PortalStatus {
            return Err(portal::unavailable());
        }
        self.client.connection().ok_or_else(portal::unavailable)
    }
}

pub(crate) enum Launch {
    Manager,
    Denied,
    Component(LocalPortal),
}

pub(crate) fn launch_target(args: impl Iterator<Item = OsString>, flavor: &BuildFlavor) -> Launch {
    // A malformed or mixed local launch must not fall through to the full manager.
    let mut count = 0;
    let mut target = None;
    let mut requested = false;
    for arg in args {
        #[cfg(target_os = "linux")]
        if arg
            .to_str()
            .is_some_and(crate::protocol_activation::desktop_flag)
        {
            continue;
        }
        count += 1;
        let raw = arg.to_string_lossy();
        if raw
            .get(..SCHEME.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(SCHEME))
        {
            requested = true;
            target = LocalPortal::from_uri(&raw, flavor);
        }
    }
    if !requested {
        Launch::Manager
    } else if count == 1 {
        target.map_or(Launch::Denied, Launch::Component)
    } else {
        Launch::Denied
    }
}

struct Lease(Mutex<Instant>);
impl Lease {
    fn touch(&self) {
        *self.0.lock().expect("local portal lease") = Instant::now();
    }
    #[cfg(any(windows, target_os = "linux"))]
    fn expired(&self) -> bool {
        self.0.lock().expect("local portal lease").elapsed() >= IDLE
    }
}

#[derive(Serialize)]
struct Link {
    id: String,
    label: String,
}

#[derive(Serialize)]
struct Context {
    client: PortalClient,
    action: &'static str,
    title: String,
    links: Vec<Link>,
}

#[tauri::command]
fn local_portal_context(
    target: State<'_, LocalPortal>,
    services: State<'_, ConnectionIpcState>,
) -> Result<Context, IpcError> {
    let portal =
        portal::enabled_portal(&services.flavor, target.client).ok_or_else(portal::unavailable)?;
    let links = portal
        .actions
        .iter()
        .filter_map(|action| match action {
            PortalAction::OpenUrl { id, label, .. }
                if target.kind == ConnectionImportKind::PortalStatus && id != "homepage" =>
            {
                Some(Link {
                    id: id.clone(),
                    label: label.clone(),
                })
            }
            _ => None,
        })
        .collect();
    Ok(Context {
        client: target.client,
        action: target.action(),
        title: portal.display_name.clone(),
        links,
    })
}

#[tauri::command(async)]
fn local_portal_privacy(privacy: State<'_, PrivacyMode>) -> bool {
    privacy.read().unwrap_or(true)
}

#[tauri::command]
async fn local_portal_status<R: Runtime>(
    refresh: bool,
    target: State<'_, LocalPortal>,
    view: Webview<R>,
    services: State<'_, ConnectionIpcState>,
    privacy: State<'_, PrivacyMode>,
    lease: State<'_, Lease>,
) -> Result<PortalAccountStatus, IpcError> {
    target.allow_status()?;
    if refresh {
        lease.touch();
    }
    let hidden = privacy.read().unwrap_or(true);
    let intent = if refresh {
        Read::Manual
    } else {
        Read::Automatic
    };
    let mut status =
        commands::read_portal_account(target.client, intent, view.app_handle(), &services).await?;
    if hidden || privacy.sidebar_hidden() || privacy.read().unwrap_or(true) {
        status.balance_cny = None;
        status.balance_usd = None;
        status.low_balance = false;
    }
    Ok(status)
}

#[tauri::command]
async fn local_portal_open<R: Runtime>(
    action_id: String,
    target: State<'_, LocalPortal>,
    view: Webview<R>,
    services: State<'_, ConnectionIpcState>,
    desktop: State<'_, PortalDesktop>,
    lease: State<'_, Lease>,
) -> Result<(), IpcError> {
    target.allow_status()?;
    lease.touch();
    let url = if action_id == "homepage" {
        let home = services
            .account
            .policy
            .homepage
            .as_ref()
            .ok_or_else(portal::unavailable)?;
        let status = commands::read_portal_account(
            target.client,
            Read::Cached,
            view.app_handle(),
            &services,
        )
        .await?;
        if status.mode != PortalAccountMode::InvalidKey {
            return Err(portal::unavailable());
        }
        portal::account_website(&services.flavor, target.client, &home.url)?
    } else {
        let portal::Destination::Website(url) =
            portal::destination(&services.flavor, target.client, &action_id)?
        else {
            return Err(portal::unavailable());
        };
        url
    };
    desktop.open_website(&url)
}

#[tauri::command(async)]
fn local_portal_preview(
    target: State<'_, LocalPortal>,
    state: State<'_, AppState>,
    services: State<'_, ConnectionIpcState>,
    privacy: State<'_, PrivacyMode>,
    lease: State<'_, Lease>,
) -> Result<SwitchPreview, IpcError> {
    target.switch_client()?;
    lease.touch();
    let id = services
        .enqueue_connection_link(&target.draft_link)
        .ok_or_else(portal::unavailable)?;
    let mut preview = commands::preview_connection_import(id, None, state, services)?;
    if privacy.read().unwrap_or(true) {
        preview.provider_host = None;
    }
    Ok(preview)
}

#[tauri::command(async)]
fn local_portal_confirm(
    confirmation: String,
    target: State<'_, LocalPortal>,
    state: State<'_, AppState>,
    services: State<'_, ConnectionIpcState>,
    lease: State<'_, Lease>,
) -> Result<ConnectionSlot, IpcError> {
    let client = target.switch_client()?;
    lease.touch();
    commands::confirm_connection_switch(client, confirmation, None, state, services)
}

#[tauri::command]
fn local_portal_discard(
    confirmation: String,
    target: State<'_, LocalPortal>,
    services: State<'_, ConnectionIpcState>,
    lease: State<'_, Lease>,
) -> Result<bool, IpcError> {
    target.switch_client()?;
    lease.touch();
    Ok(services.discard(&confirmation))
}

fn trusted_page(url: &tauri::Url) -> bool {
    matches!(
        url.as_str(),
        "tauri://localhost/portal-runtime.html"
            | "http://tauri.localhost/portal-runtime.html"
            | "https://tauri.localhost/portal-runtime.html"
    )
}

fn allowed_arguments(command: &str, body: &tauri::ipc::InvokeBody) -> bool {
    let tauri::ipc::InvokeBody::Json(value) = body else {
        return false;
    };
    let Some(args) = value.as_object() else {
        return false;
    };
    match command {
        "local_portal_context" | "local_portal_privacy" | "local_portal_preview" => args.is_empty(),
        "local_portal_status" => {
            args.len() == 1 && args.get("refresh").is_some_and(|v| v.is_boolean())
        }
        "local_portal_confirm" | "local_portal_discard" => {
            args.len() == 1
                && args
                    .get("confirmation")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.is_empty() && s.len() <= 256)
        }
        "local_portal_open" => {
            args.len() == 1
                && args
                    .get("actionId")
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.is_empty() && s.len() <= 64)
        }
        _ => false,
    }
}

fn component_handler<R: Runtime>() -> impl Fn(tauri::ipc::Invoke<R>) -> bool + Send + Sync + 'static
{
    tauri::generate_handler![
        local_portal_context,
        local_portal_status,
        local_portal_privacy,
        local_portal_preview,
        local_portal_confirm,
        local_portal_discard,
        local_portal_open
    ]
}

pub fn configure_local_portal<R: Runtime>(
    builder: tauri::Builder<R>,
    state: AppState,
    mut services: ConnectionIpcState,
    target: LocalPortal,
) -> tauri::Builder<R> {
    let state_root = state.coordinator.shared_state.base_dir();
    if target.kind == ConnectionImportKind::PortalStatus {
        services
            .account
            .enable_local_cooldown(state_root, &services.flavor.flavor_id);
    }
    let privacy = PrivacyMode::new(state_root);
    let dispatch = component_handler::<R>();
    builder
        .manage(target)
        .manage(privacy)
        .manage(state)
        .manage(services)
        .manage(Lease(Mutex::new(Instant::now())))
        .on_window_event(|window, event| {
            #[cfg(windows)]
            if window.label() == LABEL && matches!(event, tauri::WindowEvent::Destroyed) {
                // No window remains to receive another activation. A new portal can open
                // with its own temporary profile while this WebView2 environment drains.
                tauri_plugin_single_instance::destroy(window.app_handle());
            }
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if crate::evaluate_quit_block(&window.state::<AppState>()).is_some() {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(move |invoke| {
            let view = invoke.message.webview();
            if view.label() != LABEL
                || !view.url().is_ok_and(|url| trusted_page(&url))
                || !allowed_arguments(invoke.message.command(), invoke.message.payload())
            {
                invoke.resolver.reject(portal::unavailable());
                return true;
            }
            dispatch(invoke)
        })
}

pub fn create_window<R: Runtime>(
    app: &tauri::AppHandle<R>,
) -> tauri::Result<tauri::WebviewWindow<R>> {
    let target = app.state::<LocalPortal>();
    let services = app.state::<ConnectionIpcState>();
    let title = portal::enabled_portal(&services.flavor, target.client)
        .map_or("CCA", |p| p.display_name.as_str());
    let directory = tempfile::Builder::new().prefix("cca-portal-").tempdir()?;
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App(PAGE.into()))
        .title(title)
        .inner_size(470., 530.)
        .min_inner_size(320., 320.)
        .incognito(true)
        .data_directory(directory.path().join("webview"))
        .devtools(false)
        .disable_drag_drop_handler()
        .on_navigation(trusted_page)
        .on_new_window(|_, _| tauri::webview::NewWindowResponse::Deny)
        .build()?;
    #[cfg(windows)]
    let profile = {
        let release = windows_profile::BrowserRelease::default();
        release.watch(&window);
        BrowserProfile { directory, release }
    };
    #[cfg(not(windows))]
    let profile: BrowserProfile = directory;
    app.manage(Mutex::new(Some(profile)));
    Ok(window)
}

// Other platforms release the profile by simply dropping the temporary directory.
#[cfg(not(windows))]
type BrowserProfile = tempfile::TempDir;

#[cfg(windows)]
struct BrowserProfile {
    directory: tempfile::TempDir,
    release: windows_profile::BrowserRelease,
}

#[cfg(windows)]
impl Drop for BrowserProfile {
    fn drop(&mut self) {
        self.release.clean(&mut self.directory);
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn run(mut context: tauri::Context<tauri::Wry>, target: LocalPortal) {
    let scope = workbench::sha256_hex(target.draft_link.as_bytes());
    context
        .config_mut()
        .identifier
        .push_str(&format!(".portal.p{}", &scope[..24]));
    context.config_mut().app.windows.clear();
    let state = AppState::production().expect("unable to prepare local component");
    let services = ConnectionIpcState::production();
    let builder =
        tauri::Builder::default().plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window(LABEL) {
                app.state::<Lease>().touch();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }));
    let app = configure_local_portal(builder, state, services, target)
        .setup(|app| {
            app.manage(PortalDesktop::system(app));
            create_window(app.handle())?;
            let app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    let Some(window) = app.get_webview_window(LABEL) else {
                        break;
                    };
                    if app.state::<Lease>().expired()
                        && crate::evaluate_quit_block(&app.state::<AppState>()).is_none()
                    {
                        let _ = window.close();
                    }
                }
            });
            Ok(())
        })
        .build(context)
        .expect("unable to open local component");
    let code = run_window_loop(app);
    if code != 0 {
        std::process::exit(code);
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub fn run_window_loop(app: tauri::App<tauri::Wry>) -> i32 {
    let handle = app.handle().clone();
    let code = app.run_return(|app, event| match event {
        tauri::RunEvent::ExitRequested { api, code, .. } => {
            if crate::evaluate_quit_block(&app.state::<AppState>()).is_some() {
                api.prevent_exit();
                return;
            }
            #[cfg(windows)]
            if let Some(release) =
                app.try_state::<Mutex<Option<BrowserProfile>>>()
                    .and_then(|slot| {
                        let profile = slot.lock().expect("local browser profile");
                        profile.as_ref().map(|profile| profile.release.clone())
                    })
            {
                release.delay_exit(app, &api, code);
            }
            #[cfg(not(windows))]
            let _ = code;
        }
        #[cfg(windows)]
        tauri::RunEvent::Exit => windows_profile::detach(),
        _ => {}
    });
    // run_return releases native windows before we retire the temporary browser environment.
    let profile = handle
        .try_state::<Mutex<Option<BrowserProfile>>>()
        .and_then(|slot| slot.lock().expect("local browser profile").take());
    drop(handle);
    drop(profile);
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_or_mixed_component_launch_never_opens_the_manager() {
        let mut flavor = BuildFlavor::embedded().clone();
        flavor.client_portal = None;
        let launch = |args: &[&str]| launch_target(args.iter().map(OsString::from), &flavor);
        let malformed = format!("{}invalid", SCHEME.to_ascii_uppercase());
        let uri = "cca-portal://portal?flavor=x&portal=y&app=codex&action=account_status";
        assert!(matches!(launch(&[]), Launch::Manager));
        assert!(matches!(
            launch(&["cca://switch-mode?app=codex&mode=official"]),
            Launch::Manager
        ));
        for args in [
            vec![uri],
            vec![malformed.as_str()],
            vec![uri, uri],
            vec!["--extra", uri],
            vec![uri, "cca://switch-mode?app=codex&mode=official"],
        ] {
            assert!(matches!(launch(&args), Launch::Denied));
        }
    }
}
