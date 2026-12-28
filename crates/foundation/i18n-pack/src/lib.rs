//! Unified localization pack schema, embedded offline baseline packs,
//! SHA-256 manifest verification for external/hot-update packs, and automated quality linter.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub mod js_module_resolver;
pub mod js_patch;
mod message;
mod regional;
pub use message::{bundled_message_compatible, message_compatible};
pub use regional::hong_kong_text;

/// Structural JS literals that must never be statically replaced in minified bundles
/// (icons, event names, enum tokens). Referenced from `javaht/claude-desktop-zh-cn` (MIT).
pub const PROTECTED_JS_LITERALS: &[&str] = &[
    "Search",
    "Add",
    "Copy",
    "Check",
    "Tasks",
    "Settings",
    "Command",
    "Cancel",
    "Sort",
    "Voice",
    "Default",
    "Arguments",
    "Normal",
    "All",
    "Application",
    "Medium",
    "Motion",
    "Thinking",
    "Verbose",
];

#[derive(Debug, thiserror::Error)]
pub enum PackError {
    #[error("unsupported locale '{locale}' for app '{app}'")]
    UnsupportedPack { app: String, locale: String },
    #[error("SHA-256 mismatch for pack file '{file}': expected {expected}, got {actual}")]
    Sha256Mismatch {
        file: String,
        expected: String,
        actual: String,
    },
    #[error("manifest metadata mismatch for pack '{file}' field '{field}': expected '{expected}', got '{actual}'")]
    ManifestMetadataMismatch {
        file: String,
        field: &'static str,
        expected: String,
        actual: String,
    },
    #[error("pack failed quality lint with {0} error(s): {1}")]
    LintFailed(usize, String),
    #[error("unsafe pack file path in manifest: {0}")]
    UnsafeManifestPath(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T> = std::result::Result<T, PackError>;

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "kebab-case")]
pub enum TargetApp {
    Codex,
    Claude,
    Antigravity,
}

impl TargetApp {
    pub fn as_str(&self) -> &'static str {
        match self {
            TargetApp::Codex => "codex",
            TargetApp::Claude => "claude",
            TargetApp::Antigravity => "antigravity",
        }
    }
}

#[derive(ts_rs::TS, Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum PackLocale {
    #[serde(rename = "zh-CN")]
    ZhCn,
    #[serde(rename = "zh-TW")]
    ZhTw,
    #[serde(rename = "zh-HK")]
    ZhHk,
}

