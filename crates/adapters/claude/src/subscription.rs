// SPDX-License-Identifier: AGPL-3.0-only
//! Use the same reviewed labels on the subscription web UI and local gateway.
//! This block belongs to localization, independently of the optional account widget.
use super::{BTreeMap, ClaudeError, JsLiteralPatchStats, PackLocale, Result};

const START: &str = "/* CCA_CLAUDE_SUBSCRIPTION_BEGIN */";
const END: &str = "/* CCA_CLAUDE_SUBSCRIPTION_END */";
const SCRIPT: &str = include_str!("subscription.js");

// Keep the original single-message fixture readable. Real catalogs can
// replace any one message ID. The anchor must be executable code.
pub(super) fn supports(source: &str, catalog: &BTreeMap<String, String>) -> bool {
    if !source.contains("contextBridge")
        || ![
            "vWw9vwL+Z/",
            "T/mYgn/tX0",
            "4Ra8/3GqME",
            "ZH6tk+i+u/",
            "ApZ+pPbl3l",
            "dkucOJblFB",
        ]
        .iter()
        .any(|id| catalog.contains_key(*id))
    {
        return false;
    }
    let arena = oxc_allocator::Allocator::default();
    let Some(program) = crate::syntax::script(&arena, source) else {
        return false;
    };
    if crate::syntax::imported_bridge(&program) {
        return true;
    }
    // The legacy preload consists of a single global assignment. Generated
    // layers can follow it. Never infer other calls from a matching token.
    let tokens = &program.tokens;
    let token = |i: usize| tokens.get(i).map(|t| t.span().source_text(source));
    if !matches!(token(0), Some("const" | "var" | "let"))
        || token(2) != Some("=")
        || token(3) != Some("contextBridge")
        || token(4) != Some(";")
    {
        return false;
    }
    let rest = source[tokens[4].span().end as usize..].trim_start();
    tokens.len() <= 6 || rest.starts_with(START) || rest.starts_with(crate::CCA_CLAUDE_PORTAL_BEGIN)
}

