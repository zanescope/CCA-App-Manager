//! Zero-plugin Antigravity App (`2.38.0`+) in-process fixed bottom bar, native tray menu,
//! and in-window `language_server` gateway route-switch ASAR patch planner.
//!
//! Design properties:
//! - Pure `app.asar` patch (zero modifications to `Antigravity.exe` — preserves Windows
//!   Authenticode signature because `EnableEmbeddedAsarIntegrityValidation` is disabled).
//! - Uses dedicated sentinel markers (`CCA_AG_PORTAL_BEGIN` / `CCA_AG_PORTAL_END`) completely
//!   orthogonal to localization (`CCA_I18N_BEGIN` / `CCA_I18N_END`), so localization and
//!   portal compose in either order and remove independently.
//! - Fails closed if any structural anchor in `dist/preload.js`, `dist/languageServer.js`,
//!   `dist/main.js`, or `dist/tray.js` is absent or ambiguous.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use asar_core::{AsarPatchSpec, ParsedAsar};
use serde::{Deserialize, Serialize};

use crate::{AntigravityError, Result};

pub const CCA_AG_PORTAL_BEGIN: &str = "/* CCA_AG_PORTAL_BEGIN */";
pub const CCA_AG_PORTAL_END: &str = "/* CCA_AG_PORTAL_END */";

pub const PORTAL_MAIN_MODULE_ENTRY: &str = "dist/cca-ag-portal.cjs";
const PRELOAD_ENTRY: &str = "dist/preload.js";
const LANGUAGE_SERVER_ENTRY: &str = "dist/languageServer.js";
const MAIN_ENTRY: &str = "dist/main.js";

const LS_ENV_ANCHOR: &str = "const env = { ...process.env, ...loginShellEnv };";
const LS_START_MONITOR_ANCHOR: &str =
    "async function startAndMonitorLanguageServer(port, csrf, options = {}) {";
const MAIN_BOOT_ANCHOR: &str =
    "(0, updater_1.initAutoUpdater)(HEADLESS, settingsService);\n    hasStartedMainApplication = true;";

const PORTAL_MAIN_JS: &str = include_str!("portal/main.cjs");
const PORTAL_WIDGET_JS: &str = include_str!("../../shared/portal-widget.js");
const PORTAL_PRELOAD_JS: &str = include_str!("portal/preload.js");

/// Allowlisted web action opened via Electron `shell.openExternal` by action ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityPortalWebAction {
    pub id: String,
    pub label: String,
    pub url: String,
}

/// Non-secret configuration embedded into the Antigravity App portal bootstrap.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityPortalConfig {
    pub brand_name: String,
    pub route_state_path: String,
    pub balance_endpoint_url: Option<String>,
    pub website_url: Option<String>,
    pub allow_route_switch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge_icon_data_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme_accent: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<AntigravityPortalWebAction>,
}

#[derive(Debug, Clone)]
pub struct AntigravityPortalPatchPlan {
    pub spec: AsarPatchSpec,
    pub already_up_to_date: bool,
    pub touched_entries: Vec<String>,
}

fn strip_portal_sentinels(source: &str) -> Result<String> {
    let mut out = source.to_string();
    loop {
        let start = out.find(CCA_AG_PORTAL_BEGIN);
        let end = out.find(CCA_AG_PORTAL_END);
        match (start, end) {
            (None, None) => break,
            (Some(s), Some(e)) if e >= s => {
                let tail_start = e + CCA_AG_PORTAL_END.len();
                let mut remove_start = s;
                if remove_start > 0 && out.as_bytes()[remove_start - 1] == b'\n' {
                    remove_start -= 1;
                }
                out.replace_range(remove_start..tail_start, "");
            }
            _ => {
                return Err(AntigravityError::CorruptSentinelBlock(
                    "检测到不完整的 CCA_AG_PORTAL 哨兵块。".into(),
                ));
            }
        }
    }
    Ok(out)
}

fn inject_after_unique_anchor(
    entry: &str,
    source: &str,
    anchor: &str,
    payload: &str,
) -> Result<String> {
    let clean = strip_portal_sentinels(source)?;
    let matches: Vec<_> = clean.match_indices(anchor).collect();
    if matches.len() != 1 {
        return Err(AntigravityError::PortalAnchorMissing(format!(
            "{entry} 未能唯一匹配锚点（命中 {} 次）",
            matches.len()
        )));
    }
    let insert_pos = matches[0].0 + anchor.len();
    let wrapped = format!("\n{CCA_AG_PORTAL_BEGIN}\n{payload}\n{CCA_AG_PORTAL_END}");
    let mut out = String::with_capacity(clean.len() + wrapped.len());
    out.push_str(&clean[..insert_pos]);
    out.push_str(&wrapped);
    out.push_str(&clean[insert_pos..]);
    Ok(out)
}

