//! Shared archive module visibility & Node.js-aligned module resolution engine
//! used by both `i18n_pack::js_patch` (Claude / Codex JS literal safety analysis)
//! and `adapter_antigravity::preload_resolver` (Electron `BrowserWindow` preload proof).
//!
//! Runtime alignment: Node.js v24 default condition set
//! (`node`, `node-addons`, `module-sync`, `require`/`import`, `default`),
//! JSON declaration-order condition matching, `PATTERN_KEY_COMPARE` `*` specificity,
//! declaration-scoped `#imports` with cycle detection, `PACKAGE_SELF_RESOLVE`,
//! single-pass ESM URL percent-decoding, CJS trailing-slash directory resolution,
//! and explicit tracking of unpacked/symlink/budget-omitted read-only consumers.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashMap, HashSet};

/// Node.js v24 default active package conditions for CommonJS `require(...)`.
pub const ACTIVE_CONDITIONS_CJS: &[&str] =
    &["node", "node-addons", "module-sync", "require", "default"];

/// Node.js v24 default active package conditions for ES module `import` / `import(...)`.
pub const ACTIVE_CONDITIONS_ESM: &[&str] =
    &["node", "node-addons", "module-sync", "import", "default"];

/// Minimal zero-dependency RFC 8259 JSON AST preserving exact object key declaration order
/// so Node.js `package.json` `"imports"` / `"exports"` condition objects honor declaration order
/// (`{"default": ..., "require": ...}` matches `"default"` first, matching Node.js semantics).
#[derive(Clone, Debug)]
pub enum OrderedJson {
    Null,
    Bool,
    Number,
    String(String),
    Array(Vec<OrderedJson>),
    Object(Vec<(String, OrderedJson)>),
}

impl OrderedJson {
    pub fn parse(input: &str) -> Option<Self> {
        let mut p = OrderedJsonParser {
            bytes: input.as_bytes(),
            pos: 0,
        };
        // Bound recursion on archive-supplied manifests, including fields
        // unrelated to module resolution. Walking the result is recursive too.
        let val = p.parse_value(128)?;
        p.skip_ws();
        if p.pos == p.bytes.len() {
            Some(val)
        } else {
            None
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&[(String, OrderedJson)]> {
        match self {
            Self::Object(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&OrderedJson> {
        let entries = self.as_object()?;
        entries.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }
}

struct OrderedJsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> OrderedJsonParser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\t' | b'\n' | b'\r')
        {
            self.pos += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self, remaining: usize) -> Option<OrderedJson> {
        self.skip_ws();
        match self.peek()? {
            b'{' => self.parse_object(remaining.checked_sub(1)?),
            b'[' => self.parse_array(remaining.checked_sub(1)?),
            b'"' => self.parse_string().map(OrderedJson::String),
            b't' => {
                if self.bytes.get(self.pos..self.pos + 4) == Some(b"true") {
                    self.pos += 4;
                    Some(OrderedJson::Bool)
                } else {
                    None
                }
            }
            b'f' => {
                if self.bytes.get(self.pos..self.pos + 5) == Some(b"false") {
                    self.pos += 5;
                    Some(OrderedJson::Bool)
                } else {
                    None
                }
            }
            b'n' => {
                if self.bytes.get(self.pos..self.pos + 4) == Some(b"null") {
                    self.pos += 4;
                    Some(OrderedJson::Null)
                } else {
                    None
                }
            }
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => None,
        }
    }

    fn parse_object(&mut self, remaining: usize) -> Option<OrderedJson> {
        self.pos += 1; // '{'
        self.skip_ws();
        let mut entries: Vec<(String, OrderedJson)> = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Some(OrderedJson::Object(entries));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return None;
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return None;
            }
            self.pos += 1;
            let val = self.parse_value(remaining)?;
            if let Some((_, existing)) = entries.iter_mut().find(|(k, _)| *k == key) {
                *existing = val;
            } else {
                entries.push((key, val));
            }
            self.skip_ws();
            match self.peek()? {
                b',' => {
                    self.pos += 1;
                }
                b'}' => {
                    self.pos += 1;
                    return Some(OrderedJson::Object(entries));
                }
                _ => return None,
            }
        }
    }

    fn parse_array(&mut self, remaining: usize) -> Option<OrderedJson> {
        self.pos += 1; // '['
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Some(OrderedJson::Array(items));
        }
        loop {
            items.push(self.parse_value(remaining)?);
            self.skip_ws();
            match self.peek()? {
                b',' => {
                    self.pos += 1;
                }
                b']' => {
                    self.pos += 1;
                    return Some(OrderedJson::Array(items));
                }
                _ => return None,
            }
        }
    }

    fn parse_hex4(&mut self) -> Option<u16> {
        if self.pos + 4 > self.bytes.len() {
            return None;
        }
        let s = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4]).ok()?;
        let val = u16::from_str_radix(s, 16).ok()?;
        self.pos += 4;
        Some(val)
    }

    fn parse_string(&mut self) -> Option<String> {
        self.pos += 1; // '"'
        let mut out = String::new();
        let mut chunk_start = self.pos;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                out.push_str(std::str::from_utf8(&self.bytes[chunk_start..self.pos]).ok()?);
                self.pos += 1;
                return Some(out);
            }
            if b == b'\\' {
                out.push_str(std::str::from_utf8(&self.bytes[chunk_start..self.pos]).ok()?);
                self.pos += 1;
                let esc = *self.bytes.get(self.pos)?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code)
                            && self.bytes.get(self.pos..self.pos + 2) == Some(b"\\u")
                        {
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if (0xDC00..=0xDFFF).contains(&low) {
                                let cp = 0x10000
                                    + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                                out.push(char::from_u32(cp)?);
                            } else {
                                return None;
                            }
                        } else {
                            out.push(char::from_u32(code as u32)?);
                        }
                    }
                    _ => return None,
                }
                chunk_start = self.pos;
            } else if b < 0x20 {
                return None;
            } else {
                self.pos += 1;
            }
        }
        None
    }

    fn parse_number(&mut self) -> Option<OrderedJson> {
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        match self.peek()? {
            b'0' => self.pos += 1,
            b'1'..=b'9' => {
                while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                    self.pos += 1;
                }
            }
            _ => return None,
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            if !self.peek().is_some_and(|b| b.is_ascii_digit()) {
                return None;
            }
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !self.peek().is_some_and(|b| b.is_ascii_digit()) {
                return None;
            }
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.pos += 1;
            }
        }
        Some(OrderedJson::Number)
    }
}

