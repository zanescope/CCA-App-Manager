//! Desktop shortcuts resolve against the receiving distribution. No URL, file path,
//! connection request or confirmation ticket is accepted from the renderer.
use crate::connections::connection_import::ConnectionImportKind;
use crate::flavor::{
    BuildFlavor, ClientPortal, PortalAction, PortalHostPlacement, PortalPresentation,
};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use url::Url;
use workbench::{
    AntigravityAppPluginInstallResult, CodexNativeMcpInstallReport, ConnectionClient, IpcError,
    VerifiedInstallerLaunchResult, WorkbenchError,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Deserialize, Serialize, TS)]
#[serde(rename_all = "lowercase")]
pub enum PortalClient {
    Codex,
    Claude,
    Antigravity,
}

impl PortalClient {
    // The helper flag fixes the client. Older plugins do not send a reason.
    // Never pass the environment value itself to the HTTP client.
    pub(crate) fn balance_probe(self, reason: &str) -> workbench::PortalProbeKind {
        let reason = [
            "startup", "timer", "open", "focus", "switch", "manual", "turn",
        ]
        .into_iter()
        .find(|&allowed| allowed == reason)
        .unwrap_or("auto");
        workbench::PortalProbeKind::PluginBalance {
            client: self.name(),
            reason,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claude",
            Self::Antigravity => "antigravity",
        }
    }

    pub(crate) fn connection(self) -> Option<ConnectionClient> {
        match self {
            Self::Codex => Some(ConnectionClient::Codex),
            Self::Claude => Some(ConnectionClient::ClaudeDesktop),
            Self::Antigravity => None,
        }
    }

    pub(crate) fn status_connection(self) -> ConnectionClient {
        match self {
            Self::Codex => ConnectionClient::Codex,
            Self::Claude => ConnectionClient::ClaudeDesktop,
            Self::Antigravity => ConnectionClient::Antigravity,
        }
    }
}

pub(crate) fn unavailable() -> IpcError {
    WorkbenchError::precondition("此发行版未启用该入口。").into()
}

pub(crate) fn enabled_portal(flavor: &BuildFlavor, client: PortalClient) -> Option<&ClientPortal> {
    let portal = flavor.client_portal.as_ref()?;
    let enabled = match client {
        PortalClient::Codex => portal.clients.codex,
        PortalClient::Claude => portal.clients.claude,
        PortalClient::Antigravity => portal.clients.antigravity,
    };
    (!flavor
        .flavor_id
        .eq_ignore_ascii_case(workbench::default_flavor_id())
        && enabled)
        .then_some(portal)
}

pub(crate) fn native_menu_requested(portal: &ClientPortal, client: PortalClient) -> bool {
    let placement = match client {
        PortalClient::Codex => PortalHostPlacement::CodexNativeMenu,
        PortalClient::Claude => PortalHostPlacement::ClaudeNativeMenu,
        PortalClient::Antigravity => return false,
    };
    portal.requested_host_placements.contains(&placement)
}

pub(crate) fn official_link(flavor: &BuildFlavor, client: PortalClient) -> Option<String> {
    switch_link(flavor, client, "switch_official")
}

pub(crate) fn saved_provider_link(flavor: &BuildFlavor, client: PortalClient) -> Option<String> {
    switch_link(flavor, client, "switch_saved_provider")
}

fn switch_link(flavor: &BuildFlavor, client: PortalClient, action_id: &str) -> Option<String> {
    client.connection()?;
    let portal = enabled_portal(flavor, client)?;
    let has_switch = portal.actions.iter().any(
        |action| matches!(action, PortalAction::ManagerDeepLink { id, .. } if id == action_id),
    );
    has_switch.then(|| portal_link(flavor, portal, client, action_id))
}

pub(crate) const PORTAL_PREFIX: &str = "cca://portal?";
pub(crate) const COMPONENT_PREFIX: &str = "cca-portal://portal?";