fn patch_language_server(source: &str) -> Result<String> {
    let clean = strip_portal_sentinels(source)?;
    let env_matches: Vec<_> = clean.match_indices(LS_ENV_ANCHOR).collect();
    let mon_matches: Vec<_> = clean.match_indices(LS_START_MONITOR_ANCHOR).collect();
    if env_matches.len() != 1 || mon_matches.len() != 1 {
        return Err(AntigravityError::PortalAnchorMissing(format!(
            "{LANGUAGE_SERVER_ENTRY} 锚点校验失败（env={}, monitor={}）",
            env_matches.len(),
            mon_matches.len()
        )));
    }

    let env_hook = "if (typeof globalThis.__ccaAgPortalApplyLsEnv === 'function') { globalThis.__ccaAgPortalApplyLsEnv(env); }";
    let with_env =
        inject_after_unique_anchor(LANGUAGE_SERVER_ENTRY, &clean, LS_ENV_ANCHOR, env_hook)?;

    let mon_pos = with_env
        .find(LS_START_MONITOR_ANCHOR)
        .ok_or_else(|| AntigravityError::PortalAnchorMissing(LANGUAGE_SERVER_ENTRY.into()))?
        + LS_START_MONITOR_ANCHOR.len();
    let capture_args = format!(
        "\n{CCA_AG_PORTAL_BEGIN}\nglobalThis.__ccaAgPortalLastLsArgs = {{ port, csrf, options }};\n{CCA_AG_PORTAL_END}"
    );
    let mut out = String::with_capacity(with_env.len() + capture_args.len() + 320);
    out.push_str(&with_env[..mon_pos]);
    out.push_str(&capture_args);
    out.push_str(&with_env[mon_pos..]);
    out.push_str(&format!(
        "\n{CCA_AG_PORTAL_BEGIN}\nexports.ccaRestartForRoute = async function ccaRestartForRoute() {{\n  const last = globalThis.__ccaAgPortalLastLsArgs;\n  if (!last) throw new Error('language_server_not_initialized');\n  await killLanguageServer();\n  return startAndMonitorLanguageServer(last.port, last.csrf, last.options);\n}};\n{CCA_AG_PORTAL_END}"
    ));
    Ok(out)
}

fn contains_portal_sentinel(raw: &str) -> bool {
    [
        CCA_AG_PORTAL_BEGIN,
        CCA_AG_PORTAL_END,
        crate::CCA_I18N_BEGIN,
        crate::CCA_I18N_END,
        "CCA_CLAUDE_PORTAL_BEGIN",
        "CCA_CLAUDE_PORTAL_END",
    ]
    .iter()
    .any(|m| raw.contains(m))
}

/// Transplant the committed portal hook into a fresh localization of the same build.
/// The caller has verified both the original and active archive hashes.
pub(super) fn preserve_portal(entry: &str, original: &str, live: &str) -> Result<String> {
    if !live.contains(CCA_AG_PORTAL_BEGIN) && !live.contains(CCA_AG_PORTAL_END) {
        return strip_portal_sentinels(original);
    }
    let (_, tail) = live
        .split_once(CCA_AG_PORTAL_BEGIN)
        .ok_or_else(|| AntigravityError::CorruptSentinelBlock(entry.into()))?;
    let (payload, _) = tail
        .split_once(CCA_AG_PORTAL_END)
        .filter(|_| {
            live.matches(CCA_AG_PORTAL_BEGIN).count() == 1
                && live.matches(CCA_AG_PORTAL_END).count() == 1
        })
        .ok_or_else(|| AntigravityError::CorruptSentinelBlock(entry.into()))?;
    if entry == MAIN_ENTRY {
        inject_after_unique_anchor(
            entry,
            &original.replace("\r\n", "\n"),
            MAIN_BOOT_ANCHOR,
            payload.trim_matches('\n'),
        )
    } else {
        Ok(format!(
            "{}\n{CCA_AG_PORTAL_BEGIN}{payload}{CCA_AG_PORTAL_END}",
            strip_portal_sentinels(original)?
        ))
    }
}