impl PackLocale {
    /// Each supported locale has its own compiled dictionary.
    pub const fn bundled() -> &'static [Self] {
        &[
            Self::ZhCn,
            #[cfg(any(debug_assertions, feature = "traditional"))]
            Self::ZhTw,
            #[cfg(any(debug_assertions, feature = "traditional"))]
            Self::ZhHk,
        ]
    }

    pub fn is_bundled(self) -> bool {
        Self::bundled().contains(&self)
    }

    pub const fn is_traditional(self) -> bool {
        matches!(self, Self::ZhTw | Self::ZhHk)
    }

    /// Legacy override manifests may omit Hong Kong. Never mask failed
    /// validation of an existing dictionary with a fallback.
    pub const fn fallback(self) -> Option<Self> {
        match self {
            Self::ZhHk => Some(Self::ZhTw),
            Self::ZhCn | Self::ZhTw => None,
        }
    }

    fn unsupported(self, app: TargetApp) -> PackError {
        PackError::UnsupportedPack {
            app: app.as_str().into(),
            locale: self.as_str().into(),
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            PackLocale::ZhCn => "zh-CN",
            PackLocale::ZhTw => "zh-TW",
            PackLocale::ZhHk => "zh-HK",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PackEntry {
    pub key: String,
    pub source: String,
    pub target: String,
    pub scope: String,
    #[serde(default)]
    pub static_js: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct DynamicPatternRule {
    pub key: String,
    pub pattern: String,
    pub replacement: String,
    pub scope: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PluginMetadataEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long_description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default_prompt: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LocalizationPack {
    pub schema_version: u32,
    pub app: TargetApp,
    pub locale: PackLocale,
    pub pack_version: String,
    pub description: String,
    #[serde(default)]
    pub content_skip_selectors: Vec<String>,
    /// A reviewed preload location for one exact upstream Antigravity archive.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preload_anchors: Vec<PreloadAnchor>,
    /// Optional key-based JSON i18n catalog (`message_id -> translation`) for bulk remote or
    /// bundled catalogs such as Claude Desktop's `i18n/en-US.json`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub json_catalog: BTreeMap<String, String>,
    /// Optional anchored regex template rules (`^...$`) for runtime DOM translation (Antigravity).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dynamic_patterns: Vec<DynamicPatternRule>,
    /// Optional bundled plugin UI metadata translations keyed by plugin identifier (e.g. Codex).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_metadata: BTreeMap<String, PluginMetadataEntry>,
    pub entries: Vec<PackEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PreloadAnchor {
    pub client_version: String,
    pub asar_sha256: String,
    pub preload_entry_path: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PackManifestFile {
    pub app: TargetApp,
    pub locale: PackLocale,
    pub filename: String,
    pub pack_version: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PackManifest {
    pub schema_version: u32,
    pub published_at: String,
    pub files: Vec<PackManifestFile>,
}

#[derive(ts_rs::TS, Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PackSummary {
    pub app: TargetApp,
    pub locale: PackLocale,
    pub pack_version: String,
    pub source_kind: String, // "builtin" | "verified-override"
    pub entry_count: usize,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LintIssue {
    pub severity: String, // "error" | "warning"
    pub entry_key: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LintReport {
    pub ok: bool,
    pub error_count: usize,
    pub warning_count: usize,
    pub issues: Vec<LintIssue>,
}

impl LocalizationPack {
    pub fn dictionary_for_scopes(&self, scopes: &[&str]) -> BTreeMap<String, String> {
        let mut map = BTreeMap::new();
        for e in &self.entries {
            if scopes.is_empty() || scopes.contains(&e.scope.as_str()) {
                map.insert(e.source.clone(), e.target.clone());
            }
        }
        map
    }

    pub fn fingerprint_sha256(&self) -> Result<String> {
        let bytes = serde_json::to_vec(self)?;
        Ok(format!("{:x}", Sha256::digest(&bytes)))
    }

    pub fn summarize(&self, source_kind: &str) -> Result<PackSummary> {
        Ok(PackSummary {
            app: self.app,
            locale: self.locale,
            pack_version: self.pack_version.clone(),
            source_kind: source_kind.to_string(),
            entry_count: self.entries.len()
                + self.json_catalog.len()
                + self.dynamic_patterns.len()
                + self.plugin_metadata.len(),
            sha256: self.fingerprint_sha256()?,
        })
    }
}

fn extract_placeholders(text: &str) -> BTreeMap<String, usize> {
    static PLACEHOLDER_RE: OnceLock<Regex> = OnceLock::new();
    let re = PLACEHOLDER_RE.get_or_init(|| {
        Regex::new(r"(?:\$\{[^}]+\}|\{\{[^}]+\}\}|\{[A-Za-z0-9_]+\}|%(?:\d+\$)?[sdifuxXo])")
            .expect("valid placeholder regex")
    });
    let mut counts = BTreeMap::new();
    for m in re.find_iter(text) {
        *counts.entry(m.as_str().to_string()).or_insert(0) += 1;
    }
    counts
}

fn is_pure_lowercase_identifier(s: &str) -> bool {
    let trimmed = s.trim();
    trimmed
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase())
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_valid_attr_selector_inner(inner: &str) -> bool {
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return false;
    }
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    if !(bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' || bytes[i] == b'-') {
        return false;
    }
    while i < bytes.len()
        && (bytes[i].is_ascii_alphanumeric() || matches!(bytes[i], b'_' | b'-' | b':'))
    {
        i += 1;
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i == bytes.len() {
        return true;
    }
    // Expect operator: `=`, `~=`, `|=`, `^=`, `$=`, `*=`
    if matches!(bytes[i], b'~' | b'|' | b'^' | b'$' | b'*') {
        i += 1;
    }
    if i >= bytes.len() || bytes[i] != b'=' {
        return false;
    }
    i += 1;
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i >= bytes.len() {
        return false;
    }
    if bytes[i] == b'\'' || bytes[i] == b'"' {
        let quote = bytes[i];
        i += 1;
        let mut closed = false;
        while i < bytes.len() {
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if bytes[i] == quote {
                i += 1;
                closed = true;
                break;
            }
            i += 1;
        }
        if !closed {
            return false;
        }
    } else {
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            if matches!(
                bytes[i],
                b'[' | b']' | b'(' | b')' | b'{' | b'}' | b'\'' | b'"'
            ) {
                return false;
            }
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    if i == bytes.len() {
        return true;
    }
    // Optional CSS case-sensitivity flag (`i` or `s`)
    i + 1 == bytes.len() && matches!(bytes[i], b'i' | b'I' | b's' | b'S')
}

/// Conservative CSS selector syntax validator used by `lint_pack` and Antigravity's runtime
/// renderer so malformed external `contentSkipSelectors` are rejected early before reaching
/// browser DOM `Element.closest(...)`.
///
/// Properly distinguishes characters inside quoted attribute values (e.g.
/// `[data-description="Notes; Draft"]`, `[data-list="a, b; c"]`) from outer CSS syntax!
pub fn is_valid_css_selector(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() || s.len() > 256 {
        return false;
    }
    if s.chars().any(char::is_control) {
        return false;
    }

    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut paren_depth = 0usize;
    let mut unquoted = String::with_capacity(s.len());

    while i < bytes.len() {
        let b = bytes[i];
        match b {
            b'\'' | b'"' => {
                // Quotes are only legal inside attribute selectors `[...]`
                return false;
            }
            b'{' | b'}' | b';' | b'@' | b'\\' => {
                // Disallowed outside quoted attribute values
                return false;
            }
            b'.' | b'#' => {
                let Some(&next) = bytes.get(i + 1) else {
                    return false;
                };
                if !(next.is_ascii_alphabetic() || next == b'_' || next == b'-' || !next.is_ascii())
                {
                    return false;
                }
                unquoted.push(b as char);
                i += 1;
            }
            b'(' => {
                paren_depth += 1;
                unquoted.push('(');
                i += 1;
            }
            b')' => {
                if paren_depth == 0 {
                    return false;
                }
                paren_depth -= 1;
                unquoted.push(')');
                i += 1;
            }
            b'[' => {
                let start = i + 1;
                i += 1;
                let mut inner_quote: Option<u8> = None;
                let mut found_end = None;
                while i < bytes.len() {
                    let c = bytes[i];
                    if let Some(q) = inner_quote {
                        if c == b'\\' && i + 1 < bytes.len() {
                            i += 2;
                            continue;
                        }
                        if c == q {
                            inner_quote = None;
                        }
                        i += 1;
                        continue;
                    }
                    if c == b'\'' || c == b'"' {
                        inner_quote = Some(c);
                    } else if c == b'[' {
                        return false;
                    } else if c == b']' {
                        found_end = Some(i);
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                let Some(end) = found_end else {
                    return false;
                };
                if inner_quote.is_some() || !is_valid_attr_selector_inner(&s[start..end]) {
                    return false;
                }
                // Replace validated `[...]` with a benign placeholder so punctuation inside
                // quoted attribute values (`;`, `,`, `::`, `()`, etc.) never triggers outer syntax checks.
                unquoted.push_str("[a]");
            }
            b']' => return false,
            _ => {
                let ch = s[i..].chars().next().unwrap();
                unquoted.push(ch);
                i += ch.len_utf8();
            }
        }
    }

    if paren_depth != 0 {
        return false;
    }

    let u = unquoted.trim();
    if u.is_empty()
        || u.starts_with(',')
        || u.ends_with(',')
        || u.starts_with('>')
        || u.ends_with('>')
        || u.starts_with('+')
        || u.ends_with('+')
        || u.starts_with('~')
        || u.ends_with('~')
        || u.ends_with('.')
        || u.ends_with('#')
        || u.ends_with(':')
        || u.contains(":::")
        || u.contains(",,")
        || u.contains(">>")
        || u.contains("++")
        || u.contains("~~")
        || u.contains("()")
    {
        return false;
    }
    // Reject empty selector segments separated by top-level commas, e.g. `div, , span`
    u.split(',').all(|part| !part.trim().is_empty())
}

/// Automated quality gate for localization packs:
/// - Duplicate keys / conflicting translations within the same scope
/// - Empty source or target strings
/// - Placeholder conservation (`%s`, `{0}`, `{{var}}`, `${expr}`)
/// - Protected structural JS literal guard for `static_js: true` entries
/// - Valid CSS selector syntax for `contentSkipSelectors`
pub fn lint_pack(pack: &LocalizationPack) -> LintReport {
    let mut issues = Vec::new();
    let mut seen_keys = HashSet::new();
    let mut scope_source_map: HashMap<(String, String), String> = HashMap::new();

    if pack.schema_version != 1 {
        issues.push(LintIssue {
            severity: "error".into(),
            entry_key: "<manifest>".into(),
            message: format!("unsupported schemaVersion {}", pack.schema_version),
        });
    }

    let mut builds = HashSet::new();
    for (idx, anchor) in pack.preload_anchors.iter().enumerate() {
        let path = &anchor.preload_entry_path;
        let is_script = path.rsplit_once('.').is_some_and(|(_, extension)| {
            matches!(
                extension.to_ascii_lowercase().as_str(),
                "js" | "cjs" | "mjs"
            )
        });
        let safe_path = is_script
            && !path.contains(['\\', ':'])
            && !path.chars().any(char::is_control)
            && path.split('/').all(|part| {
                !matches!(part, "" | "." | "..") && !part.eq_ignore_ascii_case("node_modules")
            });
        let reason = if pack.app != TargetApp::Antigravity {
            Some("preload anchors apply only to Antigravity")
        } else if anchor.client_version.is_empty()
            || anchor.client_version.trim() != anchor.client_version
        {
            Some("expected an exact client version")
        } else if anchor.asar_sha256.len() != 64
            || !anchor.asar_sha256.bytes().all(|b| b.is_ascii_hexdigit())
        {
            Some("expected the full ASAR SHA-256 as 64 hexadecimal digits")
        } else if !safe_path {
            Some("expected a canonical archive-relative JavaScript preload path")
        } else if !builds.insert((
            &anchor.client_version,
            anchor.asar_sha256.to_ascii_lowercase(),
        )) {
            Some("duplicate version and ASAR SHA-256")
        } else {
            None
        };
        if let Some(reason) = reason {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: format!("<preloadAnchors[{idx}]>"),
                message: reason.into(),
            });
        }
    }

    let contains_reserved_sentinel = |s: &str| {
        [
            "CCA_I18N_BEGIN",
            "CCA_I18N_END",
            "CCA_AG_PORTAL_BEGIN",
            "CCA_AG_PORTAL_END",
            "CCA_CLAUDE_PORTAL_BEGIN",
            "CCA_CLAUDE_PORTAL_END",
            "CCA_CODEX_PORTAL_BEGIN",
            "CCA_CODEX_PORTAL_END",
        ]
        .iter()
        .any(|m| s.contains(m))
    };

    if contains_reserved_sentinel(&pack.pack_version)
        || contains_reserved_sentinel(&pack.description)
    {
        issues.push(LintIssue {
            severity: "error".into(),
            entry_key: "<metadata>".into(),
            message: "pack metadata cannot contain reserved CCA sentinel markers".into(),
        });
    }

    for (idx, selector) in pack.content_skip_selectors.iter().enumerate() {
        if !is_valid_css_selector(selector) || contains_reserved_sentinel(selector) {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: format!("<contentSkipSelectors[{idx}]>"),
                message: format!("invalid CSS selector in contentSkipSelectors: '{selector}'"),
            });
        }
    }

    for (msg_id, target) in &pack.json_catalog {
        if msg_id.trim().is_empty() || target.trim().is_empty() {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: format!("<jsonCatalog[{msg_id}]>"),
                message: "jsonCatalog keys and values must both be non-empty".into(),
            });
            continue;
        }
        if contains_reserved_sentinel(msg_id) || contains_reserved_sentinel(target) {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: format!("<jsonCatalog[{msg_id}]>"),
                message: "jsonCatalog entries cannot contain reserved CCA sentinel markers".into(),
            });
        }
        if pack.app == TargetApp::Codex && !message::valid_catalog_message(target) {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: format!("<jsonCatalog[{msg_id}]>"),
                message: "invalid ICU arguments, choices or rich-text tags".into(),
            });
        }
    }

    let mut seen_pattern_keys = HashSet::new();
    for (idx, rule) in pack.dynamic_patterns.iter().enumerate() {
        let label = if rule.key.trim().is_empty() {
            format!("<dynamicPatterns[{idx}]>")
        } else {
            rule.key.clone()
        };
        if pack.app != TargetApp::Antigravity {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: label,
                message: "dynamicPatterns apply only to Antigravity".into(),
            });
            continue;
        }
        if rule.key.trim().is_empty() {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: label,
                message: "dynamicPattern key cannot be empty".into(),
            });
            continue;
        }
        if !seen_pattern_keys.insert(rule.key.clone()) {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: label.clone(),
                message: format!("duplicate dynamicPattern key '{}'", rule.key),
            });
        }
        if rule.pattern.trim().is_empty()
            || rule.replacement.trim().is_empty()
            || rule.scope.trim().is_empty()
        {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: label,
                message: "dynamicPattern pattern, replacement, and scope must be non-empty".into(),
            });
            continue;
        }
        if contains_reserved_sentinel(&rule.pattern)
            || contains_reserved_sentinel(&rule.replacement)
        {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: label,
                message: "dynamicPattern cannot contain reserved CCA sentinel markers".into(),
            });
            continue;
        }
        if rule.pattern.len() > 256
            || !rule.pattern.starts_with('^')
            || !rule.pattern.ends_with('$')
        {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: label,
                message: "dynamicPattern must be anchored with ^...$ and at most 256 bytes".into(),
            });
            continue;
        }
        if rule.pattern.contains("(?=")
            || rule.pattern.contains("(?!")
            || rule.pattern.contains("(?<=")
            || rule.pattern.contains("(?<!")
        {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: label,
                message: "dynamicPattern forbids lookaround assertions".into(),
            });
            continue;
        }
        if let Err(err) = Regex::new(&rule.pattern) {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: label,
                message: format!("invalid regex in dynamicPattern: {err}"),
            });
        }
    }

    for (plugin_id, meta) in &pack.plugin_metadata {
        let label = format!("<pluginMetadata[{plugin_id}]>");
        if plugin_id.trim().is_empty() {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: label,
                message: "pluginMetadata key cannot be empty".into(),
            });
            continue;
        }
        let has_any = meta
            .display_name
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || meta
                .short_description
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || meta
                .long_description
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || meta
                .category
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
            || !meta.default_prompt.is_empty();
        if !has_any {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: label.clone(),
                message: "pluginMetadata entry must define at least one translated field".into(),
            });
        }
        let fields = [
            meta.display_name.as_deref(),
            meta.short_description.as_deref(),
            meta.long_description.as_deref(),
            meta.category.as_deref(),
        ];
        if fields
            .into_iter()
            .flatten()
            .chain(meta.default_prompt.iter().map(String::as_str))
            .any(contains_reserved_sentinel)
            || meta.default_prompt.iter().any(|p| p.trim().is_empty())
        {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: label,
                message: "pluginMetadata fields must be non-empty and cannot contain reserved CCA sentinel markers".into(),
            });
        }
    }

    let mut trimmed_source_map: HashMap<String, String> = HashMap::new();

    for entry in &pack.entries {
        if entry.key.trim().is_empty() {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: "<empty>".into(),
                message: "entry key cannot be empty".into(),
            });
        } else if !seen_keys.insert(entry.key.clone()) {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: entry.key.clone(),
                message: format!("duplicate entry key '{}'", entry.key),
            });
        }

        if entry.source.trim().is_empty() || entry.target.trim().is_empty() {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: entry.key.clone(),
                message: "source and target text must both be non-empty".into(),
            });
            continue;
        }

        if contains_reserved_sentinel(&entry.source) || contains_reserved_sentinel(&entry.target) {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: entry.key.clone(),
                message: "entry source/target cannot contain reserved CCA sentinel markers".into(),
            });
        }

        if pack.app == TargetApp::Antigravity {
            let trimmed_src = entry.source.trim().to_string();
            if let Some(prev_target) = trimmed_source_map.get(&trimmed_src) {
                if prev_target != &entry.target {
                    issues.push(LintIssue {
                        severity: "error".into(),
                        entry_key: entry.key.clone(),
                        message: format!(
                            "conflicting cross-scope Antigravity translation for '{}': '{}' vs '{}'",
                            trimmed_src, prev_target, entry.target
                        ),
                    });
                }
            } else {
                trimmed_source_map.insert(trimmed_src, entry.target.clone());
            }
        }

        let scope_key = (entry.scope.clone(), entry.source.clone());
        if let Some(prev_target) = scope_source_map.get(&scope_key) {
            if prev_target != &entry.target {
                issues.push(LintIssue {
                    severity: "error".into(),
                    entry_key: entry.key.clone(),
                    message: format!(
                        "conflicting translation for '{}' in scope '{}': '{}' vs '{}'",
                        entry.source, entry.scope, prev_target, entry.target
                    ),
                });
            }
        } else {
            scope_source_map.insert(scope_key, entry.target.clone());
        }

        // A select arm like low {Light} contains a translatable word. The
        // simple placeholder regex treats it as an argument named Light.
        let icu = [", select,", ", plural,", ", selectordinal,"]
            .iter()
            .any(|kind| entry.source.contains(kind));
        let mismatch = if icu {
            !message_compatible(&entry.source, &entry.target)
        } else {
            extract_placeholders(&entry.source) != extract_placeholders(&entry.target)
        };
        if mismatch {
            issues.push(LintIssue {
                severity: "error".into(),
                entry_key: entry.key.clone(),
                message: if icu {
                    "placeholder mismatch in ICU arguments or branches".into()
                } else {
                    format!(
                        "placeholder mismatch: source has {:?} but target has {:?}",
                        extract_placeholders(&entry.source),
                        extract_placeholders(&entry.target)
                    )
                },
            });
        }

        if entry.static_js {
            let trimmed = entry.source.trim();
            if is_pure_lowercase_identifier(trimmed) {
                issues.push(LintIssue {
                    severity: "error".into(),
                    entry_key: entry.key.clone(),
                    message: format!(
                        "static_js rule refuses pure lowercase identifier '{}'",
                        trimmed
                    ),
                });
            }
            if PROTECTED_JS_LITERALS.contains(&trimmed) {
                issues.push(LintIssue {
                    severity: "error".into(),
                    entry_key: entry.key.clone(),
                    message: format!(
                        "static_js rule refuses protected structural JS literal '{}'",
                        trimmed
                    ),
                });
            }
            if entry.target.contains('\n')
                || entry.target.contains('\r')
                || entry.target.contains('\0')
            {
                issues.push(LintIssue {
                    severity: "error".into(),
                    entry_key: entry.key.clone(),
                    message: "static_js target cannot contain raw newlines or NUL bytes".into(),
                });
            }
        }
    }

    let error_count = issues.iter().filter(|i| i.severity == "error").count();
    let warning_count = issues.iter().filter(|i| i.severity == "warning").count();
    LintReport {
        ok: error_count == 0,
        error_count,
        warning_count,
        issues,
    }
}

