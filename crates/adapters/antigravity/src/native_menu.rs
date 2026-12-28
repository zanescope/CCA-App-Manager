//! Native Electron dialogs and tray menus are outside the renderer DOM.
// SPDX-License-Identifier: AGPL-3.0-only
use std::collections::BTreeMap;

use crate::standalone_preload::visit_display_properties;
use crate::Result;
use asar_core::{AsarPatchSpec, ParsedAsar, ReplacementSink};
use i18n_pack::LocalizationPack;
use oxc_ast::ast::Expression;

const UI_MODULES: &[&str] = &[
    "dist/main.js",
    "dist/menu.js",
    "dist/remote/remoteManager.js",
    "dist/ipcHandlers.js",
    "dist/computer/desktopTrayController.js",
    "dist/updater.js",
    "dist/deviceChooser.js",
    "dist/cablev2.js",
    "dist/webviewPopupSecurity.js",
    "dist/webauthn.js",
];

fn translate_labels(source: &str, dictionary: &BTreeMap<&str, &str>, esm: bool) -> Option<String> {
    let mut ranges = BTreeMap::new();
    let mut collect = |expr: &Expression<'_>| {
        let Expression::StringLiteral(lit) = expr else {
            return;
        };
        let Some(original) = lit.value.as_str() else {
            return;
        };
        if let Some(&target) = dictionary.get(original).filter(|t| **t != original) {
            if let Ok(encoded) = serde_json::to_string(target) {
                ranges.insert((lit.span.start as usize, lit.span.end as usize), encoded);
            }
        }
    };
    // Never visit arbitrary strings, role/action IDs, computed keys, template
    // expressions, dynamic paths or user-supplied menu labels.
    let valid = visit_display_properties(source, esm, &mut |key, value| match (key, value) {
        ("buttons", Expression::ArrayExpression(arr)) => {
            for e in &arr.elements {
                if let Some(expr) = e.as_expression() {
                    collect(expr);
                }
            }
        }
        ("label", Expression::LogicalExpression(expr)) => collect(&expr.right),
        ("label" | "title" | "message" | "detail" | "buttonLabel", _) => collect(value),
        _ => (),
    });
    if !valid {
        return None;
    }
    let mut output = source.to_owned();
    for ((start, end), value) in ranges.into_iter().rev() {
        output.replace_range(start..end, &value);
    }
    if output != source && !visit_display_properties(&output, esm, &mut |_, _| {}) {
        return None;
    }
    Some(output)
}

pub(super) fn patch_native_menu(
    archive: &ParsedAsar,
    pack: &LocalizationPack,
    spec: &mut AsarPatchSpec,
    sink: &ReplacementSink<'_>,
) -> Result<Vec<String>> {
    let dictionary: BTreeMap<_, _> = pack
        .entries
        .iter()
        .map(|e| (e.source.as_str(), e.target.as_str()))
        .collect();
    let mut skipped = Vec::new();
    for &path in UI_MODULES {
        let Some(meta) = archive.entry(path) else {
            continue;
        };
        if meta.offset.is_none() || meta.unpacked || meta.is_symlink || meta.size > 2 * 1024 * 1024
        {
            skipped.push(format!("原生菜单 {path} 无法安全读取"));
            continue;
        }
        let (Ok(source), Ok(esm)) = (
            archive.read_entry_utf8(path),
            crate::esm_entry(archive, path),
        ) else {
            skipped.push(format!("原生菜单 {path} 缺少有效源码或模块类型"));
            continue;
        };
        let Some(result) = translate_labels(&source, &dictionary, esm) else {
            skipped.push(format!("原生菜单 {path} 语法校验未通过"));
            continue;
        };
        if result == source {
            continue;
        }
        if archive.entry(&format!("{path}c")).is_some()
            || archive.entry(&format!("{path}.jsc")).is_some()
        {
            skipped.push(format!("原生菜单 {path} 有伴生 .jsc 字节码"));
            continue;
        }
        spec.replace_output(path.to_owned(), result.into_bytes(), sink)?;
    }
    Ok(skipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_inserts_native_display_labels() {
        let mut fixture = asar_core::fixture::AsarFixtureBuilder::new();
        fixture.add_text("dist/menu.js",r#"const v = {label:'New Window', role:'New Window', id:'New Window', description:'New Window', title:'Connection info'};"#)
            .add_text("dist/other.js",r#"const v = {label:'New Window'};"#);
        let archive = asar_core::parse_asar_bytes(fixture.build_bytes().unwrap().0).unwrap();
        let pack = i18n_pack::builtin_pack(
            i18n_pack::TargetApp::Antigravity,
            i18n_pack::PackLocale::ZhCn,
        )
        .unwrap();
        let mut spec = AsarPatchSpec::for_archive(&archive);
        patch_native_menu(&archive, &pack, &mut spec, &asar_core::memory_replacement).unwrap();
        let output =
            String::from_utf8(spec.replacements["dist/menu.js"].read_bytes().unwrap()).unwrap();
        assert!(output.contains("新建窗口") && output.contains("连接信息"));
        assert_eq!(output.matches("New Window").count(), 3);
        assert_eq!(spec.replacements.len(), 1);
    }
}
