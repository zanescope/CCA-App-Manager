//! Read-only archive inspection and built-in language-pack summaries.

use crate::WorkbenchError;
use std::path::Path;

pub use asar_core::AsarSummary;
pub use i18n_pack::PackSummary;

use i18n_pack::{builtin_pack, PackLocale, TargetApp};

use crate::coordinator::OperationCoordinator;

pub fn inspect_asar_summary(
    coordinator: &OperationCoordinator,
    asar_path: &Path,
) -> Result<AsarSummary, WorkbenchError> {
    let path = coordinator.path_guard.validate_allowed(asar_path)?;
    let parsed = asar_core::open_header(&path)?;
    parsed.summarize(&path).map_err(WorkbenchError::from)
}

pub fn get_builtin_pack_summaries() -> Result<Vec<PackSummary>, WorkbenchError> {
    let mut out = Vec::new();
    for app in [TargetApp::Codex, TargetApp::Claude, TargetApp::Antigravity] {
        let pack = builtin_pack(app, PackLocale::ZhCn)?;
        out.push(pack.summarize("builtin")?);
    }
    Ok(out)
}