pub(super) fn align(
    source: &str,
    locale: PackLocale,
    catalog: &BTreeMap<String, String>,
    originals: Option<&str>,
    stats: &mut JsLiteralPatchStats,
) -> Result<Option<String>> {
    if !supports(source, catalog) {
        return Ok(None);
    }
    let mut body = source.to_owned();
    match (source.find(START), source.find(END)) {
        (None, None) => (),
        (Some(a), Some(b))
            if a < b && source.matches(START).count() == 1 && source.matches(END).count() == 1 =>
        {
            let start = if source[..a].ends_with('\n') {
                a - 1
            } else {
                a
            };
            body.replace_range(start..b + END.len(), "");
        }
        _ => {
            return Err(ClaudeError::InvalidPack(
                "Claude 订阅界面汉化标记不完整".into(),
            ))
        }
    }
    // Link templates travel as JSON strings, never HTML. The renderer checks
    // paired tag names and actual link boundaries before touching text nodes.
    let linked = regex::Regex::new(
        r"^(?:[^<>{}]| > |</?[a-zA-Z][a-zA-Z0-9_]{0,47}>|\{privacy(?:Center|Policy)\})+$",
    )
    .expect("static subscription link pattern");
    // Only reviewed IDs qualify. Keep older regional wording as a fallback
    // when the subscription page has evicted its locale cache.
    let mut sources: BTreeMap<String, Vec<String>> =
        serde_json::from_str(include_str!("subscription_dynamic.json"))
            .expect("reviewed Claude subscription templates");
    sources.retain(|id, _| catalog.contains_key(id));
    // The web account language can differ from the manager's selected
    // region. Reuse just these templates, never install another full pack.
    for &other in PackLocale::bundled() {
        if other == locale || sources.is_empty() {
            continue;
        }
        let mut pack = i18n_pack::builtin_pack(i18n_pack::TargetApp::Claude, other)
            .map_err(|err| ClaudeError::InvalidPack(err.to_string()))?;
        for (id, variants) in &mut sources {
            if let Some(text) = pack.json_catalog.remove(id) {
                if text != catalog[id] && !variants.contains(&text) {
                    variants.push(text);
                }
            }
        }
    }
    if let Some(serde_json::Value::Object(mut entries)) =
        originals.and_then(|raw| serde_json::from_str(raw).ok())
    {
        for (id, variants) in &mut sources {
            if let Some(serde_json::Value::String(text)) = entries.remove(id) {
                if text.len() <= 4096
                    && text.contains("</")
                    && text != catalog[id]
                    && !variants.contains(&text)
                {
                    variants.push(text);
                }
            }
        }
    }
    let dynamic =
        serde_json::to_string(&sources).map_err(|err| ClaudeError::InvalidPack(err.to_string()))?;
    let labels: BTreeMap<_, _> = catalog
        .iter()
        .filter(|(id, value)| {
            id.len() == 10
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/".contains(&b))
                && !value.is_empty()
                && ((value.len() <= 512 && !value.contains(['{', '}', '<', '>', '\r', '\n']))
                    || (value.len() <= 4096
                        && (value.contains("</") || value.contains("{privacyCenter}"))
                        && (linked.is_match(value) || sources.contains_key(*id))))
        })
        .collect();
    let json = serde_json::to_string(&labels)
        .and_then(|data| serde_json::to_string(&data))
        .map_err(|err| ClaudeError::InvalidPack(err.to_string()))?;
    let serialized =
        serde_json::to_string(&locale).map_err(|err| ClaudeError::InvalidPack(err.to_string()))?;
    let at = body
        .find(crate::CCA_CLAUDE_PORTAL_BEGIN)
        .map(|pos| body[..pos].trim_end_matches('\n').len())
        .unwrap_or(body.len());
    body.insert_str(
        at,
        &format!(
            "\n{START}\n/*CCA_CLAUDE_SUBSCRIPTION_V1*/\n;(()=>{{\n{}\n;({SCRIPT}\n)({serialized}, {json},\n{dynamic});\n}})();\n{END}",
            super::token_count::FORMATTER
        ),
    );
    if body == source {
        stats.already_localized_count += 1;
        Ok(None)
    } else {
        stats.replaced_count += 1;
        Ok(Some(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_must_belong_to_the_selected_import_or_the_legacy_global() {
        let catalog = BTreeMap::from([("4Ra8/3GqME".into(), "test".into())]);
        for src in [
            "contextBridge.exposeInMainWorld('a',{});",
            "require('electron').contextBridge.exposeInMainWorld('a',{});",
            "import * as e from 'electron/renderer'; e.contextBridge.exposeInMainWorld('a',{});",
        ] {
            assert!(supports(src, &catalog), "{src}");
        }
        for src in [
            "import * as e from 'electron/renderer';other.contextBridge.exposeInMainWorld('a',{});",
            "import * as e from 'other';e.contextBridge.exposeInMainWorld('a',{});",
            "import {contextBridge} from 'other';contextBridge.exposeInMainWorld('a',{});",
            "import * as e from 'electron';function f(e){e.contextBridge.exposeInMainWorld('a',{});}",
            "const contextBridge = other; contextBridge.exposeInMainWorld('a',{});",
        ] {
            assert!(!supports(src, &catalog), "{src}");
        }
    }

    #[test]
    fn bundled_regions_keep_the_same_link_ids_and_literal_paths() {
        for &locale in PackLocale::bundled() {
            let pack = i18n_pack::builtin_pack(i18n_pack::TargetApp::Claude, locale).unwrap();
            let result = align(
                "const bridge = contextBridge;",
                locale,
                &pack.json_catalog,
                None,
                &mut JsLiteralPatchStats::default(),
            )
            .unwrap()
            .unwrap();
            let prefix = format!(")(\"{}\", ", locale.as_str());
            let args = result.rsplit_once(&prefix).unwrap().1;
            let json: String = serde_json::from_str(args.split_once(",\n").unwrap().0).unwrap();
            let actual: BTreeMap<String, String> = serde_json::from_str(&json).unwrap();
            for id in [
                "T/mYgn/tX0",
                "4Ra8/3GqME",
                "zI4J/bY/sY",
                "+thx9BbGTB",
                "kqcCIkBixG",
                "dkGD/7G772",
                "7qU7P9ErV3",
                "ZH6tk+i+u/",
                "ApZ+pPbl3l",
                "+kt/K7MgfU",
                "dkucOJblFB",
            ] {
                assert_eq!(actual[id], pack.json_catalog[id]);
            }
            assert!(!actual["ZH6tk+i+u/"].contains("<link></link>"));
            assert!(actual["dkGD/7G772"].contains(&actual["2gBYQxSkhh"]));
        }
    }

    #[test]
    fn carries_link_templates_as_data_and_does_not_expand_icu_or_html() {
        let labels = BTreeMap::from([
            ("vWw9vwL+Z/".to_owned(), "极致".to_owned()),
            ("T/mYgn/tX0".into(), "查看<a>域名</a>和<b>风险</b>".into()),
            (
                "4Ra8/3GqME".into(),
                "访问{privacyCenter}和{privacyPolicy}".into(),
            ),
            (
                "unsafeHref".into(),
                "不要注入<a href='external'>外部链接</a>".into(),
            ),
            (
                "dynamicMsg".into(),
                "{count, plural, other {<a>动态参数</a>}}".into(),
            ),
        ]);
        let output = align(
            "const bridge = contextBridge;",
            PackLocale::ZhCn,
            &labels,
            None,
            &mut JsLiteralPatchStats::default(),
        )
        .unwrap()
        .unwrap();
        let packed = output.rsplit_once(")(\"zh-CN\", ").unwrap().1;
        let data: String = serde_json::from_str(packed.split_once(",\n").unwrap().0).unwrap();
        let actual: BTreeMap<String, String> = serde_json::from_str(&data).unwrap();
        assert_eq!(actual.len(), 3);
        for id in ["T/mYgn/tX0", "4Ra8/3GqME", "vWw9vwL+Z/"] {
            assert_eq!(actual[id], labels[id]);
        }
    }

    #[test]
    fn stable_across_reapply_and_portal_removal() {
        let labels = BTreeMap::from([("vWw9vwL+Z/".to_owned(), "极致".to_owned())]);
        let mut stats = JsLiteralPatchStats::default();
        let orig = format!(
            "const x = contextBridge;\n{}\nwidget();\n{}",
            crate::CCA_CLAUDE_PORTAL_BEGIN,
            crate::CCA_CLAUDE_PORTAL_END
        );
        let patched = align(&orig, PackLocale::ZhCn, &labels, None, &mut stats)
            .unwrap()
            .unwrap();
        assert!(align(&patched, PackLocale::ZhCn, &labels, None, &mut stats)
            .unwrap()
            .is_none());
        let stripped = crate::strip_claude_portal_from_preload(&patched).unwrap();
        assert!(stripped.contains(START) && !stripped.contains("widget();"));
        let localized = align(&stripped, PackLocale::ZhHk, &labels, None, &mut stats)
            .unwrap()
            .unwrap();
        assert_eq!(localized.matches(START).count(), 1);
        assert!(localized.contains("\"zh-HK\""));
        assert!(align(
            &localized.replace(END, ""),
            PackLocale::ZhCn,
            &labels,
            None,
            &mut stats
        )
        .is_err());
        assert!(
            align("unrelated", PackLocale::ZhCn, &labels, None, &mut stats)
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn joint_legacy_bridge_assignment_must_resolve_to_its_actual_receiver() {
    let catalog = BTreeMap::from([("4Ra8/3GqME".into(), "test".into())]);
    for src in [
        "const x = contextBridge;",
        "const b=contextBridge;b.exposeInMainWorld('a',{});",
    ] {
        assert!(supports(src, &catalog), "{src}");
    }
    for src in [
        "import {contextBridge} from 'other';const b=contextBridge;b.exposeInMainWorld('a',{});",
        "const b=contextBridge;other.b.exposeInMainWorld('a',{});",
        "const b=contextBridge;function f(b){b.exposeInMainWorld('a',{});}",
        "function f(contextBridge){const b=contextBridge;b.exposeInMainWorld('a',{});}",
        "import * as e from 'electron';let b=e.contextBridge;b=other;b.exposeInMainWorld('a',{});",
        "const b=contextBridge;function f(){const contextBridge=other;contextBridge.exposeInMainWorld('a',{});}",
    ] {
        assert!(!supports(src,&catalog),"{src}");
    }
}

#[test]
fn joint_electron_bindings_keep_working_across_direct_aliases() {
    let catalog = BTreeMap::from([("4Ra8/3GqME".into(), "test".into())]);
    for src in [
        "import {contextBridge as bridge} from 'electron/renderer';const b=bridge;b.exposeInMainWorld('a',{});",
        "import * as e from 'electron';const b=e.contextBridge;b.exposeInMainWorld('a',{});",
        "const b = require('electron').contextBridge;b.exposeInMainWorld('a',{});",
        "import {contextBridge as b} from 'electron';(b).exposeInMainWorld('a',{});",
    ] {
        assert!(supports(src,&catalog),"{src}");
    }
}