fn patch_main(source: &str, config: &AntigravityPortalConfig) -> Result<String> {
    let clean = strip_portal_sentinels(source)?;
    let normalized = clean.replace("\r\n", "\n");
    let matches: Vec<_> = normalized.match_indices(MAIN_BOOT_ANCHOR).collect();
    if matches.len() != 1 {
        return Err(AntigravityError::PortalAnchorMissing(format!(
            "{MAIN_ENTRY} 启动锚点未唯一匹配（命中 {} 次）",
            matches.len()
        )));
    }
    let cfg_json = serde_json::to_string(config)
        .map_err(|e| AntigravityError::InvalidGatewayConfig(e.to_string()))?
        .replace('/', r"\u002f");
    let hook = format!(
        "require('./cca-ag-portal.cjs').install({{ languageServer: languageServer_1, config: {cfg_json} }});"
    );
    inject_after_unique_anchor(MAIN_ENTRY, &normalized, MAIN_BOOT_ANCHOR, &hook)
}

fn patch_preload(source: &str) -> Result<String> {
    let clean = strip_portal_sentinels(source)?;
    Ok(format!(
        "{clean}\n{CCA_AG_PORTAL_BEGIN}\n{PORTAL_WIDGET_JS}\n{PORTAL_PRELOAD_JS}\n{CCA_AG_PORTAL_END}"
    ))
}

fn read_text_entry(parsed: &ParsedAsar, rel: &str) -> Result<String> {
    if parsed.entry(rel).is_none() {
        return Err(AntigravityError::PortalAnchorMissing(format!(
            "归档缺少 {rel}"
        )));
    }
    parsed
        .read_entry_utf8(rel)
        .map_err(|_| AntigravityError::PortalAnchorMissing(format!("{rel} 不是有效 UTF-8 文本")))
}

/// Build an idempotent pure-ASAR patch plan adding the in-process fixed bottom bar,
/// tray switcher, and in-window `language_server` gateway reload to Antigravity App `2.38.0`+.
/// Preserves any existing `CCA_I18N` localization sentinel block in `dist/preload.js`.
pub fn build_antigravity_portal_patch_plan(
    asar_bytes: &[u8],
    config: &AntigravityPortalConfig,
) -> Result<AntigravityPortalPatchPlan> {
    plan_antigravity_portal_with(config, &asar_core::memory_replacement, || {
        Ok(asar_core::parse_asar_bytes(asar_bytes.to_vec())?)
    })
}

/// File-backed variant using `open_header` + replacement sink to keep memory bounded on large ASARs.
pub fn plan_antigravity_portal_file(
    asar_path: &std::path::Path,
    config: &AntigravityPortalConfig,
    sink: &asar_core::ReplacementSink<'_>,
) -> Result<AntigravityPortalPatchPlan> {
    plan_antigravity_portal_with(config, sink, || Ok(asar_core::open_header(asar_path)?))
}