/// Returns `true` if `spec` names a Node.js / Electron built-in module.
pub fn is_node_builtin_specifier(spec: &str) -> bool {
    let clean = spec.split(['?', '#']).next().unwrap_or(spec);
    if clean.starts_with("node:") {
        return true;
    }
    matches!(
        clean,
        "assert"
            | "assert/strict"
            | "async_hooks"
            | "buffer"
            | "child_process"
            | "cluster"
            | "console"
            | "constants"
            | "crypto"
            | "dgram"
            | "diagnostics_channel"
            | "dns"
            | "dns/promises"
            | "domain"
            | "electron"
            | "events"
            | "fs"
            | "fs/promises"
            | "http"
            | "http2"
            | "https"
            | "inspector"
            | "inspector/promises"
            | "module"
            | "net"
            | "os"
            | "path"
            | "path/posix"
            | "path/win32"
            | "perf_hooks"
            | "process"
            | "punycode"
            | "querystring"
            | "readline"
            | "readline/promises"
            | "repl"
            | "stream"
            | "stream/consumers"
            | "stream/promises"
            | "stream/web"
            | "string_decoder"
            | "sys"
            | "timers"
            | "timers/promises"
            | "tls"
            | "trace_events"
            | "tty"
            | "url"
            | "util"
            | "util/types"
            | "v8"
            | "vm"
            | "wasi"
            | "worker_threads"
            | "zlib"
    )
}

pub fn normalize_archive_rel_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

pub fn join_archive_path(base_dir: &str, rel: &str) -> Option<String> {
    let mut parts: Vec<&str> = if base_dir.is_empty() {
        Vec::new()
    } else {
        base_dir.split('/').filter(|s| !s.is_empty()).collect()
    };
    for seg in rel.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    Some(parts.join("/"))
}

pub fn ancestor_dirs(dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = dir;
    loop {
        out.push(cur.to_owned());
        if cur.is_empty() {
            break;
        }
        cur = cur.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
    }
    out
}

