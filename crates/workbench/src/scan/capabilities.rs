//! Pure projection of one physical installation. This describes the possible
//! UI actions; the native command still revalidates the selection before work.
use super::{AllAppsScanReport, ClaudeInstallOption, ClaudeInstallation};
use crate::TargetApp;
use serde::{Deserialize, Serialize};

#[derive(ts_rs::TS, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LocalizationRoute {
    Unavailable,
    InPlace,
    CreatePortable,
    SelectPortable,
}

#[derive(ts_rs::TS, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LaunchRoute {
    Unavailable,
    Desktop,
    Store,
    CodexPortable,
}

#[derive(ts_rs::TS, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientCapabilityDescriptor {
    pub app: TargetApp,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub instance_id: Option<String>,
    pub install_root: Option<String>,
    pub install_kind: String,
    pub version: Option<String>,
    pub localization_route: LocalizationRoute,
    pub localization_reason: Option<String>,
    pub launch_route: LaunchRoute,
    pub can_backup: bool,
    pub can_restore: bool,
    pub can_disable_language: bool,
    pub can_prepare_runtime: bool,
    pub supports_in_process_plugin: bool,
    pub plugin_reason: Option<String>,
    pub ambiguous_installer: bool,
}

struct Installation<'a> {
    app: TargetApp,
    os: &'a str,
    kind: &'a str,
    root: Option<&'a str>,
    version: Option<&'a str>,
    detected: bool,
    has_main: bool,
    has_language_target: bool,
    portable_recommended: bool,
    other_portable: bool,
    copies: usize,
    backup: bool,
    localized: bool,
    portal_installed: bool,
}

impl Installation<'_> {
    fn describe(&self) -> ClientCapabilityDescriptor {
        let windows = self.os == "windows";
        let store = self.kind == "msix-store";
        let portable = self.kind == "portable";
        let clone_required = windows
            && match self.app {
                TargetApp::Codex => self.portable_recommended || store,
                TargetApp::Claude => store,
                TargetApp::Antigravity => false,
            };
        let rooted = self.detected && self.root.is_some_and(|p| !p.is_empty());
        let read_only = store || matches!(self.kind, "linux-system" | "linux-appimage");
        let localization_route = if !rooted {
            LocalizationRoute::Unavailable
        } else if clone_required && self.other_portable {
            LocalizationRoute::SelectPortable
        } else if clone_required {
            LocalizationRoute::CreatePortable
        } else if !read_only && self.has_language_target {
            LocalizationRoute::InPlace
        } else {
            LocalizationRoute::Unavailable
        };
        let localization_reason = match localization_route {
            LocalizationRoute::Unavailable if !self.detected => Some("尚未检测到客户端"),
            LocalizationRoute::Unavailable if read_only => Some("此安装目录只读，无法直接汉化"),
            LocalizationRoute::Unavailable => Some("未找到完整的应用文件，请重新扫描"),
            LocalizationRoute::SelectPortable => {
                Some("原版只读，请切换到已有的便携版进行汉化或还原")
            }
            _ => None,
        };
        let launch_route = if !rooted {
            LaunchRoute::Unavailable
        } else if windows && store {
            LaunchRoute::Store
        } else if windows && portable && self.app == TargetApp::Codex {
            LaunchRoute::CodexPortable
        } else {
            LaunchRoute::Desktop
        };
        let plugin_reason = if !windows {
            Some("此平台不提供进程内配置插件")
        } else if store && self.other_portable {
            Some("请切换到便携版安装插件")
        } else if self.app == TargetApp::Codex && !portable {
            Some("请先创建 Codex 便携副本")
        } else if store {
            Some("商店版请先创建便携副本")
        } else if !rooted || !self.has_main {
            Some("未找到完整的主程序文件，请重新扫描")
        } else {
            None
        };
        let can_backup = localization_route == LocalizationRoute::InPlace;
        let can_restore = can_backup && self.backup && (self.localized || self.portal_installed);
        ClientCapabilityDescriptor {
            app: self.app,
            instance_id: self.root.and_then(|root| {
                tx_engine::canonical_install_root_id(std::path::Path::new(root))
                    .ok()
                    .map(|(_, id)| id)
            }),
            install_root: self.root.map(str::to_owned),
            install_kind: self.kind.into(),
            version: self.version.map(str::to_owned),
            localization_route,
            localization_reason: localization_reason.map(str::to_owned),
            launch_route,
            can_backup,
            can_restore,
            can_disable_language: can_restore && self.localized,
            can_prepare_runtime: self.app == TargetApp::Claude && rooted && self.has_main,
            supports_in_process_plugin: plugin_reason.is_none(),
            plugin_reason: plugin_reason.map(str::to_owned),
            ambiguous_installer: windows && self.app == TargetApp::Antigravity && self.copies > 1,
        }
    }
}