fn plan_antigravity_portal_with(
    config: &AntigravityPortalConfig,
    sink: &asar_core::ReplacementSink<'_>,
    open: impl FnOnce() -> Result<ParsedAsar>,
) -> Result<AntigravityPortalPatchPlan> {
    if config.brand_name.trim().is_empty()
        || config.brand_name.chars().any(char::is_control)
        || contains_portal_sentinel(&config.brand_name)
        || contains_portal_sentinel(&config.route_state_path)
    {
        return Err(AntigravityError::InvalidGatewayConfig(
            "门户配置包含非法品牌名、控制字符或保留哨兵标记。".into(),
        ));
    }
    if let Some(url) = &config.balance_endpoint_url {
        crate::gateway::validate_https_endpoint(url)?;
    }
    if let Some(url) = &config.website_url {
        crate::gateway::validate_https_endpoint(url)?;
    }
    if let Some(icon) = &config.badge_icon_data_url {
        let valid_prefix = icon.starts_with("data:image/svg+xml;base64,")
            || icon.starts_with("data:image/png;base64,");
        if !valid_prefix
            || icon.len() > 700_000
            || icon.chars().any(char::is_control)
            || contains_portal_sentinel(icon)
        {
            return Err(AntigravityError::InvalidGatewayConfig(
                "门户图标必须是安全的内联 SVG/PNG Data URL。".into(),
            ));
        }
    }
    if let Some(accent) = &config.theme_accent {
        if accent.len() != 7
            || !accent.starts_with('#')
            || !accent[1..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(AntigravityError::InvalidGatewayConfig(
                "门户主题色必须是 6 位十六进制颜色值。".into(),
            ));
        }
    }
    if config.actions.len() > 6 {
        return Err(AntigravityError::InvalidGatewayConfig(
            "门户快捷链接数量超出上限（最多 6 项）。".into(),
        ));
    }
    for action in &config.actions {
        if action.id.trim().is_empty()
            || action.label.trim().is_empty()
            || action.id.chars().any(char::is_control)
            || action.label.chars().any(char::is_control)
            || contains_portal_sentinel(&action.id)
            || contains_portal_sentinel(&action.label)
        {
            return Err(AntigravityError::InvalidGatewayConfig(
                "门户快捷链接包含非法标识、标签或保留哨兵标记。".into(),
            ));
        }
        crate::gateway::validate_https_endpoint(&action.url)?;
    }

    let parsed = open()?;
    let preload_orig = read_text_entry(&parsed, PRELOAD_ENTRY)?;
    let ls_orig = read_text_entry(&parsed, LANGUAGE_SERVER_ENTRY)?;
    let main_orig = read_text_entry(&parsed, MAIN_ENTRY)?;

    let preload_next = patch_preload(&preload_orig)?;
    let ls_next = patch_language_server(&ls_orig)?;
    let main_next = patch_main(&main_orig, config)?;
    let helper_exists = parsed.entry(PORTAL_MAIN_MODULE_ENTRY).is_some();
    let existing_helper = if helper_exists {
        parsed.read_entry_bytes(PORTAL_MAIN_MODULE_ENTRY).ok()
    } else {
        None
    };

    let already_up_to_date = preload_next == preload_orig
        && ls_next == ls_orig
        && main_next == main_orig.replace("\r\n", "\n")
        && existing_helper.as_deref() == Some(PORTAL_MAIN_JS.as_bytes());

    let mut spec = AsarPatchSpec::for_archive(&parsed);
    if !already_up_to_date {
        spec.replace_output(PRELOAD_ENTRY, preload_next.into_bytes(), sink)?;
        spec.replace_output(LANGUAGE_SERVER_ENTRY, ls_next.into_bytes(), sink)?;
        spec.replace_output(MAIN_ENTRY, main_next.into_bytes(), sink)?;
        let helper_payload = sink(PORTAL_MAIN_JS.as_bytes().to_vec())?;
        if helper_exists {
            spec.replacements
                .insert(PORTAL_MAIN_MODULE_ENTRY.into(), helper_payload);
        } else {
            spec.insertions
                .insert(PORTAL_MAIN_MODULE_ENTRY.into(), helper_payload);
        }
    }

    Ok(AntigravityPortalPatchPlan {
        spec,
        already_up_to_date,
        touched_entries: vec![
            PRELOAD_ENTRY.into(),
            LANGUAGE_SERVER_ENTRY.into(),
            MAIN_ENTRY.into(),
            PORTAL_MAIN_MODULE_ENTRY.into(),
        ],
    })
}

/// Inspect whether an Antigravity `app.asar` currently contains active CCA portal sentinels
/// and/or CCA localization sentinels.
pub fn inspect_antigravity_portal_state(asar_path: &std::path::Path) -> Result<(bool, bool)> {
    let parsed = asar_core::open_header(asar_path)?;
    inspect_antigravity_portal_in_archive(&parsed)
}

pub fn inspect_antigravity_portal_in_archive(
    parsed: &asar_core::ParsedAsar,
) -> Result<(bool, bool)> {
    let preload = read_text_entry(parsed, PRELOAD_ENTRY)?;
    let has_portal = preload.contains(CCA_AG_PORTAL_BEGIN)
        || [LANGUAGE_SERVER_ENTRY, MAIN_ENTRY].iter().any(|entry| {
            read_text_entry(parsed, entry).is_ok_and(|s| s.contains(CCA_AG_PORTAL_BEGIN))
        });
    let has_i18n = preload.contains(crate::CCA_I18N_BEGIN);
    Ok((has_portal, has_i18n))
}