// Launch Services delivers the manager scheme via RunEvent::Opened. Only
// Windows and Linux install a separate lightweight component.
pub(crate) fn host_portal_prefix(macos: bool) -> &'static str {
    if macos {
        PORTAL_PREFIX
    } else {
        COMPONENT_PREFIX
    }
}

fn portal_link(
    flavor: &BuildFlavor,
    portal: &ClientPortal,
    client: PortalClient,
    action: &str,
) -> String {
    format!(
        "{PORTAL_PREFIX}flavor={}&portal={}&app={}&action={action}",
        flavor.flavor_id,
        portal.portal_id,
        client.name()
    )
}

/// Build only account links admitted by this flavor's host policy.
pub fn account_link(flavor: &BuildFlavor, client: PortalClient) -> Option<String> {
    let portal = enabled_portal(flavor, client)?;
    // A shared account policy for Codex/Claude does not opt the IDE or
    // Antigravity App into a local link. Only an App-only policy does.
    if client == PortalClient::Antigravity
        && (portal.clients.codex
            || portal.clients.claude
            || portal.presentations.antigravity.is_some())
    {
        return None;
    }
    portal
        .status_enabled
        .then(|| portal_link(flavor, portal, client, "account_status"))
}

/// The receiver has already matched the portal authority and an empty or root path.
/// Compare the untouched query against the active build's complete, ordered authorization.
fn matches_issued_query(link: Option<String>, query: &str) -> bool {
    link.as_deref().and_then(|s| s.strip_prefix(PORTAL_PREFIX)) == Some(query)
}

pub(crate) fn query_target(
    query: &str,
    flavor: &BuildFlavor,
) -> Option<(ConnectionClient, ConnectionImportKind)> {
    use ConnectionImportKind::{Official, PortalStatus, SavedProvider};
    if matches_issued_query(account_link(flavor, PortalClient::Antigravity), query) {
        return Some((ConnectionClient::Antigravity, PortalStatus));
    }
    for (client, target) in [
        (PortalClient::Codex, ConnectionClient::Codex),
        (PortalClient::Claude, ConnectionClient::ClaudeDesktop),
    ] {
        for (kind, link) in [
            (PortalStatus, account_link(flavor, client)),
            (Official, official_link(flavor, client)),
            (SavedProvider, saved_provider_link(flavor, client)),
        ] {
            if matches_issued_query(link, query) {
                return Some((target, kind));
            }
        }
    }
    None
}

pub(crate) enum Destination {
    Website(Url),
    SwitchPreview(String),
}

pub(crate) fn destination(
    flavor: &BuildFlavor,
    client: PortalClient,
    action_id: &str,
) -> Result<Destination, IpcError> {
    let portal = enabled_portal(flavor, client).ok_or_else(unavailable)?;
    if action_id == "homepage" {
        return Err(unavailable());
    }
    for action in &portal.actions {
        match action {
            PortalAction::OpenUrl { id, url, .. } if id == action_id => {
                return account_website(flavor, client, url).map(Destination::Website);
            }
            PortalAction::ManagerDeepLink { id, .. }
                if id == action_id
                    && matches!(id.as_str(), "switch_official" | "switch_saved_provider") =>
            {
                client.connection().ok_or_else(unavailable)?;
                return Ok(Destination::SwitchPreview(portal_link(
                    flavor, portal, client, id,
                )));
            }
            _ => {}
        }
    }
    Err(unavailable())
}

pub(crate) fn account_website(
    flavor: &BuildFlavor,
    client: PortalClient,
    raw: &str,
) -> Result<Url, IpcError> {
    let portal = enabled_portal(flavor, client).ok_or_else(unavailable)?;
    let url = https_url(raw)?;
    if url.host_str().is_some_and(|host| {
        portal
            .allowed_portal_hosts
            .iter()
            .any(|entry| entry == host)
    }) {
        Ok(url)
    } else {
        Err(unavailable())
    }
}