const BUILTIN_CODEX_ZH_CN: &str = include_str!("../packs/codex.zh-CN.json");

pub fn builtin_pack(app: TargetApp, locale: PackLocale) -> Result<LocalizationPack> {
    let raw = match locale {
        PackLocale::ZhCn => match app {
            TargetApp::Codex => BUILTIN_CODEX_ZH_CN,
            TargetApp::Claude => include_str!("../packs/claude.zh-CN.json"),
            TargetApp::Antigravity => include_str!("../packs/antigravity.zh-CN.json"),
        },
        #[cfg(any(debug_assertions, feature = "traditional"))]
        PackLocale::ZhTw => match app {
            TargetApp::Codex => include_str!("../packs/codex.zh-TW.json"),
            TargetApp::Claude => include_str!("../packs/claude.zh-TW.json"),
            TargetApp::Antigravity => include_str!("../packs/antigravity.zh-TW.json"),
        },
        #[cfg(any(debug_assertions, feature = "traditional"))]
        PackLocale::ZhHk => match app {
            TargetApp::Codex => include_str!("../packs/codex.zh-HK.json"),
            TargetApp::Claude => include_str!("../packs/claude.zh-HK.json"),
            TargetApp::Antigravity => include_str!("../packs/antigravity.zh-HK.json"),
        },
        #[cfg(not(any(debug_assertions, feature = "traditional")))]
        PackLocale::ZhTw | PackLocale::ZhHk => return Err(locale.unsupported(app)),
    };
    Ok(serde_json::from_str(raw)?)
}