/// Build a strip-only patch plan that removes `CCA_AG_PORTAL` sentinels while keeping any
/// `CCA_I18N` localization block intact.
pub fn plan_antigravity_portal_strip_file(
    asar_path: &std::path::Path,
    sink: &asar_core::ReplacementSink<'_>,
) -> Result<AntigravityPortalPatchPlan> {
    let parsed = asar_core::open_header(asar_path)?;
    let preload_orig = read_text_entry(&parsed, PRELOAD_ENTRY)?;
    let ls_orig = read_text_entry(&parsed, LANGUAGE_SERVER_ENTRY)?;
    let main_orig = read_text_entry(&parsed, MAIN_ENTRY)?;

    let (preload_next, ls_next, main_next) =
        strip_antigravity_portal_from_sources(&preload_orig, &ls_orig, &main_orig)?;

    let stub = b"'use strict';\nmodule.exports = { install() {} };\n";
    let helper_exists = parsed.entry(PORTAL_MAIN_MODULE_ENTRY).is_some();
    let helper_already_stub = helper_exists
        && parsed
            .read_entry_bytes(PORTAL_MAIN_MODULE_ENTRY)
            .ok()
            .as_deref()
            == Some(stub.as_slice());

    let already_up_to_date = preload_next == preload_orig
        && ls_next == ls_orig
        && main_next == main_orig
        && (!helper_exists || helper_already_stub);

    let mut spec = AsarPatchSpec::for_archive(&parsed);
    let mut touched = Vec::new();
    if preload_next != preload_orig {
        spec.replace_output(PRELOAD_ENTRY, preload_next.into_bytes(), sink)?;
        touched.push(PRELOAD_ENTRY.into());
    }
    if ls_next != ls_orig {
        spec.replace_output(LANGUAGE_SERVER_ENTRY, ls_next.into_bytes(), sink)?;
        touched.push(LANGUAGE_SERVER_ENTRY.into());
    }
    if main_next != main_orig {
        spec.replace_output(MAIN_ENTRY, main_next.into_bytes(), sink)?;
        touched.push(MAIN_ENTRY.into());
    }
    if helper_exists && !helper_already_stub {
        spec.replace_output(PORTAL_MAIN_MODULE_ENTRY, stub.to_vec(), sink)?;
        touched.push(PORTAL_MAIN_MODULE_ENTRY.into());
    }

    Ok(AntigravityPortalPatchPlan {
        spec,
        already_up_to_date,
        touched_entries: touched,
    })
}