/// Public plugin links. The logo uses the distribution's website, never the
/// key-dependent account homepage or the first quick link (usually top-up).
pub(crate) fn plugin_web_actions(
    flavor: &BuildFlavor,
    client: PortalClient,
) -> impl Iterator<Item = (&str, &str, &str)> {
    let actions = enabled_portal(flavor, client)
        .into_iter()
        .flat_map(|portal| &portal.actions)
        .filter_map(|action| match action {
            PortalAction::OpenUrl { id, label, url } if id != "homepage" && id != "website" => {
                Some((id.as_str(), label.as_str(), url.as_str()))
            }
            _ => None,
        });
    let website = flavor
        .branding
        .support_links
        .iter()
        .find(|link| link.id == "website")
        .filter(|link| account_website(flavor, client, &link.url).is_ok())
        .map(|link| ("website", link.label.as_str(), link.url.as_str()));
    actions.chain(website)
}

pub(crate) fn support_url(flavor: &BuildFlavor, id: &str) -> Result<Url, IpcError> {
    let link = flavor
        .branding
        .support_links
        .iter()
        .find(|link| link.id == id)
        .ok_or_else(unavailable)?;
    https_url(&link.url)
}

fn https_url(value: &str) -> Result<Url, IpcError> {
    let url = Url::parse(value).map_err(|_| unavailable())?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(unavailable());
    }
    Ok(url)
}

type OpenWebsite = dyn Fn(&Url) -> std::io::Result<()> + Send + Sync;

/// Native services supplied by the desktop shell. IPC callers can only choose configured IDs.
pub struct PortalDesktop {
    downloads: Option<std::path::PathBuf>,
    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    user_home: Option<std::path::PathBuf>,
    open: Box<OpenWebsite>,
}

impl PortalDesktop {
    pub fn new(
        downloads: Option<std::path::PathBuf>,
        open: impl Fn(&Url) -> std::io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        Self {
            downloads,
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            user_home: None,
            open: Box::new(open),
        }
    }

    #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
    pub fn with_user_home(mut self, home: Option<std::path::PathBuf>) -> Self {
        self.user_home = home;
        self
    }

    pub(crate) fn system<R: tauri::Runtime>(app: &tauri::App<R>) -> Self {
        use tauri::Manager;
        let desktop = Self::new(app.path().download_dir().ok(), system_open);
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        let desktop = desktop.with_user_home(app.path().home_dir().ok());
        desktop
    }

    pub(crate) fn open_website(&self, url: &Url) -> Result<(), IpcError> {
        (self.open)(url)
            .map_err(|_| WorkbenchError::precondition("系统浏览器未能打开该链接。").into())
    }

    pub(crate) fn downloads_dir(&self) -> Option<&std::path::Path> {
        self.downloads.as_deref()
    }

    pub(crate) fn reveal_in_downloads(
        &self,
        file_name: &str,
        expected_sha256: &str,
    ) -> Result<(), IpcError> {
        let dir = self
            .downloads
            .as_deref()
            .ok_or_else(|| WorkbenchError::precondition("无法定位系统下载目录。"))?;
        let (target, _) =
            workbench::validate_verified_download_file(dir, file_name, expected_sha256)?;
        system_reveal_file(&target, dir).map_err(|_| {
            WorkbenchError::precondition("未能打开系统文件管理器定位该安装包。").into()
        })
    }

    pub(crate) fn confirm_catalog_replacement(
        &self,
        state: &crate::AppState,
        confirmation: &str,
        confirmed: bool,
        accept_data_risk: bool,
        confirm_l1: bool,
    ) -> Result<workbench::coordinator::replacement::ReplacementStatus, IpcError> {
        let downloads = self.downloads.as_deref();
        state
            .coordinator
            .confirm_catalog_replacement(
                confirmation,
                confirmed,
                accept_data_risk,
                confirm_l1,
                downloads,
                state.process_probe.as_ref(),
                |verified| {
                    let dir = downloads.ok_or(std::io::ErrorKind::NotFound)?;
                    system_launch_verified_installer(&verified.path, verified.extension, dir)
                },
            )
            .map_err(Into::into)
    }