/// Single-pass ESM URL percent-decoding, rejecting encoded path separators (`%2F`, `%5C`)
/// exactly like Node.js's ESM resolver.
pub fn percent_decode_esm_specifier(spec: &str) -> Option<String> {
    if !spec.contains('%') {
        return Some(spec.to_owned());
    }
    let bytes = spec.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo) {
                let decoded = ((h << 4) | l) as u8;
                // Node.js ESM resolver rejects percent-encoded path separators `%2F` and `%5C`.
                if decoded == b'/' || decoded == b'\\' {
                    return None;
                }
                out.push(decoded);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

/// Resolve a relative URL (`new URL(rel, base)`) against `base_dir` according to WHATWG URL
/// path normalization rules:
/// - Strips `?query` and `#hash`
/// - Performs single-pass `%XX` decoding
/// - Preserves directory-ness when `rel` ends in `/`, `\`, `.`, `..`, `/.`, `/..`, `\.`, or `\..`
///   (e.g. `new URL('./sub/.', import.meta.url)` -> directory `sub`, NOT file `sub` whose parent is root!).
pub fn resolve_relative_url_to_archive_path(base_dir: &str, rel: &str) -> Option<(String, bool)> {
    let stripped = rel.split(['?', '#']).next().unwrap_or(rel);
    if stripped.is_empty() {
        return Some((base_dir.to_owned(), true));
    }
    let decoded = percent_decode_esm_specifier(stripped)?;
    let is_dir = decoded.ends_with('/')
        || decoded.ends_with('\\')
        || decoded == "."
        || decoded == ".."
        || decoded.ends_with("/.")
        || decoded.ends_with("/..")
        || decoded.ends_with("\\.")
        || decoded.ends_with("\\..");
    let joined = join_archive_path(base_dir, &decoded)?;
    Some((joined, is_dir))
}

/// Return the suffix after the *innermost directory* named node_modules.
/// Avoid allocating a normalized path for every dependency lookup.
pub(crate) fn node_modules_suffix(path: &str) -> Option<&str> {
    let mut rest = path;
    while let Some((parent, _)) = rest.rsplit_once(['/', '\\']) {
        let dir = parent.rsplit(['/', '\\']).next()?;
        if dir.eq_ignore_ascii_case("node_modules") {
            return Some(&path[parent.len() + 1..]);
        }
        rest = parent;
    }
    None
}

fn package_name(path: &str) -> Option<String> {
    let mut parts = path.split(['/', '\\']).filter(|s| !s.is_empty());
    let first = parts.next()?;
    if first.starts_with('@') {
        Some(format!("{first}/{}", parts.next()?))
    } else {
        Some(first.to_owned())
    }
}

pub fn extract_pkg_name_from_specifier(spec: &str) -> Option<String> {
    let clean = spec.split(['?', '#']).next().unwrap_or(spec);
    if let Some(suffix) = node_modules_suffix(clean) {
        return package_name(suffix);
    }
    if clean.starts_with(['.', '/', '\\'])
        || clean.contains(' ')
        || is_node_builtin_specifier(clean)
    {
        return None;
    }
    package_name(clean)
}

pub fn node_modules_pkg_of_archive_path(path: &str) -> Option<String> {
    package_name(node_modules_suffix(path)?)
}

/// Returns `true` for non-standard JS-loadable files (`.jsx`, `.ts`/`.tsx`/`.mts`/`.cts`,
/// extensionless files such as `./reader`, or unknown text extensions that Node CommonJS falls
/// back to executing with the `.js` loader such as `.coffee` or `.config`) even though the
/// static literal patcher never rewrites them.
pub fn is_readonly_js_consumer_candidate(relative_path: &str) -> bool {
    let basename = relative_path.rsplit(['/', '\\']).next().unwrap_or_default();
    let lower = basename.to_ascii_lowercase();
    is_readonly_basename(&lower)
}

pub(crate) fn is_readonly_basename(basename: &str) -> bool {
    if basename.ends_with(".d.ts") || basename.ends_with(".d.mts") || basename.ends_with(".d.cts") {
        return false;
    }
    if basename.is_empty() {
        return false;
    }
    let Some((_, ext)) = basename.rsplit_once('.') else {
        return !matches!(
            basename,
            "license"
                | "licence"
                | "notice"
                | "readme"
                | "changelog"
                | "authors"
                | "copying"
                | "makefile"
                | "dockerfile"
                | "procfile"
        );
    };
    !matches!(
        ext,
        "js" | "mjs"
            | "cjs"
            | "json"
            | "map"
            | "css"
            | "scss"
            | "sass"
            | "less"
            | "html"
            | "htm"
            | "xml"
            | "svg"
            | "png"
            | "jpg"
            | "jpeg"
            | "gif"
            | "webp"
            | "ico"
            | "icns"
            | "bmp"
            | "tiff"
            | "avif"
            | "woff"
            | "woff2"
            | "ttf"
            | "otf"
            | "eot"
            | "mp3"
            | "wav"
            | "ogg"
            | "mp4"
            | "webm"
            | "pdf"
            | "zip"
            | "gz"
            | "tar"
            | "br"
            | "zst"
            | "wasm"
            | "node"
            | "dll"
            | "so"
            | "dylib"
            | "exe"
            | "bin"
            | "dat"
            | "pak"
            | "md"
            | "markdown"
            | "txt"
            | "yml"
            | "yaml"
            | "toml"
            | "lock"
            | "sh"
            | "bat"
            | "ps1"
            | "cmd"
            | "py"
            | "rb"
            | "go"
            | "rs"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "cc"
            | "java"
            | "swift"
            | "m"
            | "mm"
            | "gyp"
            | "gypi"
            | "cmake"
            | "gradle"
            | "plist"
            | "strings"
            | "nib"
            | "storyboard"
            | "xib"
            | "tsbuildinfo"
    )
}

/// Normalize an ESM URL `?query`/`#fragment` suffix per Node.js URL resolution:
/// empty query (`?`) and empty fragment (`#`) collapse to empty strings (`""`), so
/// `./box.mjs?` and `./box.mjs#` share the exact same ESM module instance as `./box.mjs`.
pub fn normalize_esm_url_suffix(raw_suffix: &str) -> String {
    if raw_suffix.is_empty() {
        return String::new();
    }
    let (query_part, hash_part) = match raw_suffix.find('#') {
        Some(hi) => (&raw_suffix[..hi], Some(&raw_suffix[hi + 1..])),
        None => (raw_suffix, None),
    };
    let query = query_part.strip_prefix('?').unwrap_or("");
    let hash = hash_part.unwrap_or("");
    let mut out = String::new();
    if !query.is_empty() {
        out.push('?');
        out.push_str(query);
    }
    if !hash.is_empty() {
        out.push('#');
        out.push_str(hash);
    }
    out
}

fn split_url_suffix(spec: &str) -> (&str, Option<&str>) {
    match spec.find(['?', '#']) {
        Some(pos) => (&spec[..pos], Some(&spec[pos..])),
        None => (spec, None),
    }
}

/// Canonical Node.js runtime module cache key distinguishing CJS singletons from ESM URLs:
/// - When the resolved TARGET module is CommonJS (`!target_is_esm`), Node.js always returns the
///   exact same cached CJS `module.exports` singleton keyed strictly by physical path — even when
///   imported from ESM with distinct `?query` or `#fragment` suffixes (`./one.cjs?a` vs `./one.cjs?b`).
/// - When the resolved TARGET module is ESM (`target_is_esm`), non-empty `?query`/`#fragment`
///   suffixes (from either the specifier or a `#imports`/`exports` mapping target) distinguish
///   instances, while empty `?`/`#` suffixes collapse to the plain URL.
pub fn canonical_module_cache_key_for_format(
    resolved_path: &str,
    url_suffix: Option<&str>,
    target_is_esm: bool,
) -> String {
    if !target_is_esm {
        return format!("cjs::{resolved_path}");
    }
    let norm_suffix = url_suffix.map(normalize_esm_url_suffix).unwrap_or_default();
    format!("esm::{resolved_path}{norm_suffix}")
}

/// Canonical Node.js module cache key for a resolved archive path (caller-format wrapper).
pub fn canonical_module_cache_key(
    resolved_path: &str,
    raw_specifier: &str,
    is_esm: bool,
) -> String {
    if !is_esm || raw_specifier.starts_with('#') {
        return resolved_path.to_owned();
    }
    let (_, suffix) = split_url_suffix(raw_specifier);
    let norm_suffix = suffix.map(normalize_esm_url_suffix).unwrap_or_default();
    format!("{resolved_path}{norm_suffix}")
}

/// Extract bare package names referenced as targets inside `package.json` `"imports"` maps
/// so large-archive demand loading never omits packages referenced via `#subpath` aliases.
pub fn extract_imports_bare_packages(package_jsons: &BTreeMap<String, String>) -> Vec<String> {
    fn collect_from_val(val: &OrderedJson, out: &mut Vec<String>) {
        match val {
            OrderedJson::String(s) => {
                if !s.starts_with('.') && !s.starts_with('#') {
                    if let Some(pkg) = extract_pkg_name_from_specifier(s) {
                        out.push(pkg);
                    }
                }
            }
            OrderedJson::Array(arr) => {
                for item in arr {
                    collect_from_val(item, out);
                }
            }
            OrderedJson::Object(entries) => {
                for (_, sub) in entries {
                    collect_from_val(sub, out);
                }
            }
            _ => {}
        }
    }
    let mut out = Vec::new();
    for raw in package_jsons.values() {
        if let Some(pkg) = OrderedJson::parse(raw) {
            if let Some(imports) = pkg.get("imports") {
                collect_from_val(imports, &mut out);
            }
        }
    }
    out
}

fn is_valid_pkg_mapping_target(s: &str, require_dot_slash: bool) -> bool {
    if s.is_empty() {
        return false;
    }
    let (path_part, _) = split_url_suffix(s);
    if require_dot_slash {
        if !path_part.starts_with("./") {
            return false;
        }
        let lower = path_part.to_ascii_lowercase();
        if lower.contains("%2f") || lower.contains("%5c") {
            return false;
        }
        if path_part
            .split('/')
            .skip(1)
            .any(|seg| seg == ".." || seg == "." || seg.eq_ignore_ascii_case("node_modules"))
        {
            return false;
        }
        true
    } else {
        if path_part.starts_with("./") {
            let lower = path_part.to_ascii_lowercase();
            if lower.contains("%2f") || lower.contains("%5c") {
                return false;
            }
            return !path_part.split('/').skip(1).any(|seg| seg == "..");
        }
        !path_part.starts_with("../") && !path_part.starts_with('/')
    }
}

fn resolve_pkg_condition_target_inner(
    val: &OrderedJson,
    is_esm: bool,
    require_dot_slash: bool,
) -> Option<String> {
    let active = if is_esm {
        ACTIVE_CONDITIONS_ESM
    } else {
        ACTIVE_CONDITIONS_CJS
    };
    match val {
        OrderedJson::String(s) => {
            if is_valid_pkg_mapping_target(s, require_dot_slash) {
                Some(s.clone())
            } else {
                None
            }
        }
        OrderedJson::Array(arr) => arr
            .iter()
            .find_map(|item| resolve_pkg_condition_target_inner(item, is_esm, require_dot_slash)),
        OrderedJson::Object(entries) => {
            // Node.js evaluates condition keys in exact JSON declaration order!
            for (key, sub) in entries {
                if active.contains(&key.as_str()) {
                    if let Some(res) =
                        resolve_pkg_condition_target_inner(sub, is_esm, require_dot_slash)
                    {
                        return Some(res);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

pub fn resolve_pkg_condition_target(val: &OrderedJson, is_esm: bool) -> Option<String> {
    resolve_pkg_condition_target_inner(val, is_esm, false)
}

fn match_pkg_mapping_inner(
    entries: &[(String, OrderedJson)],
    key: &str,
    is_esm: bool,
    require_dot_slash: bool,
) -> Option<String> {
    if let Some((_, val)) = entries
        .iter()
        .rev()
        .find(|(k, _)| k == key && !k.contains('*'))
    {
        return resolve_pkg_condition_target_inner(val, is_esm, require_dot_slash);
    }
    // Node.js `PATTERN_KEY_COMPARE`: longest prefix before `*` wins; ties broken by longest suffix.
    let mut matched: Vec<(&str, &str, &OrderedJson)> = Vec::new();
    for (pattern, val) in entries {
        if let Some((prefix, suffix)) = pattern.split_once('*') {
            if !suffix.contains('*')
                && key.starts_with(prefix)
                && key.ends_with(suffix)
                && key.len() >= prefix.len() + suffix.len()
            {
                matched.push((prefix, suffix, val));
            }
        }
    }
    matched.sort_by(|(pa, sa, _), (pb, sb, _)| {
        pb.len()
            .cmp(&pa.len())
            .then_with(|| sb.len().cmp(&sa.len()))
    });
    for (prefix, suffix, val) in matched {
        let star = &key[prefix.len()..key.len() - suffix.len()];
        if let Some(target) = resolve_pkg_condition_target_inner(val, is_esm, require_dot_slash) {
            return Some(target.replace('*', star));
        }
    }
    None
}

pub fn match_pkg_mapping(
    entries: &[(String, OrderedJson)],
    key: &str,
    is_esm: bool,
) -> Option<String> {
    match_pkg_mapping_inner(entries, key, is_esm, false)
}

pub fn resolve_pkg_exports_field(
    exports: &OrderedJson,
    subpath: &str,
    is_esm: bool,
) -> Option<String> {
    let exp_key = if subpath.is_empty() {
        ".".to_owned()
    } else {
        format!("./{subpath}")
    };
    match exports {
        OrderedJson::String(_) | OrderedJson::Array(_) => {
            if subpath.is_empty() {
                resolve_pkg_condition_target_inner(exports, is_esm, true)
            } else {
                None
            }
        }
        OrderedJson::Object(entries) => {
            let is_subpath_map = entries.iter().any(|(k, _)| k.starts_with('.'));
            if is_subpath_map {
                match_pkg_mapping_inner(entries, &exp_key, is_esm, true)
            } else if subpath.is_empty() {
                resolve_pkg_condition_target_inner(exports, is_esm, true)
            } else {
                None
            }
        }
        _ => None,
    }
}

pub fn package_json_type_is_module(
    norm_path: &str,
    package_jsons: &BTreeMap<String, OrderedJson>,
) -> bool {
    let dir = norm_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    for anc in ancestor_dirs(dir) {
        let pkg_key = if anc.is_empty() {
            "package.json".to_owned()
        } else {
            format!("{anc}/package.json")
        };
        if let Some(pkg) = package_jsons.get(&pkg_key) {
            if let Some(ty) = pkg.get("type").and_then(|v| v.as_str()) {
                return ty == "module";
            }
            return false;
        }
    }
    false
}

/// Resolution outcome distinguishing a visible archive module, a Node/Electron built-in,
/// an explicitly omitted/unpacked/over-budget consumer, or a missing target.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResolveOutcome {
    Found(String),
    NodeBuiltin(String),
    Omitted { target: String, reason: String },
    NotFound,
}

/// Shared archive file & package index used by both Claude/Codex key-taint analysis and
/// Antigravity preload entry resolution.
#[derive(Clone, Debug, Default)]
pub struct ArchiveModuleIndex {
    pub files: HashSet<String>,
    pub lower_files: HashMap<String, String>,
    pub package_jsons: BTreeMap<String, OrderedJson>,
    pub omitted_package_jsons: HashMap<String, String>,
    pub omitted_paths: HashMap<String, String>,
    pub omitted_packages: HashMap<String, String>,
    pub case_sensitive: bool,
}

impl ArchiveModuleIndex {
    pub fn new(case_sensitive: bool) -> Self {
        Self {
            case_sensitive,
            ..Self::default()
        }
    }

    pub fn add_file(&mut self, path: &str) {
        let norm = normalize_archive_rel_path(path);
        if norm.is_empty() {
            return;
        }
        self.lower_files
            .entry(norm.to_ascii_lowercase())
            .or_insert_with(|| norm.clone());
        self.files.insert(norm);
    }

    pub fn add_package_json(&mut self, path: &str, raw_json: &str) {
        let norm = normalize_archive_rel_path(path);
        if let Some(parsed) = OrderedJson::parse(raw_json) {
            self.package_jsons.insert(norm, parsed);
        }
    }

    pub fn add_omitted_package_json(&mut self, path: &str, reason: impl Into<String>) {
        let norm = normalize_archive_rel_path(path);
        if !norm.is_empty() {
            self.omitted_package_jsons.insert(norm, reason.into());
        }
    }

    pub fn add_omitted_path(&mut self, path: &str, reason: impl Into<String>) {
        let norm = normalize_archive_rel_path(path);
        if !norm.is_empty() {
            self.omitted_paths.insert(norm, reason.into());
        }
    }

    pub fn add_omitted_package(&mut self, pkg: &str, reason: impl Into<String>) {
        if !pkg.is_empty() {
            self.omitted_packages.insert(pkg.to_owned(), reason.into());
        }
    }

    pub fn lookup_exact(&self, norm: &str) -> Option<String> {
        let clean = norm.trim_start_matches("./");
        if self.files.contains(clean) {
            return Some(clean.to_owned());
        }
        if !self.case_sensitive {
            if let Some(found) = self.lower_files.get(&clean.to_ascii_lowercase()) {
                return Some(found.clone());
            }
        }
        None
    }

    fn lookup_omitted_exact(&self, norm: &str) -> Option<String> {
        let clean = norm.trim_start_matches("./");
        if let Some(reason) = self.omitted_paths.get(clean) {
            return Some(reason.clone());
        }
        if !self.case_sensitive {
            let lower = clean.to_ascii_lowercase();
            for (p, r) in &self.omitted_paths {
                if p.to_ascii_lowercase() == lower {
                    return Some(r.clone());
                }
            }
        }
        None
    }

    fn lookup_omitted_package_json(&self, pkg_key: &str) -> Option<String> {
        let clean = pkg_key.trim_start_matches("./");
        if let Some(reason) = self.omitted_package_jsons.get(clean) {
            return Some(reason.clone());
        }
        if !self.case_sensitive {
            let lower = clean.to_ascii_lowercase();
            for (p, r) in &self.omitted_package_jsons {
                if p.to_ascii_lowercase() == lower {
                    return Some(r.clone());
                }
            }
        }
        None
    }

    fn resolve_as_file(&self, norm: &str, is_esm: bool) -> ResolveOutcome {
        if let Some(found) = self.lookup_exact(norm) {
            return ResolveOutcome::Found(found);
        }
        if let Some(reason) = self.lookup_omitted_exact(norm) {
            return ResolveOutcome::Omitted {
                target: norm.to_owned(),
                reason,
            };
        }
        // Node.js CommonJS `LOAD_AS_FILE` appends `.js` and `.json` (`.node`), NEVER `.cjs`,
        // `.mjs`, or `.jsx`. Explicit `./mod.jsx` still matches `lookup_exact` above.
        if !is_esm {
            for ext in [".js", ".json"] {
                let cand = format!("{norm}{ext}");
                if let Some(found) = self.lookup_exact(&cand) {
                    return ResolveOutcome::Found(found);
                }
                if let Some(reason) = self.lookup_omitted_exact(&cand) {
                    return ResolveOutcome::Omitted {
                        target: cand,
                        reason,
                    };
                }
            }
        }
        ResolveOutcome::NotFound
    }

    fn resolve_as_directory(&self, dir: &str, is_esm: bool) -> ResolveOutcome {
        let pkg_key = if dir.is_empty() {
            "package.json".to_owned()
        } else {
            format!("{dir}/package.json")
        };
        if let Some(reason) = self.lookup_omitted_package_json(&pkg_key) {
            return ResolveOutcome::Omitted {
                target: pkg_key,
                reason,
            };
        }
        if let Some(pkg) = self.package_jsons.get(&pkg_key) {
            if let Some(main) = pkg.get("main").and_then(|v| v.as_str()) {
                if let Some(main_norm) = join_archive_path(dir, main) {
                    match self.resolve_as_file(&main_norm, false) {
                        ResolveOutcome::NotFound => {}
                        other => return other,
                    }
                    let idx_cand = format!("{main_norm}/index.js");
                    if let Some(found) = self.lookup_exact(&idx_cand) {
                        return ResolveOutcome::Found(found);
                    }
                    if let Some(reason) = self.lookup_omitted_exact(&idx_cand) {
                        return ResolveOutcome::Omitted {
                            target: idx_cand,
                            reason,
                        };
                    }
                }
            }
        }
        if !is_esm {
            for idx_name in ["index.js", "index.json"] {
                let cand = if dir.is_empty() {
                    idx_name.to_owned()
                } else {
                    format!("{dir}/{idx_name}")
                };
                if let Some(found) = self.lookup_exact(&cand) {
                    return ResolveOutcome::Found(found);
                }
                if let Some(reason) = self.lookup_omitted_exact(&cand) {
                    return ResolveOutcome::Omitted {
                        target: cand,
                        reason,
                    };
                }
            }
        }
        ResolveOutcome::NotFound
    }

    /// Resolve a relative specifier against `base_dir`.
    /// `decode_percent` controls single-pass URL percent-decoding:
    /// - `true` for `package.json` `"exports"` / `"imports"` targets (both CJS and ESM!)
    /// - `false` for direct CJS relative `require("./a%20b")` and already-decoded ESM specifiers.
    fn resolve_relative_from_dir(
        &self,
        base_dir: &str,
        rel: &str,
        is_esm: bool,
        decode_percent: bool,
    ) -> ResolveOutcome {
        let path_part = if decode_percent {
            split_url_suffix(rel).0
        } else {
            rel
        };
        let decoded_rel = if decode_percent {
            match percent_decode_esm_specifier(path_part) {
                Some(d) => d,
                None => return ResolveOutcome::NotFound,
            }
        } else {
            path_part.to_owned()
        };
        let trailing_slash = decoded_rel.ends_with('/') || decoded_rel.ends_with('\\');
        let Some(norm) = join_archive_path(base_dir, &decoded_rel) else {
            return ResolveOutcome::NotFound;
        };
        if is_esm {
            if !trailing_slash {
                if let Some(found) = self.lookup_exact(&norm) {
                    return ResolveOutcome::Found(found);
                }
                if let Some(reason) = self.lookup_omitted_exact(&norm) {
                    return ResolveOutcome::Omitted {
                        target: norm,
                        reason,
                    };
                }
                // Bundler fallback for extensionless ESM relative imports when exact match is absent.
                match self.resolve_as_file(&norm, false) {
                    ResolveOutcome::NotFound => {}
                    other => return other,
                }
            }
            return self.resolve_as_directory(&norm, false);
        }
        // Node.js CommonJS: a trailing `/` forces directory resolution (`./lib/` -> `lib/index.js`,
        // NEVER `lib.js`). Otherwise `LOAD_AS_FILE` precedes `LOAD_AS_DIRECTORY`.
        if trailing_slash {
            return self.resolve_as_directory(&norm, false);
        }
        match self.resolve_as_file(&norm, false) {
            ResolveOutcome::NotFound => self.resolve_as_directory(&norm, false),
            other => other,
        }
    }

    pub fn resolve_specifier(
        &self,
        from_dir: &str,
        raw_specifier: &str,
        is_esm: bool,
    ) -> ResolveOutcome {
        self.resolve_specifier_detailed(from_dir, raw_specifier, is_esm)
            .0
    }

    /// Resolve a specifier and also return its effective normalized URL suffix (`?query`/`#hash`)
    /// from either a `package.json` `#imports`/`exports` mapping target or an ESM raw specifier.
    pub fn resolve_specifier_detailed(
        &self,
        from_dir: &str,
        raw_specifier: &str,
        is_esm: bool,
    ) -> (ResolveOutcome, Option<String>) {
        let mut visited_imports = HashSet::new();
        self.resolve_specifier_inner(from_dir, raw_specifier, is_esm, &mut visited_imports)
    }

    /// Resolve a CommonJS specifier using explicit `require.resolve(spec, { paths })` search roots.
    pub fn resolve_specifier_with_paths(
        &self,
        search_dirs: &[String],
        raw_specifier: &str,
    ) -> ResolveOutcome {
        for dir in search_dirs {
            let res = self.resolve_specifier(dir, raw_specifier, false);
            if !matches!(res, ResolveOutcome::NotFound) {
                return res;
            }
        }
        ResolveOutcome::NotFound
    }

    fn resolve_specifier_inner(
        &self,
        from_dir: &str,
        raw_specifier: &str,
        is_esm: bool,
        visited_imports: &mut HashSet<(String, String)>,
    ) -> (ResolveOutcome, Option<String>) {
        if raw_specifier.is_empty() {
            return (ResolveOutcome::NotFound, None);
        }
        let mut outer_url_suffix: Option<String> = None;
        let spec_owned: String = if is_esm && !raw_specifier.starts_with('#') {
            let (stripped, raw_suf) = split_url_suffix(raw_specifier);
            if let Some(suf) = raw_suf {
                let norm = normalize_esm_url_suffix(suf);
                if !norm.is_empty() {
                    outer_url_suffix = Some(norm);
                }
            }
            match percent_decode_esm_specifier(stripped) {
                Some(d) => d,
                None => return (ResolveOutcome::NotFound, None),
            }
        } else {
            raw_specifier.to_owned()
        };
        let spec = spec_owned.as_str();
        if spec.is_empty() {
            return (ResolveOutcome::NotFound, None);
        }
        if is_node_builtin_specifier(spec) {
            return (ResolveOutcome::NodeBuiltin(spec.to_owned()), None);
        }

        // 1. Subpath `#imports` from nearest ancestor `package.json`.
        if spec.starts_with('#') {
            for anc in ancestor_dirs(from_dir) {
                let pkg_key = if anc.is_empty() {
                    "package.json".to_owned()
                } else {
                    format!("{anc}/package.json")
                };
                if let Some(reason) = self.lookup_omitted_package_json(&pkg_key) {
                    return (
                        ResolveOutcome::Omitted {
                            target: pkg_key,
                            reason,
                        },
                        None,
                    );
                }
                if let Some(pkg) = self.package_jsons.get(&pkg_key) {
                    if let Some(imports) = pkg.get("imports").and_then(|v| v.as_object()) {
                        if let Some(target) = match_pkg_mapping(imports, spec, is_esm) {
                            if !visited_imports.insert((anc.clone(), spec.to_owned())) {
                                // Break cyclic `#imports` mappings cleanly.
                                return (ResolveOutcome::NotFound, None);
                            }
                            if target.starts_with('.') {
                                let (_, target_suf) = split_url_suffix(&target);
                                let norm_suf = target_suf
                                    .map(normalize_esm_url_suffix)
                                    .filter(|s| !s.is_empty());
                                // Node.js `PACKAGE_IMPORTS_RESOLVE` always URL-decodes target
                                // strings for BOTH CJS `require('#...')` and ESM `import '#...'`.
                                return (
                                    self.resolve_relative_from_dir(&anc, &target, is_esm, true),
                                    norm_suf,
                                );
                            }
                            // Bare targets in `package.json` `"imports"` resolve from the declaring
                            // package directory (`anc`), NEVER from the consumer's directory!
                            return self.resolve_specifier_inner(
                                &anc,
                                &target,
                                is_esm,
                                visited_imports,
                            );
                        }
                    }
                    break;
                }
            }
            return (ResolveOutcome::NotFound, None);
        }

        // 2. Relative specifier (`./...`, `../...`, `.`, `..`).
        if spec == "." || spec == ".." || spec.starts_with("./") || spec.starts_with("../") {
            return (
                self.resolve_relative_from_dir(from_dir, spec, is_esm, false),
                outer_url_suffix,
            );
        }

        // 3. Bare package specifier (`pkg`, `pkg/sub`, `@scope/pkg`, `@scope/pkg/sub`).
        let cleaned = spec.replace('\\', "/");
        let segs: Vec<&str> = cleaned.split('/').filter(|s| !s.is_empty()).collect();
        if segs.is_empty() {
            return (ResolveOutcome::NotFound, None);
        }
        let (pkg_name, subpath) = if segs[0].starts_with('@') {
            if segs.len() < 2 {
                return (ResolveOutcome::NotFound, None);
            }
            (format!("{}/{}", segs[0], segs[1]), segs[2..].join("/"))
        } else {
            (segs[0].to_owned(), segs[1..].join("/"))
        };

        // 3a. Node.js `PACKAGE_SELF_RESOLVE`: check nearest enclosing `package.json` first!
        for anc in ancestor_dirs(from_dir) {
            let pkg_key = if anc.is_empty() {
                "package.json".to_owned()
            } else {
                format!("{anc}/package.json")
            };
            if let Some(reason) = self.lookup_omitted_package_json(&pkg_key) {
                return (
                    ResolveOutcome::Omitted {
                        target: pkg_key,
                        reason,
                    },
                    None,
                );
            }
            if let Some(pkg) = self.package_jsons.get(&pkg_key) {
                if let Some(name) = pkg.get("name").and_then(|v| v.as_str()) {
                    if name == pkg_name {
                        if let Some(exports) = pkg.get("exports") {
                            if let Some(target) =
                                resolve_pkg_exports_field(exports, &subpath, is_esm)
                            {
                                let (_, target_suf) = split_url_suffix(&target);
                                let eff_suf = outer_url_suffix.clone().or_else(|| {
                                    target_suf
                                        .map(normalize_esm_url_suffix)
                                        .filter(|s| !s.is_empty())
                                });
                                // Package `exports` targets are always URL-encoded in Node.js
                                // (for both CJS and ESM callers).
                                let res =
                                    self.resolve_relative_from_dir(&anc, &target, is_esm, true);
                                if !matches!(res, ResolveOutcome::NotFound) {
                                    return (res, eff_suf);
                                }
                            }
                        }
                    }
                    break;
                }
            }
            if anc == "node_modules" || anc.ends_with("/node_modules") {
                break;
            }
        }

        // 3b. Ancestor `node_modules/` lookup.
        for anc in ancestor_dirs(from_dir) {
            let pkg_dir = if anc.is_empty() {
                format!("node_modules/{pkg_name}")
            } else {
                format!("{anc}/node_modules/{pkg_name}")
            };
            let pkg_json_key = format!("{pkg_dir}/package.json");
            if let Some(reason) = self.lookup_omitted_package_json(&pkg_json_key) {
                return (
                    ResolveOutcome::Omitted {
                        target: pkg_json_key,
                        reason,
                    },
                    None,
                );
            }
            if let Some(pkg) = self.package_jsons.get(&pkg_json_key) {
                if let Some(exports) = pkg.get("exports") {
                    if let Some(target) = resolve_pkg_exports_field(exports, &subpath, is_esm) {
                        let (_, target_suf) = split_url_suffix(&target);
                        let eff_suf = outer_url_suffix.clone().or_else(|| {
                            target_suf
                                .map(normalize_esm_url_suffix)
                                .filter(|s| !s.is_empty())
                        });
                        // Package `exports` targets are always URL-encoded in Node.js
                        // (for both CJS and ESM callers).
                        let res = self.resolve_relative_from_dir(&pkg_dir, &target, is_esm, true);
                        if !matches!(res, ResolveOutcome::NotFound) {
                            return (res, eff_suf);
                        }
                    }
                    // When `exports` exists in package.json, Node.js forbids falling through to
                    // `main` or direct subpath lookup for this package directory.
                    if let Some(reason) = self.omitted_packages.get(&pkg_name) {
                        return (
                            ResolveOutcome::Omitted {
                                target: pkg_name.clone(),
                                reason: reason.clone(),
                            },
                            None,
                        );
                    }
                    continue;
                }
            }
            let res = if subpath.is_empty() {
                self.resolve_as_directory(&pkg_dir, false)
            } else {
                self.resolve_relative_from_dir(&pkg_dir, &subpath, false, false)
            };
            if !matches!(res, ResolveOutcome::NotFound) {
                return (res, outer_url_suffix);
            }
        }

        if let Some(reason) = self.omitted_packages.get(&pkg_name) {
            return (
                ResolveOutcome::Omitted {
                    target: pkg_name,
                    reason: reason.clone(),
                },
                None,
            );
        }

        (ResolveOutcome::NotFound, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependency_specifiers_use_exact_directories_and_the_node_test_prefix() {
        assert_eq!(
            extract_pkg_name_from_specifier("test").as_deref(),
            Some("test")
        );
        assert_eq!(extract_pkg_name_from_specifier("node:test"), None);
        assert_eq!(
            extract_pkg_name_from_specifier("./my_node_modules/pkg/index.js"),
            None
        );
        assert_eq!(
            node_modules_pkg_of_archive_path("my_node_modules/pkg/index.js"),
            None
        );
        let path = r"outer/node_modules/dependency\NODE_MODULES\@group\inner\main.cjs";
        assert_eq!(
            node_modules_pkg_of_archive_path(path).as_deref(),
            Some("@group/inner")
        );
        assert_eq!(
            extract_pkg_name_from_specifier(path).as_deref(),
            Some("@group/inner")
        );
    }

    #[test]
    fn manifest_parser_bounds_mixed_array_and_object_depth() {
        let nested = |n: usize| format!("{}null{}", r#"{"x":["#.repeat(n), "]}".repeat(n));
        assert!(OrderedJson::parse(&nested(64)).is_some());
        assert!(OrderedJson::parse(&nested(65)).is_none());
    }
}