fn has_portable(options: &[ClaudeInstallOption]) -> bool {
    options
        .iter()
        .any(|o| !o.active && o.install_kind == "portable")
}

pub(super) fn claude(
    os: &str,
    app: &ClaudeInstallation,
    options: &[ClaudeInstallOption],
) -> ClientCapabilityDescriptor {
    Installation {
        app: TargetApp::Claude,
        os,
        kind: &app.install_kind,
        root: app.install_root.as_deref(),
        version: app.app_version.as_deref(),
        detected: app.detected,
        has_main: app.app_asar_path.is_some(),
        has_language_target: app.frontend_asar_path.is_some() || app.app_asar_path.is_some(),
        portable_recommended: false,
        other_portable: has_portable(options),
        copies: options.len(),
        backup: app.has_backup,
        localized: app.localized,
        portal_installed: app.portal_installed,
    }
    .describe()
}

pub(super) fn for_scan(report: &AllAppsScanReport) -> Vec<ClientCapabilityDescriptor> {
    let codex = &report.codex;
    let ag = &report.antigravity;
    vec![
        Installation {
            app: TargetApp::Codex,
            os: &report.os,
            kind: &codex.install_kind,
            root: codex.install_root.as_deref(),
            version: codex.app_version.as_deref(),
            detected: codex.detected,
            has_main: codex.asar_path.is_some(),
            has_language_target: codex.asar_path.is_some(),
            portable_recommended: codex.portable_recommended,
            other_portable: has_portable(&report.codex_install_options),
            copies: report.codex_install_options.len(),
            backup: codex.has_backup,
            localized: codex.localized,
            portal_installed: codex.portal_installed,
        }
        .describe(),
        claude(&report.os, &report.claude, &report.claude_install_options),
        Installation {
            app: TargetApp::Antigravity,
            os: &report.os,
            kind: &ag.install_kind,
            root: ag.install_root.as_deref(),
            version: ag.app_version.as_deref(),
            detected: ag.detected,
            has_main: ag.asar_path.is_some(),
            has_language_target: ag.asar_path.is_some(),
            portable_recommended: false,
            other_portable: false,
            copies: report.antigravity_install_options.len(),
            backup: ag.has_backup,
            localized: ag.localized,
            portal_installed: ag.portal_installed,
        }
        .describe(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptor_distinguishes_store_portable_dual_archive_and_shared_installers() {
        let mut copy = Installation {
            app: TargetApp::Codex,
            os: "windows",
            kind: "msix-store",
            root: Some("C:/Store"),
            version: Some("1"),
            detected: true,
            has_main: true,
            has_language_target: true,
            portable_recommended: false,
            other_portable: false,
            copies: 1,
            backup: false,
            localized: false,
            portal_installed: false,
        };
        assert_eq!(
            copy.describe().localization_route,
            LocalizationRoute::CreatePortable
        );
        copy.other_portable = true;
        assert_eq!(
            copy.describe().localization_route,
            LocalizationRoute::SelectPortable
        );
        assert_eq!(copy.describe().launch_route, LaunchRoute::Store);
        assert!(!copy.describe().supports_in_process_plugin);
        copy.kind = "portable";
        copy.backup = true;
        assert!(!copy.describe().can_restore);
        copy.localized = true;
        assert!(copy.describe().can_restore);
        assert_eq!(copy.describe().launch_route, LaunchRoute::CodexPortable);
        copy.app = TargetApp::Claude;
        assert!(copy.describe().can_prepare_runtime);
        assert_eq!(copy.describe().launch_route, LaunchRoute::Desktop);
        copy.has_main = false;
        assert!(!copy.describe().supports_in_process_plugin);
        assert_eq!(
            copy.describe().localization_route,
            LocalizationRoute::InPlace
        );
        copy.app = TargetApp::Antigravity;
        copy.has_main = true;
        copy.copies = 2;
        assert!(copy.describe().ambiguous_installer);
        copy.os = "linux";
        copy.kind = "linux-system";
        assert!(!copy.describe().can_backup);
        assert_eq!(
            copy.describe().localization_route,
            LocalizationRoute::Unavailable
        );
        assert!(!copy.describe().supports_in_process_plugin);
    }
}
