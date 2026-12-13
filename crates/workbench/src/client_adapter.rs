//! Compile-time policy for the desktop clients supported by the workbench.
use electron_state::{MacosBundleSyncMode, PlatformSignatureVerifier};
use i18n_pack::TargetApp;

pub(crate) struct ClientAdapter {
    pub kind: TargetApp,
    pub process_names: &'static [&'static str],
    pub pinned_verifier: Option<fn() -> PlatformSignatureVerifier>,
    pub alternate_gui: Option<&'static str>,
    pub bundle_sync: MacosBundleSyncMode,
    #[cfg(windows)]
    pub fallback_exe: Option<&'static str>,
}

impl ClientAdapter {
    pub fn find(app: &str) -> Option<&'static Self> {
        CLIENTS.iter().find(|client| client.kind.as_str() == app)
    }

    pub fn for_install(app: &str) -> Result<&'static Self, crate::WorkbenchError> {
        Self::find(app).ok_or_else(|| crate::WorkbenchError::precondition("不支持的桌面应用。"))
    }

    pub fn handles_store_publish(&self) -> bool {
        matches!(self.kind, TargetApp::Codex | TargetApp::Claude)
    }
}

static CLIENTS: [ClientAdapter; 3] = [
    ClientAdapter {
        kind: TargetApp::Claude,
        process_names: &["Claude.exe", "cowork-svc.exe", "Claude"],
        pinned_verifier: Some(PlatformSignatureVerifier::for_anthropic_claude),
        alternate_gui: None,
        bundle_sync: MacosBundleSyncMode::PlistAndFramework,
        #[cfg(windows)]
        fallback_exe: Some("Claude.exe"),
    },
    ClientAdapter {
        kind: TargetApp::Codex,
        process_names: &["Codex.exe", "Codex"],
        pinned_verifier: Some(PlatformSignatureVerifier::for_openai_codex),
        alternate_gui: Some("ChatGPT.exe"),
        bundle_sync: MacosBundleSyncMode::PlistAndFramework,
        #[cfg(windows)]
        fallback_exe: Some("Codex.exe"),
    },
    ClientAdapter {
        kind: TargetApp::Antigravity,
        process_names: &["Antigravity.exe", "Antigravity"],
        pinned_verifier: Some(PlatformSignatureVerifier::for_google_antigravity),
        alternate_gui: None,
        bundle_sync: MacosBundleSyncMode::PlistOnly,
        #[cfg(windows)]
        fallback_exe: None,
    },
];