/// Strip ONLY the `CCA_AG_PORTAL` sentinel blocks while keeping any `CCA_I18N` localization
/// block and original host files intact.
pub fn strip_antigravity_portal_from_sources(
    preload_src: &str,
    ls_src: &str,
    main_src: &str,
) -> Result<(String, String, String)> {
    Ok((
        strip_portal_sentinels(preload_src)?,
        strip_portal_sentinels(ls_src)?,
        strip_portal_sentinels(main_src)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use asar_core::fixture::AsarFixtureBuilder;

    fn sample_config() -> AntigravityPortalConfig {
        AntigravityPortalConfig {
            brand_name: "CCA Portal".into(),
            route_state_path: "C:/Users/test/.cca/ag-route.json".into(),
            balance_endpoint_url: Some("https://api.example.com/v1/usage".into()),
            website_url: Some("https://portal.example.com".into()),
            allow_route_switch: true,
            badge_icon_data_url: None,
            theme_accent: None,
            actions: Vec::new(),
        }
    }

    fn mock_antigravity_238_asar(extra_preload_tail: &str) -> Vec<u8> {
        let preload = format!(
            "const electron_1 = require('electron');\nelectron_1.contextBridge.exposeInMainWorld('electronNative', {{}});{extra_preload_tail}"
        );
        let ls = format!(
            "async function startLanguageServer() {{\n    {LS_ENV_ANCHOR}\n}}\n{LS_START_MONITOR_ANCHOR}\n    return startLanguageServer();\n}}\nasync function killLanguageServer() {{}}"
        );
        let main = format!(
            "const languageServer_1 = require('./languageServer');\n    {MAIN_BOOT_ANCHOR}\n"
        );
        let mut builder = AsarFixtureBuilder::new();
        builder
            .add_text(PRELOAD_ENTRY, &preload)
            .add_text(LANGUAGE_SERVER_ENTRY, &ls)
            .add_text(MAIN_ENTRY, &main);
        builder.build_bytes().unwrap().0
    }

    #[test]
    fn patches_idempotently_and_coexists_with_i18n_sentinel() {
        let i18n_tail = format!(
            "\n{}\nconsole.log('i18n');\n{}",
            crate::CCA_I18N_BEGIN,
            crate::CCA_I18N_END
        );
        let original = mock_antigravity_238_asar(&i18n_tail);
        let cfg = sample_config();

        let plan1 = build_antigravity_portal_patch_plan(&original, &cfg).unwrap();
        assert!(!plan1.already_up_to_date);
        let patched_bytes = asar_core::patch_asar_with_spec(original, &plan1.spec)
            .unwrap()
            .bytes;

        let parsed = asar_core::parse_asar_bytes(patched_bytes.clone()).unwrap();
        let preload_after = parsed.read_entry_utf8(PRELOAD_ENTRY).unwrap();
        assert!(preload_after.contains(crate::CCA_I18N_BEGIN));
        assert!(preload_after.contains(CCA_AG_PORTAL_BEGIN));
        assert!(preload_after.contains("wcv:set-portal-overlay-open"));

        let ls_after = parsed.read_entry_utf8(LANGUAGE_SERVER_ENTRY).unwrap();
        assert!(ls_after.contains("__ccaAgPortalApplyLsEnv"));
        assert!(ls_after.contains("exports.ccaRestartForRoute"));

        let main_after = parsed.read_entry_utf8(MAIN_ENTRY).unwrap();
        assert!(main_after.contains("require('./cca-ag-portal.cjs').install"));
        assert!(parsed.entry(PORTAL_MAIN_MODULE_ENTRY).is_some());

        // Re-applying is idempotent
        let plan2 = build_antigravity_portal_patch_plan(&patched_bytes, &cfg).unwrap();
        assert!(plan2.already_up_to_date);

        // Stripping portal leaves i18n intact
        let (stripped_preload, stripped_ls, stripped_main) =
            strip_antigravity_portal_from_sources(&preload_after, &ls_after, &main_after).unwrap();
        assert!(stripped_preload.contains(crate::CCA_I18N_BEGIN));
        assert!(!stripped_preload.contains(CCA_AG_PORTAL_BEGIN));
        assert!(!stripped_ls.contains(CCA_AG_PORTAL_BEGIN));
        assert!(!stripped_main.contains(CCA_AG_PORTAL_BEGIN));
    }

    #[test]
    fn fails_closed_when_required_anchor_is_missing() {
        let mut builder = AsarFixtureBuilder::new();
        builder
            .add_text(PRELOAD_ENTRY, "console.log(1);")
            .add_text(LANGUAGE_SERVER_ENTRY, "function other() {}")
            .add_text(MAIN_ENTRY, "hasStartedMainApplication = true;");
        let broken = builder.build_bytes().unwrap().0;
        let err = build_antigravity_portal_patch_plan(&broken, &sample_config()).unwrap_err();
        assert!(matches!(err, AntigravityError::PortalAnchorMissing(_)));
    }

    #[test]
    #[ignore = "Reads a real local Antigravity app.asar in memory when CCA_TEST_ANTIGRAVITY_ASAR is set"]
    fn real_stock_antigravity_asar_in_memory_roundtrip() {
        let path = std::env::var("CCA_TEST_ANTIGRAVITY_ASAR")
            .expect("set CCA_TEST_ANTIGRAVITY_ASAR to a local Antigravity app.asar");
        let original = std::fs::read(&path).expect("read stock app.asar");
        let cfg = sample_config();

        let plan1 = build_antigravity_portal_patch_plan(&original, &cfg)
            .expect("stock app.asar must satisfy all portal anchors");
        assert!(!plan1.already_up_to_date);

        let patched = asar_core::patch_asar_with_spec(original.clone(), &plan1.spec)
            .expect("apply portal patch in memory")
            .bytes;

        let plan2 =
            build_antigravity_portal_patch_plan(&patched, &cfg).expect("second pass must succeed");
        assert!(plan2.already_up_to_date);

        let parsed = asar_core::parse_asar_bytes(patched).expect("reparse patched asar");
        let (p, l, m) = strip_antigravity_portal_from_sources(
            &parsed.read_entry_utf8(PRELOAD_ENTRY).unwrap(),
            &parsed.read_entry_utf8(LANGUAGE_SERVER_ENTRY).unwrap(),
            &parsed.read_entry_utf8(MAIN_ENTRY).unwrap(),
        )
        .expect("strip portal sentinels");

        let orig_parsed = asar_core::parse_asar_bytes(original).unwrap();
        assert_eq!(p, orig_parsed.read_entry_utf8(PRELOAD_ENTRY).unwrap());
        assert_eq!(
            l,
            orig_parsed.read_entry_utf8(LANGUAGE_SERVER_ENTRY).unwrap()
        );
        assert_eq!(
            m,
            orig_parsed
                .read_entry_utf8(MAIN_ENTRY)
                .unwrap()
                .replace("\r\n", "\n")
        );
    }
}