pub fn verify_pack_file_sha256(
    file_label: &str,
    bytes: &[u8],
    expected_sha256: &str,
) -> Result<()> {
    let actual = format!("{:x}", Sha256::digest(bytes));
    if !actual.eq_ignore_ascii_case(expected_sha256.trim()) {
        return Err(PackError::Sha256Mismatch {
            file: file_label.to_string(),
            expected: expected_sha256.trim().to_ascii_lowercase(),
            actual,
        });
    }
    Ok(())
}

fn is_link_or_reparse(path: &Path) -> bool {
    let Ok(md) = fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        md.file_type().is_symlink() || (md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        md.file_type().is_symlink()
    }
}

fn read_bounded_regular_file(path: &Path, max_bytes: u64, label: &str) -> Result<Vec<u8>> {
    if is_link_or_reparse(path) {
        return Err(PackError::UnsafeManifestPath(label.to_string()));
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() > max_bytes {
        return Err(PackError::UnsafeManifestPath(format!(
            "{label} exceeds size limit or is not a regular file"
        )));
    }
    Ok(fs::read(path)?)
}

pub fn load_verified_pack_from_dir(
    pack_dir: &Path,
    app: TargetApp,
    locale: PackLocale,
) -> Result<Option<LocalizationPack>> {
    if is_link_or_reparse(pack_dir) {
        return Err(PackError::UnsafeManifestPath(
            pack_dir.display().to_string(),
        ));
    }
    let manifest_path = pack_dir.join("manifest.json");
    if is_link_or_reparse(&manifest_path) {
        return Err(PackError::UnsafeManifestPath("manifest.json".into()));
    }
    if !manifest_path.is_file() {
        return Ok(None);
    }
    let manifest_bytes = read_bounded_regular_file(&manifest_path, 256 * 1024, "manifest.json")?;
    let manifest: PackManifest = serde_json::from_slice(&manifest_bytes)?;
    if manifest.schema_version != 1 {
        return Err(PackError::LintFailed(
            1,
            format!(
                "unsupported manifest schemaVersion {}",
                manifest.schema_version
            ),
        ));
    }
    let mut matching = manifest
        .files
        .iter()
        .filter(|f| f.app == app && f.locale == locale);
    let Some(entry) = matching.next() else {
        return Ok(None);
    };
    if matching.next().is_some() {
        return Err(PackError::LintFailed(
            1,
            format!("duplicate manifest slot for {:?}/{:?}", app, locale),
        ));
    }

    if entry.filename.is_empty()
        || entry.filename.eq_ignore_ascii_case("manifest.json")
        || !entry.filename.to_ascii_lowercase().ends_with(".json")
        || entry.filename.chars().any(char::is_control)
        || entry.filename.contains('/')
        || entry.filename.contains('\\')
        || entry.filename.contains("..")
        || entry.filename.contains(':')
    {
        return Err(PackError::UnsafeManifestPath(entry.filename.clone()));
    }

    let file_path = pack_dir.join(&entry.filename);
    if is_link_or_reparse(&file_path) {
        return Err(PackError::UnsafeManifestPath(entry.filename.clone()));
    }
    if !fs::canonicalize(&file_path)?.starts_with(fs::canonicalize(pack_dir)?) {
        return Err(PackError::UnsafeManifestPath(entry.filename.clone()));
    }
    let bytes = read_bounded_regular_file(&file_path, 8 * 1024 * 1024, &entry.filename)?;
    verify_pack_file_sha256(&entry.filename, &bytes, &entry.sha256)?;

    let pack: LocalizationPack = serde_json::from_slice(&bytes)?;
    if pack.app != entry.app {
        return Err(PackError::ManifestMetadataMismatch {
            file: entry.filename.clone(),
            field: "app",
            expected: entry.app.as_str().to_string(),
            actual: pack.app.as_str().to_string(),
        });
    }
    if pack.locale != entry.locale {
        return Err(PackError::ManifestMetadataMismatch {
            file: entry.filename.clone(),
            field: "locale",
            expected: entry.locale.as_str().to_string(),
            actual: pack.locale.as_str().to_string(),
        });
    }
    if pack.pack_version != entry.pack_version {
        return Err(PackError::ManifestMetadataMismatch {
            file: entry.filename.clone(),
            field: "packVersion",
            expected: entry.pack_version.clone(),
            actual: pack.pack_version.clone(),
        });
    }
    let report = lint_pack(&pack);
    if !report.ok {
        let first_msg = report
            .issues
            .first()
            .map(|i| i.message.clone())
            .unwrap_or_default();
        return Err(PackError::LintFailed(report.error_count, first_msg));
    }
    Ok(Some(pack))
}

pub fn resolve_pack(
    override_dir: Option<&Path>,
    app: TargetApp,
    locale: PackLocale,
) -> Result<(LocalizationPack, String)> {
    if !locale.is_bundled() {
        return Err(locale.unsupported(app));
    }
    if let Some(dir) = override_dir {
        for candidate in std::iter::once(locale).chain(locale.fallback()) {
            if let Some(mut pack) = load_verified_pack_from_dir(dir, app, candidate)? {
                if candidate != locale {
                    regional::convert_legacy_taiwan_pack(&mut pack);
                }
                return Ok((pack, "verified-override".into()));
            }
        }
    }
    Ok((builtin_pack(app, locale)?, "builtin".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regional_locale_is_preserved_and_only_missing_packs_fall_back() {
        use PackLocale::{ZhCn, ZhHk, ZhTw};
        assert_eq!(serde_json::to_string(&ZhHk).unwrap(), r#""zh-HK""#);
        assert_eq!(ZhHk.is_bundled(), ZhTw.is_bundled());
        let app = TargetApp::Codex;
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("packs");
        if !ZhHk.is_bundled() {
            assert_eq!(PackLocale::bundled(), &[ZhCn]);
            for locale in [ZhTw, ZhHk] {
                assert!(matches!(
                    resolve_pack(Some(&source), app, locale),
                    Err(PackError::UnsupportedPack { .. })
                ));
            }
            return;
        }

        for app in [app, TargetApp::Claude, TargetApp::Antigravity] {
            let tw = builtin_pack(app, ZhTw).unwrap();
            let hk = builtin_pack(app, ZhHk).unwrap();
            assert_eq!(hk.locale, ZhHk);
            assert_ne!(hk.entries, tw.entries);
            assert_eq!(hk.content_skip_selectors, tw.content_skip_selectors);
            assert_eq!(hk.preload_anchors, tw.preload_anchors);
            assert_eq!(hk.entries.len(), tw.entries.len());
            assert_eq!(hk.dynamic_patterns.len(), tw.dynamic_patterns.len());
            assert!(hk.json_catalog.keys().eq(tw.json_catalog.keys()));
            assert!(hk.plugin_metadata.keys().eq(tw.plugin_metadata.keys()));
            assert!(lint_pack(&hk).ok);
            for (a, b) in tw.entries.iter().zip(&hk.entries) {
                assert_eq!(
                    (&a.key, &a.source, &a.scope, a.static_js),
                    (&b.key, &b.source, &b.scope, b.static_js)
                );
            }
            let (published, kind) = resolve_pack(Some(&source), app, ZhHk).unwrap();
            assert_eq!(kind, "verified-override");
            assert_eq!(published, hk);
        }
        let (mut pack, kind) = resolve_pack(Some(&source), app, ZhHk).unwrap();
        assert_eq!(kind, "verified-override");
        assert_eq!(pack.locale, ZhHk);

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let mut manifest = PackManifest {
            schema_version: 1,
            published_at: String::new(),
            files: vec![],
        };
        for locale in [ZhTw, ZhHk] {
            pack.locale = locale;
            // A phrase in the legacy glossary must remain untouched in an
            // independent HK payload, even when it matches a Taiwan term.
            pack.description = format!("{} 網際網路", locale.as_str());
            let bytes = serde_json::to_vec(&pack).unwrap();
            let filename = format!("{}.json", locale.as_str());
            fs::write(dir.join(&filename), &bytes).unwrap();
            manifest.files.push(PackManifestFile {
                app,
                locale,
                filename,
                pack_version: pack.pack_version.clone(),
                sha256: format!("{:x}", Sha256::digest(&bytes)),
            });
            fs::write(
                dir.join("manifest.json"),
                serde_json::to_vec(&manifest).unwrap(),
            )
            .unwrap();
            let (resolved, _) = resolve_pack(Some(dir), app, ZhHk).unwrap();
            assert_eq!(resolved.locale, ZhHk);
            match locale {
                ZhTw => assert_eq!(resolved.description, "zh-TW 互聯網"),
                ZhHk => assert_eq!(resolved.description, "zh-HK 網際網路"),
                ZhCn => unreachable!(),
            }
        }
        fs::write(dir.join("zh-HK.json"), b"bad").unwrap();
        assert!(matches!(
            resolve_pack(Some(dir), app, ZhHk),
            Err(PackError::Sha256Mismatch { .. })
        ));
        assert_eq!(resolve_pack(Some(dir), app, ZhTw).unwrap().0.locale, ZhTw);
    }

    #[test]
    fn reasoning_choices_preserve_their_keys_and_nested_arguments() {
        let mut pack = builtin_pack(TargetApp::Codex, PackLocale::ZhCn).unwrap();
        let key = "ui.renderer.localConversation.subagentsPanel.modelAndReasoningEffort";
        let entry = pack.entries.iter_mut().find(|e| e.key == key).unwrap();
        assert!(entry.target.contains("low {低}"));
        entry.target = entry.target.replace("xhigh {超高}", "extreme {超高}");
        assert!(lint_pack(&pack).issues.iter().any(|e| e.entry_key == key));
    }

    #[test]
    fn all_builtin_packs_pass_quality_linter() {
        for app in [TargetApp::Codex, TargetApp::Claude, TargetApp::Antigravity] {
            let mut by_locale = Vec::new();
            for locale in [PackLocale::ZhCn, PackLocale::ZhTw, PackLocale::ZhHk] {
                let pack = if locale.is_bundled() {
                    builtin_pack(app, locale).expect("load builtin pack")
                } else {
                    assert!(matches!(
                        builtin_pack(app, locale),
                        Err(PackError::UnsupportedPack { .. })
                    ));
                    // Keep validating the source files even in a slim release build.
                    load_verified_pack_from_dir(
                        &Path::new(env!("CARGO_MANIFEST_DIR")).join("packs"),
                        app,
                        locale,
                    )
                    .unwrap()
                    .unwrap()
                };
                assert_eq!(pack.app, app);
                assert_eq!(pack.locale, locale);
                let report = lint_pack(&pack);
                assert!(
                    report.ok,
                    "builtin pack for {:?}/{:?} failed lint: {:?}",
                    app, locale, report.issues
                );
                assert!(!pack.entries.is_empty());
                for entry in &pack.entries {
                    let prefix = entry.key.split('.').next().unwrap_or("");
                    assert_eq!(
                        prefix, entry.scope,
                        "key prefix must align with scope for {:?}/{:?} entry '{}'",
                        app, locale, entry.key
                    );
                }
                by_locale.push(pack);
            }
            let cn_keys: Vec<(&str, &str, &str, bool)> = by_locale[0]
                .entries
                .iter()
                .map(|e| {
                    (
                        e.key.as_str(),
                        e.source.as_str(),
                        e.scope.as_str(),
                        e.static_js,
                    )
                })
                .collect();
            let tw_keys: Vec<(&str, &str, &str, bool)> = by_locale[1]
                .entries
                .iter()
                .map(|e| {
                    (
                        e.key.as_str(),
                        e.source.as_str(),
                        e.scope.as_str(),
                        e.static_js,
                    )
                })
                .collect();
            assert_eq!(
                cn_keys, tw_keys,
                "zh-CN and zh-TW builtin packs for {:?} must cover identical keys/sources/scopes",
                app
            );
            if app == TargetApp::Antigravity {
                for pack in &by_locale {
                    let versions: Vec<&str> = pack
                        .preload_anchors
                        .iter()
                        .map(|a| a.client_version.as_str())
                        .collect();
                    assert!(versions.contains(&"2.37.0"));
                    assert!(versions.contains(&"2.38.0"));
                    assert!(versions.contains(&"2.39.0"));
                    assert!(versions.contains(&"2.40.0"));
                    assert!(!pack.dynamic_patterns.is_empty());
                }
                let cn_patterns: Vec<(&str, &str, &str)> = by_locale[0]
                    .dynamic_patterns
                    .iter()
                    .map(|p| (p.key.as_str(), p.pattern.as_str(), p.scope.as_str()))
                    .collect();
                let tw_patterns: Vec<(&str, &str, &str)> = by_locale[1]
                    .dynamic_patterns
                    .iter()
                    .map(|p| (p.key.as_str(), p.pattern.as_str(), p.scope.as_str()))
                    .collect();
                assert_eq!(cn_patterns, tw_patterns);
            }
            if app == TargetApp::Claude {
                assert!(by_locale[0]
                    .json_catalog
                    .keys()
                    .eq(by_locale[1].json_catalog.keys()));
                for pack in &by_locale {
                    assert!(pack.json_catalog.len() >= 52_000);
                    assert!(pack.json_catalog.contains_key("+9uYwvHcT/"));
                }
            }
            if app == TargetApp::Codex {
                let cn_plugins: Vec<&String> = by_locale[0].plugin_metadata.keys().collect();
                let tw_plugins: Vec<&String> = by_locale[1].plugin_metadata.keys().collect();
                assert!(!cn_plugins.is_empty());
                assert_eq!(cn_plugins, tw_plugins);
            }
        }
    }

    #[test]
    fn linter_catches_placeholder_mismatch_and_protected_js_literals() {
        let bad = LocalizationPack {
            schema_version: 1,
            app: TargetApp::Claude,
            locale: PackLocale::ZhCn,
            pack_version: "test".into(),
            description: "bad".into(),
            content_skip_selectors: vec![],
            preload_anchors: vec![],
            json_catalog: BTreeMap::new(),
            dynamic_patterns: vec![],
            plugin_metadata: BTreeMap::new(),
            entries: vec![
                PackEntry {
                    key: "bad.ph".into(),
                    source: "Found {count} items in %s".into(),
                    target: "找到 {count} 个项目".into(),
                    scope: "ui".into(),
                    static_js: false,
                },
                PackEntry {
                    key: "bad.struct".into(),
                    source: "Settings".into(),
                    target: "设置".into(),
                    scope: "ui".into(),
                    static_js: true,
                },
                PackEntry {
                    key: "bad.ident".into(),
                    source: "tokens".into(),
                    target: "令牌".into(),
                    scope: "ui".into(),
                    static_js: true,
                },
            ],
        };
        let report = lint_pack(&bad);
        assert!(!report.ok);
        assert_eq!(report.error_count, 3);
    }

    #[test]
    fn verified_override_pack_checks_sha256_metadata_and_rejects_tampering() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().to_path_buf();

        let builtin = builtin_pack(TargetApp::Codex, PackLocale::ZhCn).unwrap();
        let pack_bytes = BUILTIN_CODEX_ZH_CN.as_bytes();
        let sha = format!("{:x}", Sha256::digest(pack_bytes));
        fs::write(dir.join("codex.zh-CN.json"), pack_bytes).unwrap();

        let manifest = PackManifest {
            schema_version: 1,
            published_at: "2026-11-24T00:00:00Z".into(),
            files: vec![PackManifestFile {
                app: TargetApp::Codex,
                locale: PackLocale::ZhCn,
                filename: "codex.zh-CN.json".into(),
                pack_version: builtin.pack_version.clone(),
                sha256: sha.clone(),
            }],
        };
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();

        let (loaded, kind) = resolve_pack(Some(&dir), TargetApp::Codex, PackLocale::ZhCn).unwrap();
        assert_eq!(kind, "verified-override");
        assert_eq!(loaded.app, TargetApp::Codex);
        assert_eq!(loaded.pack_version, builtin.pack_version);

        // SHA-256 matches, but manifest packVersion disagrees with JSON body -> ManifestMetadataMismatch!
        let bad_version_manifest = PackManifest {
            schema_version: 1,
            published_at: "2026-11-24T00:00:00Z".into(),
            files: vec![PackManifestFile {
                app: TargetApp::Codex,
                locale: PackLocale::ZhCn,
                filename: "codex.zh-CN.json".into(),
                pack_version: "9.9.9-mismatched".into(),
                sha256: sha.clone(),
            }],
        };
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&bad_version_manifest).unwrap(),
        )
        .unwrap();
        let err =
            load_verified_pack_from_dir(&dir, TargetApp::Codex, PackLocale::ZhCn).unwrap_err();
        assert!(matches!(
            err,
            PackError::ManifestMetadataMismatch {
                field: "packVersion",
                ..
            }
        ));

        // SHA-256 matches, but manifest claims app=Claude while file body is app=Codex -> ManifestMetadataMismatch!
        let bad_app_manifest = PackManifest {
            schema_version: 1,
            published_at: "2026-11-24T00:00:00Z".into(),
            files: vec![PackManifestFile {
                app: TargetApp::Claude,
                locale: PackLocale::ZhCn,
                filename: "codex.zh-CN.json".into(),
                pack_version: builtin.pack_version.clone(),
                sha256: sha.clone(),
            }],
        };
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&bad_app_manifest).unwrap(),
        )
        .unwrap();
        let err =
            load_verified_pack_from_dir(&dir, TargetApp::Claude, PackLocale::ZhCn).unwrap_err();
        assert!(matches!(
            err,
            PackError::ManifestMetadataMismatch { field: "app", .. }
        ));

        // SHA-256 matches, but manifest claims locale=zh-TW while file body is zh-CN -> ManifestMetadataMismatch!
        let bad_locale_manifest = PackManifest {
            schema_version: 1,
            published_at: "2026-11-24T00:00:00Z".into(),
            files: vec![PackManifestFile {
                app: TargetApp::Codex,
                locale: PackLocale::ZhTw,
                filename: "codex.zh-CN.json".into(),
                pack_version: builtin.pack_version,
                sha256: sha,
            }],
        };
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&bad_locale_manifest).unwrap(),
        )
        .unwrap();
        let err =
            load_verified_pack_from_dir(&dir, TargetApp::Codex, PackLocale::ZhTw).unwrap_err();
        assert!(matches!(
            err,
            PackError::ManifestMetadataMismatch {
                field: "locale",
                ..
            }
        ));

        // Restore valid manifest, tamper pack bytes -> Sha256Mismatch!
        fs::write(
            dir.join("manifest.json"),
            serde_json::to_vec_pretty(&manifest).unwrap(),
        )
        .unwrap();
        fs::write(
            dir.join("codex.zh-CN.json"),
            format!("{BUILTIN_CODEX_ZH_CN} "),
        )
        .unwrap();
        let err =
            load_verified_pack_from_dir(&dir, TargetApp::Codex, PackLocale::ZhCn).unwrap_err();
        assert!(matches!(err, PackError::Sha256Mismatch { .. }));
    }

    #[test]
    fn linter_validates_content_skip_selectors_and_rejects_malformed_css() {
        for valid in [
            "pre",
            ".chat-message",
            "[data-testid='user-input-step']",
            "[data-testid*='planner-response-text']",
            "[contenteditable]:not([contenteditable='false'])",
            "div > p, span + code",
            r#"[data-description="Notes; Draft"]"#,
            r#"[data-list="a, b; c {d} (e) ::: @x"]"#,
            r#"[data-x="a\"b]c"]"#,
        ] {
            assert!(
                is_valid_css_selector(valid),
                "expected valid CSS selector to pass: {valid}"
            );
        }
        for invalid in [
            "",
            "   ",
            "div[broken",
            "[data-x='unclosed]",
            ":::bad",
            "div, , span",
            "div:not(",
            "div..bad",
            ".foo,",
            "div; color: red",
            "div { color: red }",
        ] {
            assert!(
                !is_valid_css_selector(invalid),
                "expected malformed CSS selector to fail: {invalid}"
            );
        }

        let mut valid_override = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        valid_override
            .content_skip_selectors
            .push(r#"[data-description="Notes; Draft"]"#.into());
        let ok_report = lint_pack(&valid_override);
        assert!(
            ok_report.ok,
            "legal quoted semicolon in attribute selector must pass lint: {:?}",
            ok_report.issues
        );

        let mut pack = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        pack.content_skip_selectors.push("div[broken".into());
        let report = lint_pack(&pack);
        assert!(!report.ok);
        assert_eq!(report.error_count, 1);
        assert!(report.issues[0].message.contains("invalid CSS selector"));
    }

    #[test]
    fn codex_json_catalog_rejects_malformed_icu() {
        let mut pack = builtin_pack(TargetApp::Codex, PackLocale::ZhCn).unwrap();
        for bad in [
            "{n, plural, one {# 项}}",
            "<link>{name}</b>",
            "{name",
            "{x, unknown}",
        ] {
            pack.json_catalog.insert("new.id".into(), bad.into());
            let report = lint_pack(&pack);
            assert!(
                report
                    .issues
                    .iter()
                    .any(|issue| issue.entry_key == "<jsonCatalog[new.id]>"),
                "{bad}"
            );
        }
    }

    #[test]
    fn linter_validates_dynamic_patterns_json_catalog_and_plugin_metadata() {
        let mut ag = builtin_pack(TargetApp::Antigravity, PackLocale::ZhCn).unwrap();
        ag.dynamic_patterns.push(DynamicPatternRule {
            key: "bad.unanchored".into(),
            pattern: r"Version (\d+)".into(),
            replacement: "版本 $1".into(),
            scope: "ui".into(),
        });
        ag.dynamic_patterns.push(DynamicPatternRule {
            key: "bad.lookahead".into(),
            pattern: r"^(?=foo)bar$".into(),
            replacement: "甲".into(),
            scope: "ui".into(),
        });
        let report = lint_pack(&ag);
        assert!(!report.ok);
        assert_eq!(report.error_count, 2);

        let mut claude = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();
        claude
            .json_catalog
            .insert("abc123".into(), "合法词条".into());
        assert!(lint_pack(&claude).ok);
        claude
            .json_catalog
            .insert("badSentinel".into(), "CCA_I18N_BEGIN".into());
        assert!(!lint_pack(&claude).ok);

        let mut codex = builtin_pack(TargetApp::Codex, PackLocale::ZhCn).unwrap();
        codex
            .plugin_metadata
            .insert("empty_plugin".into(), PluginMetadataEntry::default());
        assert!(!lint_pack(&codex).ok);
    }
}