    pub(crate) fn launch_verified_installer(
        &self,
        state: &crate::AppState,
        app_id: &str,
        file_name: &str,
        expected_sha256: &str,
        probe: &dyn workbench::process_guard::ProcessProbe,
    ) -> Result<VerifiedInstallerLaunchResult, IpcError> {
        let clean_app_id = workbench::validate_app_id_for_launch(app_id)?;
        let dir = self
            .downloads
            .as_deref()
            .ok_or_else(|| WorkbenchError::precondition("无法定位系统下载目录。"))?;
        let verified =
            workbench::validate_verified_installer_for_execution(dir, file_name, expected_sha256)?;
        state
            .coordinator
            .launch_catalog_installer(&clean_app_id, &verified, probe, || {
                system_launch_verified_installer(&verified.path, verified.extension, dir)
            })
            .map_err(Into::into)
    }

    pub(crate) fn launch_manager_installer(
        file: &std::path::Path,
        extension: &str,
        dir: &std::path::Path,
    ) -> std::io::Result<String> {
        #[cfg(windows)]
        {
            if !matches!(extension, ".exe" | ".msi") {
                return Err(std::io::ErrorKind::Unsupported.into());
            }
            system_shell_open_path(file, dir)?;
            Ok("shell-open".into())
        }
        #[cfg(not(windows))]
        {
            let (mode, _, _) = system_launch_verified_installer(file, extension, dir)?;
            Ok(mode)
        }
    }
}

#[cfg(windows)]
fn system_shell_open_path(file: &std::path::Path, dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let file_wide: Vec<u16> = file.as_os_str().encode_wide().chain(Some(0)).collect();
    let dir_wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: Both pointers are NUL-terminated UTF-16 paths pointing to a SHA-256-verified
    // regular installer file inside the non-symlink downloads directory. No CLI arguments are passed.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::core::w!("open"),
            file_wide.as_ptr(),
            std::ptr::null(),
            dir_wide.as_ptr(),
            SW_SHOWNORMAL,
        )
    };
    if (result as isize) <= 32 {
        return Err(std::io::Error::other(format!(
            "installer shell open failed with code {}",
            result as isize
        )));
    }
    Ok(())
}

#[cfg(windows)]
fn system_launch_verified_installer(
    file: &std::path::Path,
    extension: &str,
    dir: &std::path::Path,
) -> std::io::Result<(String, Option<i32>, bool)> {
    use std::process::{Command, Stdio};
    match extension {
        ".exe" => {
            match Command::new(file)
                .current_dir(dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
            {
                Ok(status) => Ok(("direct-exe".into(), status.code(), true)),
                // ERROR_ELEVATION_REQUIRED (740): installer manifest requires UAC elevation.
                Err(err) if err.raw_os_error() == Some(740) => {
                    system_shell_open_path(file, dir)?;
                    Ok(("shell-elevated".into(), None, false))
                }
                Err(err) => Err(err),
            }
        }
        ".msi" => {
            let status = Command::new("msiexec.exe")
                .arg("/i")
                .arg(file)
                .current_dir(dir)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()?;
            Ok(("msiexec".into(), status.code(), true))
        }
        ".msix" | ".msixbundle" => {
            system_shell_open_path(file, dir)?;
            Ok(("system-open".into(), None, false))
        }
        _ => Err(std::io::ErrorKind::Unsupported.into()),
    }
}

// Only the system opening helper is expected to return promptly. Direct
// Windows installers keep their normal interactive wait and result codes.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn open_unix_installer(
    command: &mut std::process::Command,
    timeout: std::time::Duration,
) -> std::io::Result<()> {
    use std::{io, process::Stdio, time::Instant};
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let started = Instant::now();
    loop {
        let error = match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(_)) => return Err(io::Error::other("installer open failed")),
            Ok(None) if started.elapsed() < timeout => {
                std::thread::sleep(std::time::Duration::from_millis(20));
                continue;
            }
            Ok(None) => io::Error::from(io::ErrorKind::TimedOut),
            Err(error) => error,
        };
        // Limit cleanup to our own dispatch child. Never signal the process
        // group, already launched applications or package-manager services.
        let _ = child.kill();
        if child.try_wait().ok().flatten().is_none() {
            let _ = std::thread::Builder::new().spawn(move || child.wait());
        }
        return Err(error);
    }
}

