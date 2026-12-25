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

/// Public text only. The user's search stays inside the webview. No client,
/// user profile, network or override pack is opened to provide this list.
#[derive(serde::Serialize, ts_rs::TS)]
pub struct LocalizationTerm {
    pub source: String,
    pub target: String,
}

pub fn get_localization_terms(
    app: TargetApp,
    locale: PackLocale,
) -> Result<Vec<LocalizationTerm>, WorkbenchError> {
    if !matches!(app, TargetApp::Claude | TargetApp::Antigravity) {
        return Err(WorkbenchError::precondition("此客户端没有离线对照表。"));
    }
    let pack = builtin_pack(app, locale)?;
    let mut seen = std::collections::HashSet::new();
    Ok(pack
        .entries
        .into_iter()
        .filter_map(|entry| {
            let source = entry.source.trim();
            let target = entry.target.trim();
            if source.is_empty()
                || target.is_empty()
                || source == target
                || !target
                    .chars()
                    .any(|c| ('\u{3400}'..='\u{9fff}').contains(&c))
                || !seen.insert((source.to_owned(), target.to_owned()))
            {
                return None;
            }
            Some(LocalizationTerm {
                source: source.into(),
                target: target.into(),
            })
        })
        .collect())
}

#[test]
fn offline_terms_only_include_bundled_ui_text() {
    assert!(get_localization_terms(TargetApp::Codex, PackLocale::ZhCn).is_err());
    for &locale in PackLocale::bundled() {
        for app in [TargetApp::Claude, TargetApp::Antigravity] {
            let terms = get_localization_terms(app, locale).unwrap();
            assert!(terms.len() > 1000);
            let expected = if locale == PackLocale::ZhCn {
                "设置"
            } else {
                "設定"
            };
            assert!(terms
                .iter()
                .any(|t| t.source == "Settings" && t.target == expected));
            let pairs: std::collections::HashSet<_> =
                terms.iter().map(|t| (&t.source, &t.target)).collect();
            assert_eq!(pairs.len(), terms.len());
        }
    }
}