#[cfg(target_os = "macos")]
fn system_launch_verified_installer(
    file: &std::path::Path,
    extension: &str,
    _dir: &std::path::Path,
) -> std::io::Result<(String, Option<i32>, bool)> {
    use std::process::Command;
    if !matches!(extension, ".dmg" | ".pkg") {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    open_unix_installer(
        Command::new("/usr/bin/open").arg(file),
        std::time::Duration::from_secs(30),
    )?;
    Ok(("system-open".into(), None, false))
}

#[cfg(target_os = "linux")]
fn xdg_open() -> std::io::Result<std::path::PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|p| p.is_absolute())
        .map(|p| p.join("xdg-open"))
        .find(|p| {
            p.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))
}

#[cfg(target_os = "linux")]
fn system_launch_verified_installer(
    file: &std::path::Path,
    extension: &str,
    _dir: &std::path::Path,
) -> std::io::Result<(String, Option<i32>, bool)> {
    use std::process::Command;
    if !matches!(extension, ".deb" | ".rpm") {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    open_unix_installer(
        Command::new(xdg_open()?).arg(file),
        std::time::Duration::from_secs(30),
    )?;
    Ok(("system-open".into(), None, false))
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn system_launch_verified_installer(
    _file: &std::path::Path,
    _extension: &str,
    _dir: &std::path::Path,
) -> std::io::Result<(String, Option<i32>, bool)> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(windows)]
fn system_reveal_file(file: &std::path::Path, _dir: &std::path::Path) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let mut arg = std::ffi::OsString::from("/select,");
    arg.push(file.as_os_str());
    Command::new("explorer.exe")
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[cfg(target_os = "macos")]
fn system_reveal_file(file: &std::path::Path, _dir: &std::path::Path) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let status = Command::new("/usr/bin/open")
        .arg("-R")
        .arg(file)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other("reveal failed"));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn system_reveal_file(_file: &std::path::Path, dir: &std::path::Path) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let status = Command::new(xdg_open()?)
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        return Err(std::io::Error::other("reveal failed"));
    }
    Ok(())
}

#[cfg(windows)]
fn system_open(url: &Url) -> std::io::Result<()> {
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let url: Vec<u16> = url.as_str().encode_utf16().chain(Some(0)).collect();
    // SAFETY: the input is a NUL-terminated HTTPS URL. ShellExecuteW receives no executable
    // arguments or working directory and does not retain the supplied address.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            windows_sys::core::w!("open"),
            url.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if (result as isize) <= 32 {
        return Err(std::io::Error::other("browser launch failed"));
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn system_open(url: &Url) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    #[cfg(target_os = "linux")]
    let opener = xdg_open()?;
    #[cfg(target_os = "macos")]
    let opener = "/usr/bin/open";
    let status = Command::new(opener)
        .arg(url.as_str())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else {
        Err(std::io::Error::other("browser launch failed"))
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn system_open(_url: &Url) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

#[cfg(any(cca_client_portal, test))]
pub(crate) struct ClientPortalPackage {
    pub filename: String,
    pub bytes: Vec<u8>,
}

#[cfg(any(cca_client_portal, test))]
fn save_package(
    directory: &std::path::Path,
    package: ClientPortalPackage,
) -> std::io::Result<String> {
    use std::{
        io::{Error, ErrorKind, Write},
        path::Path,
    };
    let filename = Path::new(&package.filename);
    let stem = filename.file_stem().and_then(|s| s.to_str());
    let ext = filename.extension().and_then(|s| s.to_str());
    let (Some(stem), Some(ext)) = (stem, ext) else {
        return Err(ErrorKind::InvalidInput.into());
    };
    if filename.file_name() != Some(filename.as_os_str()) {
        return Err(ErrorKind::InvalidInput.into());
    }
    std::fs::create_dir_all(directory)?;
    let mut staged = tempfile::NamedTempFile::new_in(directory)?;
    staged.write_all(&package.bytes)?;
    staged.as_file().sync_all()?;
    for n in 1..=1000 {
        let name = if n == 1 {
            package.filename.clone()
        } else {
            format!("{stem} ({n}).{ext}")
        };
        match staged.persist_noclobber(directory.join(&name)) {
            Ok(_) => return Ok(name),
            Err(e) if e.error.kind() == ErrorKind::AlreadyExists => staged = e.file,
            Err(e) => return Err(e.error),
        }
    }
    Err(Error::new(
        ErrorKind::AlreadyExists,
        "all export names are in use",
    ))
}

pub(crate) fn export(
    desktop: &PortalDesktop,
    flavor: &BuildFlavor,
    client: PortalClient,
    presentation: Option<PortalPresentation>,
) -> Result<String, IpcError> {
    let portal = enabled_portal(flavor, client).ok_or_else(unavailable)?;
    let allowed = match presentation {
        None => true,
        Some(PortalPresentation::MacServicesMenu) => native_menu_requested(portal, client),
        Some(_) => {
            presentation
                == match client {
                    PortalClient::Codex => portal.presentations.codex,
                    PortalClient::Claude => portal.presentations.claude,
                    PortalClient::Antigravity => portal.presentations.antigravity,
                }
        }
    };
    if !allowed {
        return Err(unavailable());
    }
    #[cfg(any(cca_client_portal, test))]
    {
        use crate::portal_package;
        let package = match (client, presentation) {
            (_, None) => portal_package::export(flavor, client),
            (_, Some(PortalPresentation::MacServicesMenu)) => {
                portal_package::mac_services::export(flavor, client)
            }
            (PortalClient::Codex | PortalClient::Claude, Some(PortalPresentation::Sidebar)) => {
                portal_package::sidebar::export(flavor, client)
            }
            (PortalClient::Antigravity, Some(PortalPresentation::IdeStatusBar)) => {
                portal_package::statusbar::export_statusbar(flavor)
            }
            _ => return Err(unavailable()),
        }
        .map_err(|_| unavailable())?;
        let save_error = || WorkbenchError::precondition("无法将扩展包保存到系统下载目录。");
        let dir = desktop.downloads.as_deref().ok_or_else(save_error)?;
        save_package(dir, package).map_err(|_| save_error().into())
    }
    #[cfg(not(any(cca_client_portal, test)))]
    {
        let _ = &desktop.downloads;
        Err(unavailable())
    }
}

pub(crate) fn install_antigravity_app_plugin(
    desktop: &PortalDesktop,
    flavor: &BuildFlavor,
    coordinator: &workbench::coordinator::OperationCoordinator,
) -> Result<AntigravityAppPluginInstallResult, IpcError> {
    #[cfg(all(
        any(windows, target_os = "linux", target_os = "macos"),
        any(cca_client_portal, test)
    ))]
    {
        let client = PortalClient::Antigravity;
        let portal = enabled_portal(flavor, client).ok_or_else(unavailable)?;
        let home = desktop.user_home.as_deref().ok_or_else(|| {
            WorkbenchError::precondition("无法定位当前用户的 Antigravity App 插件目录。")
        })?;
        let package = crate::portal_package::export(flavor, client).map_err(|_| unavailable())?;
        let name = crate::portal_package::package_name(flavor, &portal.portal_id);
        coordinator
            .install_antigravity_app_plugin(home, &name, &package.bytes)
            .map_err(|error| {
                WorkbenchError::new(error.code, "安装插件未完成，请核对目录后重试或导出 ZIP。")
                    .into()
            })
    }
    #[cfg(not(all(
        any(windows, target_os = "linux", target_os = "macos"),
        any(cca_client_portal, test)
    )))]
    {
        let _ = (&desktop, flavor, coordinator);
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        let _ = &desktop.user_home;
        Err(unavailable())
    }
}

pub(crate) fn install_codex_native_mcp_plugin(
    flavor: &BuildFlavor,
    coordinator: &workbench::coordinator::OperationCoordinator,
) -> Result<CodexNativeMcpInstallReport, IpcError> {
    #[cfg(any(cca_client_portal, test))]
    {
        let client = PortalClient::Codex;
        let portal = enabled_portal(flavor, client).ok_or_else(unavailable)?;
        if portal.presentations.codex != Some(PortalPresentation::Sidebar) {
            return Err(unavailable());
        }
        let package =
            crate::portal_package::sidebar::export(flavor, client).map_err(|_| unavailable())?;
        let name = format!(
            "{}-sidebar",
            crate::portal_package::package_name(flavor, &portal.portal_id)
        );
        let cca_exe = std::env::current_exe().map_err(|e| {
            WorkbenchError::precondition(format!("无法定位当前 CCA 可执行文件：{e}"))
        })?;
        coordinator
            .install_codex_native_mcp_plugin(&name, &package.bytes, &cca_exe)
            .map_err(Into::into)
    }
    #[cfg(not(any(cca_client_portal, test)))]
    {
        let _ = (flavor, coordinator);
        Err(unavailable())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plugin_balance_tags_only_use_fixed_client_and_reason_values() {
        for (client, name) in [
            (PortalClient::Codex, "codex"),
            (PortalClient::Claude, "claude"),
            (PortalClient::Antigravity, "antigravity"),
        ] {
            for reason in [
                "startup", "timer", "open", "focus", "switch", "manual", "turn", "auto",
            ] {
                assert_eq!(
                    client.balance_probe(reason),
                    workbench::PortalProbeKind::PluginBalance {
                        client: name,
                        reason
                    },
                );
            }
            for invalid in ["", "turn\r\nOther: data", "secret", "Manual"] {
                assert_eq!(client.balance_probe(invalid), client.balance_probe("auto"));
            }
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn unix_installer_dispatch_requires_a_timely_successful_opener_exit() {
        use std::{io::ErrorKind, process::Command, time::Duration};
        let budget = Duration::from_secs(3);
        assert!(open_unix_installer(&mut Command::new("/usr/bin/true"), budget).is_ok());
        assert_eq!(
            open_unix_installer(&mut Command::new("/usr/bin/false"), budget)
                .unwrap_err()
                .kind(),
            ErrorKind::Other,
        );
        assert_eq!(
            open_unix_installer(&mut Command::new("/nonexistent-cca-opener"), budget)
                .unwrap_err()
                .kind(),
            ErrorKind::NotFound,
        );
        assert_eq!(
            open_unix_installer(
                Command::new("/bin/sleep").arg("2"),
                Duration::from_millis(30)
            )
            .unwrap_err()
            .kind(),
            ErrorKind::TimedOut,
        );
    }

    #[test]
    fn concurrent_exports_preserve_existing_and_publish_complete_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        std::fs::write(path.join("cca.zip"), b"existing").unwrap();
        std::thread::scope(|scope| {
            let jobs: Vec<_> = (1..=4)
                .map(|value| {
                    scope.spawn(move || {
                        let bytes = vec![value; 4096];
                        let name = save_package(
                            path,
                            ClientPortalPackage {
                                filename: "cca.zip".into(),
                                bytes: bytes.clone(),
                            },
                        )
                        .unwrap();
                        assert_eq!(std::fs::read(path.join(name)).unwrap(), bytes);
                    })
                })
                .collect();
            for job in jobs {
                job.join().unwrap();
            }
        });
        assert_eq!(std::fs::read(path.join("cca.zip")).unwrap(), b"existing");
        assert_eq!(std::fs::read_dir(path).unwrap().count(), 5);
    }
}
