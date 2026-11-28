//! Single authoritative Rust privacy redaction engine for audit logs, IPC views, and exports.
//!
//! Shared between:
//! - [`crate::audit_store::AuditStore::list_with_privacy`] (Tauri `get_audit_logs` privacy view)
//! - [`crate::audit_store::AuditStore::export_json`] (Tauri `export_audit_logs` clipboard/preview export)
//! - [`crate::diagnostics::scrub_diagnostics_text`] (read-only diagnostic bundle scrubber)
//!
//! Synchronized with frontend defense-in-depth `src/shared/privacy.ts` via the shared cross-language
//! golden fixture `tests/fixtures/privacy_redaction_cases.json`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use tx_engine::AuditRecord;

/// Strip URL credentials (`user:pass@`), query parameters (`?key=...`), and fragments (`#...`)
/// before persisting any verification endpoint URL into `audit.jsonl`.
pub fn sanitize_endpoint_url_for_audit(raw: &str) -> String {
    sanitize_endpoint_url_for_audit_with_secrets(raw, &[])
}

fn percent_encode_url_path_secret(secret: &str) -> String {
    let mut encoded = String::with_capacity(secret.len());
    for &b in secret.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            encoded.push(b as char);
        } else {
            encoded.push_str(&format!("%{b:02X}"));
        }
    }
    encoded
}

fn whatwg_path_segment_encode_secret(secret: &str) -> Option<String> {
    let mut url = url::Url::parse("https://placeholder.invalid/p").ok()?;
    url.path_segments_mut().ok()?.push(secret);
    url.path_segments()
        .and_then(|mut s| s.next_back())
        .map(str::to_owned)
}

fn scrub_known_secret_variants_plain(text: &str, secrets: &[&str]) -> String {
    let mut out = text.to_string();
    for raw in secrets {
        let secret = raw.trim();
        if secret.len() < 3 {
            continue;
        }
        let mut variants = vec![secret.to_string()];
        let pct_upper = percent_encode_url_path_secret(secret);
        if pct_upper != secret {
            variants.push(pct_upper.clone());
            let pct_lower = pct_upper.to_ascii_lowercase();
            if pct_lower != pct_upper {
                variants.push(pct_lower);
            }
        }
        if let Some(whatwg_seg) = whatwg_path_segment_encode_secret(secret) {
            if !variants.contains(&whatwg_seg) {
                variants.push(whatwg_seg.clone());
            }
            let whatwg_lower = whatwg_seg.to_ascii_lowercase();
            if !variants.contains(&whatwg_lower) {
                variants.push(whatwg_lower);
            }
        }
        let form_enc: String = url::form_urlencoded::byte_serialize(secret.as_bytes()).collect();
        if !variants.contains(&form_enc) {
            variants.push(form_enc.clone());
        }
        let form_lower = form_enc.to_ascii_lowercase();
        if !variants.contains(&form_lower) {
            variants.push(form_lower);
        }
        for variant in variants {
            if variant.len() >= 3 && out.contains(&variant) {
                out = out.replace(&variant, "***");
            }
        }
    }
    mask_token_prefix(&mut out, "sk-", 6);
    mask_token_prefix(&mut out, "AIza", 8);
    out
}

pub fn scrub_known_secrets_in_text(text: &str, secrets: &[&str]) -> String {
    let with_urls_scrubbed = transform_http_urls_in_prose(text, |url_slice| {
        sanitize_endpoint_url_for_audit_with_secrets(url_slice, secrets)
    });
    scrub_known_secret_variants_plain(&with_urls_scrubbed, secrets)
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut idx = 0usize;
    while idx < bytes.len() {
        if bytes[idx] == b'%' && idx + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[idx + 1]), hex_nibble(bytes[idx + 2])) {
                out.push((hi << 4) | lo);
                idx += 3;
                continue;
            }
        }
        out.push(bytes[idx]);
        idx += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn segment_matches_secret(raw_seg: &str, dec_seg: &str, secret: &str, dec_secret: &str) -> bool {
    if secret.is_empty() {
        return false;
    }
    let dec2 = percent_decode_lossy(dec_seg);
    let dec_plus = dec_seg.replace('+', " ");
    let dec2_plus = dec2.replace('+', " ");
    if secret.len() < 3 {
        for candidate in [raw_seg, dec_seg, &dec2, &dec_plus, &dec2_plus] {
            if candidate == secret || (!dec_secret.is_empty() && candidate == dec_secret) {
                return true;
            }
        }
        return false;
    }
    for candidate in [raw_seg, dec_seg, &dec2, &dec_plus, &dec2_plus] {
        if candidate.contains(secret) || (dec_secret.len() >= 3 && candidate.contains(dec_secret)) {
            return true;
        }
    }
    false
}

/// Strip URL credentials, query parameters, fragments, AND any known request secrets (including
/// 1–2 byte exact path segments as well as raw, WHATWG path-encoded, RFC 3986 percent-encoded,
/// double-encoded, and multi-segment forms) from URL path segments before writing to disk
/// (`audit.jsonl`) or returning verification reports to the UI.
pub fn sanitize_endpoint_url_for_audit_with_secrets(raw: &str, secrets: &[&str]) -> String {
    match url::Url::parse(raw.trim()) {
        Ok(mut parsed) => {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.set_query(None);
            parsed.set_fragment(None);
            let active_secrets: Vec<(String, String)> = secrets
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| (s.to_string(), percent_decode_lossy(s)))
                .collect();
            if !active_secrets.is_empty() {
                let raw_segments: Vec<String> = parsed
                    .path_segments()
                    .map(|segs| segs.map(str::to_string).collect())
                    .unwrap_or_default();
                if !raw_segments.is_empty() {
                    let decoded_segments: Vec<String> = raw_segments
                        .iter()
                        .map(|seg| percent_decode_lossy(seg))
                        .collect();
                    let mut masked = vec![false; raw_segments.len()];
                    for (idx, (raw_seg, dec_seg)) in
                        raw_segments.iter().zip(decoded_segments.iter()).enumerate()
                    {
                        if active_secrets.iter().any(|(secret, dec_secret)| {
                            segment_matches_secret(raw_seg, dec_seg, secret, dec_secret)
                        }) {
                            masked[idx] = true;
                        }
                    }
                    // Also scrub secrets containing literal `/` split across consecutive segments,
                    // masking only minimal matching spans so unrelated neighbor segments (`tenant`,
                    // `v1`, `models`) are preserved when unredacted.
                    let slash_secrets: Vec<&(String, String)> = active_secrets
                        .iter()
                        .filter(|(s, ds)| s.contains('/') || ds.contains('/'))
                        .collect();
                    if !slash_secrets.is_empty() {
                        let span_matches = |s: usize, e: usize| -> bool {
                            let jr = raw_segments[s..=e].join("/");
                            let jd = decoded_segments[s..=e].join("/");
                            slash_secrets.iter().any(|(secret, dec_secret)| {
                                segment_matches_secret(&jr, &jd, secret, dec_secret)
                            })
                        };
                        for start in 0..decoded_segments.len() {
                            for end in (start + 1)..decoded_segments.len() {
                                if span_matches(start, end)
                                    && !span_matches(start + 1, end)
                                    && !span_matches(start, end - 1)
                                {
                                    for slot in &mut masked[start..=end] {
                                        *slot = true;
                                    }
                                }
                            }
                        }
                    }
                    if masked.iter().any(|&m| m) {
                        let mut rebuilt = String::new();
                        for (idx, raw_seg) in raw_segments.iter().enumerate() {
                            rebuilt.push('/');
                            if masked[idx] {
                                rebuilt.push_str("***");
                            } else {
                                rebuilt.push_str(raw_seg);
                            }
                        }
                        parsed.set_path(&rebuilt);
                    }
                }
            }
            let cleaned = parsed.to_string();
            scrub_known_secret_variants_plain(&cleaned, secrets)
        }
        Err(_) => "<redacted-invalid-url>".to_string(),
    }
}

const STANDARD_VERIFIER_PATH_SEGMENTS: &[&str] = &[
    "v1",
    "v1beta",
    "v1alpha",
    "v2",
    "v2beta",
    "models",
    "chat",
    "completions",
    "messages",
    "responses",
    "openai",
    "anthropic",
    "gemini",
    "api",
    "beta",
    "***",
];

fn mask_nonstandard_verify_url_path(url_text: &str) -> String {
    let Some(scheme_len) = starts_with_http_scheme(url_text) else {
        return url_text.to_string();
    };
    let after_scheme = &url_text[scheme_len..];
    let Some(slash_rel) = after_scheme.find('/') else {
        return url_text.to_string();
    };
    let path_start = scheme_len + slash_rel;
    let rest = &url_text[path_start..];
    let path_end_rel = rest.find(|c| matches!(c, '?' | '#')).unwrap_or(rest.len());
    let path_slice = &rest[..path_end_rel];
    let mut masked_path = String::with_capacity(path_slice.len());
    for (idx, seg) in path_slice.split('/').enumerate() {
        if idx > 0 {
            masked_path.push('/');
        }
        if seg.is_empty()
            || STANDARD_VERIFIER_PATH_SEGMENTS
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(seg))
        {
            masked_path.push_str(seg);
        } else {
            masked_path.push_str("***");
        }
    }
    format!(
        "{}{}{}",
        &url_text[..path_start],
        masked_path,
        &rest[path_end_rel..]
    )
}

fn transform_http_urls_in_prose<F>(text: &str, mut transform: F) -> String
where
    F: FnMut(&str) -> String,
{
    let mut out = text.to_string();
    let mut cursor = 0usize;
    while let Some((rel, _scheme_len)) = find_next_http_scheme(&out[cursor..]) {
        let start = cursor + rel;
        let opening_single_quote = out[..start].ends_with('\'');
        let opening_curly_single_quote = out[..start].ends_with('‘');
        let tail = &out[start..];
        let mut end_rel = tail.len();
        for (idx, c) in tail.char_indices() {
            let after = &tail[idx + c.len_utf8()..];
            if c == '\'' {
                if is_inner_apostrophe_continuation(after)
                    || (!opening_single_quote
                        && !after.is_empty()
                        && !after.starts_with(char::is_whitespace))
                    || (after.starts_with('/') && has_later_delimiter_in_url_token(after, '\''))
                {
                    continue;
                }
                end_rel = idx;
                break;
            }
            if c == '’' {
                if is_inner_apostrophe_continuation(after)
                    || (!opening_curly_single_quote
                        && after
                            .chars()
                            .next()
                            .is_some_and(is_url_internal_continuation_char))
                    || (after.starts_with('/') && has_later_delimiter_in_url_token(after, '’'))
                {
                    continue;
                }
                end_rel = idx;
                break;
            }
            if c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\\' | '<' | '>' | '{' | '}' | '，' | '；' | '。' | '：'
                )
                || is_fullwidth_wrapper_char(c)
            {
                end_rel = idx;
                break;
            }
        }
        let mut trimmed_end = end_rel;
        while trimmed_end > 0 {
            let slice = &tail[..trimmed_end];
            let last = slice.chars().next_back().unwrap();
            let should_trim = match last {
                ')' => slice.matches(')').count() > slice.matches('(').count(),
                ']' => slice.matches(']').count() > slice.matches('[').count(),
                ',' | ';' => true,
                _ => false,
            };
            if should_trim {
                trimmed_end -= last.len_utf8();
            } else {
                break;
            }
        }
        let url_slice = &tail[..trimmed_end];
        let masked = transform(url_slice);
        if masked != url_slice {
            out.replace_range(start..start + trimmed_end, &masked);
            cursor = start + masked.len();
        } else {
            cursor = start + trimmed_end.max(1);
        }
    }
    out
}

fn mask_verify_urls_in_prose(text: &str) -> String {
    transform_http_urls_in_prose(text, mask_nonstandard_verify_url_path)
}

/// Apply the unified field-level privacy redaction policy to an [`AuditRecord`].
/// Dedicated path/URL fields (`target_path`, `backup_path`, `files[*].target_path`) are first
/// inspected structurally as standalone URLs or OS local paths via [`redact_url_or_path_field`]
/// (using WHATWG `url::Url` whole-component masking and component-level OS home directory masking),
/// while free-form prose (`note`) uses [`mask_sensitive`].
/// For verification records (`action == "verify-models"` or `app == "verifier"`), arbitrary
/// non-standard endpoint URL path segments are also masked in privacy mode so legacy on-disk
/// records with custom secret/tenant path components never leak.
/// Both `AuditStore::list_with_privacy(true)` and `AuditStore::export_json(true)` MUST route
/// through this single function so preview, table view, and clipboard export never drift.
pub fn redact_audit_record(record: &mut AuditRecord) {
    let is_verifier = record.action == "verify-models" || record.app == "verifier";
    record.target_path = redact_url_or_path_field(&record.target_path);
    record.backup_path = record.backup_path.as_deref().map(redact_url_or_path_field);
    record.note = mask_sensitive(&record.note);
    if is_verifier {
        record.target_path = mask_nonstandard_verify_url_path(&record.target_path);
        record.backup_path = record
            .backup_path
            .as_deref()
            .map(mask_nonstandard_verify_url_path);
        record.note = mask_verify_urls_in_prose(&record.note);
    }
    for file in &mut record.files {
        file.target_path = redact_url_or_path_field(&file.target_path);
    }
}

/// Mask OS home-directory username components in dedicated local path fields (`target_path`,
/// `backup_path`, `files[*].target_path`) by filesystem component boundary (`\` or `/` or EOF),
/// so legal usernames containing commas (`/Users/Doe, Jane/work`), spaces, or curly/straight
/// apostrophes (`C:\Users\O’Connor\AppData`) are always redacted completely.
fn mask_dedicated_local_path_home_segments(input: &str) -> Option<String> {
    if input.contains('\n') || input.contains('\r') || find_next_http_scheme(input).is_some() {
        return None;
    }
    let trimmed = input.trim();
    let looks_like_local_path = trimmed.starts_with('/')
        || trimmed.starts_with('\\')
        || trimmed.starts_with("\\/")
        || (trimmed.len() >= 3
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':'
            && matches!(trimmed.as_bytes()[2], b'\\' | b'/'));
    if !looks_like_local_path {
        return None;
    }
    let mut out = input.to_string();
    let mut changed = false;
    for (prefix, sep) in [
        ("\\\\Users\\\\", '\\'),
        ("\\Users\\", '\\'),
        ("\\/Users\\/", '/'),
        ("\\/home\\/", '/'),
        ("/Users/", '/'),
        ("/home/", '/'),
    ] {
        let mut start = 0usize;
        while let Some(rel) = find_ascii_case_insensitive(&out[start..], prefix) {
            let abs = start + rel + prefix.len();
            let tail = &out[abs..];
            let end_rel = if prefix.starts_with("\\/") {
                tail.find("\\/")
                    .or_else(|| tail.find('/'))
                    .unwrap_or(tail.len())
            } else {
                tail.find(sep).unwrap_or(tail.len())
            };
            let end = abs + end_rel;
            if end > abs && &out[abs..end] != "***" {
                out.replace_range(abs..end, "***");
                start = abs + 3;
                changed = true;
            } else {
                start = end.max(abs);
            }
        }
    }
    changed.then_some(out)
}

/// Redact a dedicated path/URL field (`target_path`, `backup_path`, `files[*].target_path`).
/// Delegates to [`try_redact_standalone_url`] (WHATWG `url::Url` whole-component masking),
/// then applies component-level local OS home-directory masking before falling back to
/// [`mask_sensitive`].
pub fn redact_url_or_path_field(input: &str) -> String {
    if let Some(url_masked) = try_redact_standalone_url(input) {
        return url_masked;
    }
    if let Some(path_masked) = mask_dedicated_local_path_home_segments(input) {
        return mask_sensitive(&path_masked);
    }
    mask_sensitive(input)
}

/// When the entire trimmed string is a single valid HTTP(S) URL (containing no whitespace and no
/// second embedded/list-separated `http(s)://`), mask its authority, query, and fragment
/// structurally via the WHATWG `url::Url` parser so IDN hosts (including single-dot mixed hosts
/// like `https://api.service。客户专域`) and non-ASCII queries (`?token=abc【测试密钥】`) redact
/// identically whether stored in `target_path`, `backup_path`, or a standalone `note`.
fn try_redact_standalone_url(input: &str) -> Option<String> {
    let trimmed = input.trim();
    let scheme_len = starts_with_http_scheme(trimmed)?;
    if trimmed.chars().any(char::is_whitespace)
        || find_next_http_scheme(&trimmed[scheme_len..]).is_some()
    {
        return None;
    }
    let parsed = url::Url::parse(trimmed).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let lead_len = input.len() - input.trim_start().len();
    let trail_start = lead_len + trimmed.len();
    let leading = &input[..lead_len];
    let trailing = &input[trail_start..];
    let scheme_prefix = &trimmed[..scheme_len];
    let after_scheme = &trimmed[scheme_len..];
    let path_part = match after_scheme.find(|c| matches!(c, '/' | '?' | '#')) {
        Some(pos) if after_scheme.as_bytes()[pos] == b'/' => {
            let from_slash = &after_scheme[pos..];
            let raw_path = match from_slash.find(|c| matches!(c, '?' | '#')) {
                Some(qf_pos) => &from_slash[..qf_pos],
                None => from_slash,
            };
            let mut masked_path = raw_path.to_string();
            for (prefix, sep, is_windows) in [
                ("\\\\Users\\\\", '\\', true),
                ("\\Users\\", '\\', true),
                ("\\/Users\\/", '\\', false),
                ("\\/home\\/", '\\', false),
                ("/Users/", '/', false),
                ("/home/", '/', false),
            ] {
                mask_user_path_segments(&mut masked_path, prefix, sep, is_windows);
            }
            // Enforce the exact same credential/token redaction pipeline (`sk-`, `AIza`, `Bearer `,
            // etc.) on preserved URL paths so standalone URLs NEVER bypass secret scrubbing!
            mask_sensitive_query_and_bearer_tokens(&mut masked_path);
            masked_path
        }
        _ => String::new(),
    };
    let suffix = if parsed.query().is_some() {
        "?***"
    } else if parsed.fragment().is_some() {
        "#***"
    } else {
        ""
    };
    Some(format!(
        "{leading}{scheme_prefix}***{path_part}{suffix}{trailing}"
    ))
}

fn find_ascii_case_insensitive(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || n.len() > h.len() {
        return None;
    }
    for idx in 0..=(h.len() - n.len()) {
        if h[idx..idx + n.len()]
            .iter()
            .zip(n.iter())
            .all(|(a, b)| a.eq_ignore_ascii_case(b))
        {
            return Some(idx);
        }
    }
    None
}

fn is_preceded_by_quote(text: &str, prefix_start: usize, is_windows: bool, quote: char) -> bool {
    let before = &text[..prefix_start];
    if is_windows {
        let mut chars = before.chars().rev();
        if chars.next() == Some(':') && chars.next().is_some_and(|c| c.is_ascii_alphabetic()) {
            return chars.next() == Some(quote);
        }
    }
    before.ends_with(quote)
}

fn is_hard_path_segment_boundary(c: char) -> bool {
    matches!(
        c,
        '\\' | '/'
            | ':'
            | '"'
            | '*'
            | '?'
            | '<'
            | '>'
            | '|'
            | '\r'
            | '\n'
            | '\t'
            | ';'
            | ','
            | '，'
            | '；'
            | '。'
            | '：'
    ) || is_fullwidth_wrapper_char(c)
}

/// East Asian scripts (Han / Kana / Hangul / Bopomofo) where `'` and `’` never act as
/// word-internal apostrophes and prose follows closing quotation marks without intervening spaces.
fn is_cjk_script_char(c: char) -> bool {
    matches!(
        c as u32,
        0x1100..=0x11FF
        | 0x3040..=0x30FF
        | 0x3100..=0x312F
        | 0x3130..=0x318F
        | 0x31A0..=0x31FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA960..=0xA97F
        | 0xAC00..=0xD7FF
        | 0xF900..=0xFAFF
        | 0xFF65..=0xFFDC
        | 0x20000..=0x3FFFF
    )
}

/// True for Unicode letters/digits that can continue a word across an internal apostrophe
/// (`d’été`, `d’hiver`, `O'Connor`, `p'w`), excluding CJK scripts so closing quotes directly
/// followed by CJK prose (`地址‘https://test.example。示例租户’已停用。`) still close cleanly.
fn is_apostrophe_word_char(c: char) -> bool {
    c.is_alphanumeric() && !is_cjk_script_char(c)
}

/// True when `s` starts with an RFC 3986 percent-encoded byte (`%HH`, e.g. `encodeURIComponent("d'été")`
/// -> `d'%C3%A9t%C3%A9`).
fn starts_with_percent_encoded_byte(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3 && b[0] == b'%' && b[1].is_ascii_hexdigit() && b[2].is_ascii_hexdigit()
}

/// True when an apostrophe (`'` or `’`) inside a URL/value continues the value rather than closing
/// an outer quotation mark: followed by a non-CJK letter/digit (`d'été`, `d’été`, `d'hiver`, `p'w`)
/// or an RFC 3986 percent-encoded byte (`d'%C3%A9t%C3%A9`, `d’%C3%A9t%C3%A9`).
fn is_inner_apostrophe_continuation(after: &str) -> bool {
    starts_with_percent_encoded_byte(after)
        || after.chars().next().is_some_and(is_apostrophe_word_char)
}

/// True when another matching delimiter `close_c` appears later in the same non-whitespace URL
/// token before any hard query stop or subsequent `http(s)://` URL.
fn has_later_delimiter_in_url_token(after: &str, close_c: char) -> bool {
    for (idx, c) in after.char_indices() {
        if is_query_hard_stop(c) || starts_with_http_scheme(&after[idx..]).is_some() {
            return false;
        }
        if c == close_c {
            return true;
        }
    }
    false
}

fn is_url_internal_continuation_char(c: char) -> bool {
    matches!(
        c,
        '@' | '&' | '=' | '/' | '_' | '~' | '+' | '$' | '*' | '-' | '?' | '#' | '.'
    )
}

fn find_closing_single_quote_end(tail: &str) -> Option<usize> {
    let mut iter = tail.char_indices().peekable();
    while let Some((idx, c)) = iter.next() {
        if is_hard_path_segment_boundary(c) {
            return None;
        }
        if c == '\'' {
            let is_inner_apostrophe = iter
                .peek()
                .is_some_and(|(_, next_c)| is_apostrophe_word_char(*next_c));
            if !is_inner_apostrophe {
                return (idx > 0).then_some(idx);
            }
        }
    }
    None
}

/// Check whether `before_colon` ends with `<whitespace>http` or `<whitespace>https`
/// (case-insensitive) using byte-level ASCII suffix checks so multibyte whitespace such as
/// full-width space `U+3000` can NEVER panic on UTF-8 char-boundary slicing.
fn find_url_prefix_end_before_colon(before_colon: &str) -> Option<usize> {
    let bytes = before_colon.as_bytes();
    let scheme_len = if bytes.len() >= 5 && bytes[bytes.len() - 5..].eq_ignore_ascii_case(b"https")
    {
        5
    } else if bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b"http") {
        4
    } else {
        return None;
    };
    let before_scheme = &before_colon[..bytes.len() - scheme_len];
    if before_scheme.ends_with(char::is_whitespace) {
        let trimmed = before_scheme.trim_end();
        if !trimmed.is_empty() {
            return Some(trimmed.len());
        }
    }
    None
}

fn is_prose_inner_apostrophe(c: char, after: &str) -> bool {
    matches!(c, '\'' | '’') && after.chars().next().is_some_and(is_apostrophe_word_char)
}

fn comma_continues_path_component(after_comma: &str, sep: char) -> bool {
    let mut saw_content = false;
    let mut prev_ws = false;
    for (idx, c) in after_comma.char_indices() {
        if c == sep {
            // If immediately preceded by whitespace (e.g. `/Users/alice, /Users/bob`), it starts a
            // separate path rather than terminating the same username component.
            return saw_content && !prev_ws;
        }
        if matches!(
            c,
            '\r' | '\n' | '\t' | '"' | '\'' | ';' | '，' | '；' | '。' | '：'
        ) || is_fullwidth_wrapper_char(c)
            || starts_with_http_scheme(&after_comma[idx..]).is_some()
        {
            return false;
        }
        if c == ':' && after_comma[idx..].starts_with(":\\") {
            return false;
        }
        if !c.is_whitespace() {
            saw_content = true;
            prev_ws = false;
        } else {
            prev_ws = true;
        }
    }
    false
}

fn mask_user_path_segments(out: &mut String, prefix: &str, sep: char, is_windows: bool) {
    let mut start = 0usize;
    while let Some(rel) = find_ascii_case_insensitive(&out[start..], prefix) {
        let prefix_start = start + rel;
        let abs = prefix_start + prefix.len();
        let tail = &out[abs..];
        let double_quoted_start = is_preceded_by_quote(out, prefix_start, is_windows, '"');
        let single_quoted_start = is_preceded_by_quote(out, prefix_start, is_windows, '\'');

        let mut hard_stop: Option<(usize, char)> = None;
        for (idx, c) in tail.char_indices() {
            let after = &tail[idx + c.len_utf8()..];
            if is_prose_inner_apostrophe(c, after) {
                continue;
            }
            if c == ',' && comma_continues_path_component(after, sep) {
                continue;
            }
            if is_hard_path_segment_boundary(c) {
                hard_stop = Some((idx, c));
                break;
            }
        }

        let single_quote_end = if single_quoted_start {
            find_closing_single_quote_end(tail)
        } else {
            None
        };

        let end = match hard_stop {
            Some((idx, c)) if c == sep && idx > 0 => abs + idx,
            Some((idx, '"')) if double_quoted_start && idx > 0 => abs + idx,
            _ if single_quote_end.is_some() => abs + single_quote_end.unwrap(),
            None if !tail.is_empty() && !tail.contains('\'') && !tail.contains('’') => {
                abs + tail.len()
            }
            None if !tail.is_empty() && !single_quoted_start => {
                let mut end_rel = tail.len();
                for (idx, c) in tail.char_indices() {
                    let after = &tail[idx + c.len_utf8()..];
                    if matches!(c, '\'' | '’') && !is_prose_inner_apostrophe(c, after) {
                        end_rel = idx;
                        break;
                    }
                }
                abs + end_rel
            }
            Some((idx, c))
                if idx > 0
                    && !single_quoted_start
                    && (matches!(
                        c,
                        '\r' | '\n' | '\t' | ',' | ';' | '，' | '；' | '。' | '：'
                    ) || (c == ':'
                        && !matches!(
                            tail[idx + c.len_utf8()..].chars().next(),
                            Some('\\' | '/')
                        ))) =>
            {
                let mut end_rel = idx;
                for (ci, ch) in tail[..idx].char_indices() {
                    let after = &tail[ci + ch.len_utf8()..idx];
                    if matches!(ch, '\'' | '’') && !is_prose_inner_apostrophe(ch, after) {
                        end_rel = ci;
                        break;
                    }
                }
                abs + end_rel
            }
            Some((idx, ':'))
                if idx > 0
                    && !single_quoted_start
                    && tail[idx..].starts_with("://")
                    && find_url_prefix_end_before_colon(&tail[..idx]).is_some() =>
            {
                let user_end = find_url_prefix_end_before_colon(&tail[..idx]).unwrap_or(0);
                let user_slice = &tail[..user_end];
                let mut end_rel = user_slice.len();
                for (ci, ch) in user_slice.char_indices() {
                    let after = &user_slice[ci + ch.len_utf8()..];
                    if matches!(ch, '\'' | '’') && !is_prose_inner_apostrophe(ch, after) {
                        end_rel = ci;
                        break;
                    }
                }
                abs + end_rel
            }
            _ => {
                let mut end_rel = tail.len();
                for (idx, c) in tail.char_indices() {
                    let after = &tail[idx + c.len_utf8()..];
                    let is_inner_apostrophe = is_prose_inner_apostrophe(c, after);
                    if c.is_whitespace()
                        || (!is_inner_apostrophe && is_hard_path_segment_boundary(c))
                        || matches!(c, ')' | ']' | '}')
                        || (matches!(c, '\'' | '’') && !is_inner_apostrophe)
                    {
                        end_rel = idx;
                        break;
                    }
                }
                abs + end_rel
            }
        };

        if end > abs && &out[abs..end] != "***" {
            out.replace_range(abs..end, "***");
            start = abs + 3;
        } else {
            start = end.max(abs);
        }
    }
}

const WRAPPER_PAIRS: [(char, char); 13] = [
    ('(', ')'),
    ('[', ']'),
    ('{', '}'),
    ('<', '>'),
    ('（', '）'),
    ('【', '】'),
    ('《', '》'),
    ('「', '」'),
    ('『', '』'),
    ('〔', '〕'),
    ('〈', '〉'),
    ('“', '”'),
    ('‘', '’'),
];
const WRAPPER_COUNT: usize = WRAPPER_PAIRS.len();
/// Wrapper indices (`{}`, `<>`, fullwidth brackets, and CJK/typographic curly quotes `“”`/`‘’`)
/// whose outer unclosed opening before the URL/token automatically stops redaction once inner
/// balanced depth returns to 0.
const OUTER_AUTO_CLOSE_START: usize = 2;
const FULLWIDTH_WRAPPER_START: usize = 4;

fn wrapper_open_index(c: char) -> Option<usize> {
    WRAPPER_PAIRS.iter().position(|&(open, _)| open == c)
}

fn wrapper_close_index(c: char) -> Option<usize> {
    WRAPPER_PAIRS.iter().position(|&(_, close)| close == c)
}

fn is_fullwidth_wrapper_char(c: char) -> bool {
    wrapper_open_index(c).is_some_and(|idx| idx >= FULLWIDTH_WRAPPER_START)
        || wrapper_close_index(c).is_some_and(|idx| idx >= FULLWIDTH_WRAPPER_START)
}

fn compute_outer_unclosed(prefix: &str) -> [bool; WRAPPER_COUNT] {
    let seg = prefix
        .rfind(|c| matches!(c, '\n' | '\r' | '"'))
        .map(|i| &prefix[i + 1..])
        .unwrap_or(prefix);
    let mut counts = [0usize; WRAPPER_COUNT];
    for (idx, c) in seg.char_indices() {
        if let Some(w_idx) = wrapper_open_index(c) {
            counts[w_idx] += 1;
        } else if let Some(w_idx) = wrapper_close_index(c) {
            if c == '’' && is_inner_apostrophe_continuation(&seg[idx + c.len_utf8()..]) {
                continue;
            }
            counts[w_idx] = counts[w_idx].saturating_sub(1);
        }
    }
    counts.map(|n| n > 0)
}

/// Hard URL/token boundary characters outside `?query`/`#fragment` and credential values.
fn is_hard_url_stop(c: char) -> bool {
    c.is_whitespace()
        || matches!(c, '"' | '\\' | '<' | '>' | '{' | '}' | '，' | '；' | '：')
        || is_fullwidth_wrapper_char(c)
}

/// Unconditional hard boundary characters INSIDE `?query`/`#fragment`, `userinfo@host`, and
/// sensitive token values (`?token=...`, `Bearer ...`). All 9 paired wrappers (`()`, `[]`, `{}`,
/// `<>`, `（）`, `【】`, `《》`, `「」`, `『』`) are tracked by balanced inner depth + unclosed
/// outer wrapper prefix so nested tokens like `?token=abc【x{内部密钥}，】尾部密钥` redact in full
/// while outer wrappers (`（目标：https://...），已拦截`, `{url: https://...}`) stop cleanly.
fn is_query_hard_stop(c: char) -> bool {
    c.is_whitespace() || matches!(c, '"' | '\\')
}

fn is_fullwidth_value_punct(c: char) -> bool {
    matches!(c, '，' | '；' | '：')
}

/// UTS #46 / WHATWG URL IDNA domain label separators (`。` U+3002, `．` U+FF0E, `｡` U+FF61).
fn is_idna_dot(c: char) -> bool {
    matches!(c, '。' | '．' | '｡')
}

fn is_url_ascii_continuation(c: char) -> bool {
    c.is_ascii_graphic() && !matches!(c, '"' | '\\' | '<' | '>' | '{' | '}')
}

/// True when an IDNA dot (`。`, `．`, `｡`) behaves as Chinese sentence punctuation rather than
/// continuing a domain label, password, or token value (including multi-label mixed IDN hosts
/// such as `api.service。客户专域。中国/v1` and `api.service。客户专域。中国`).
fn is_idna_dot_sentence_stop(
    rest_after_dot: &str,
    allow_amp_hash_as_continuation: bool,
    in_authority: bool,
) -> bool {
    let mut iter = rest_after_dot.char_indices().peekable();
    while let Some((idx, c)) = iter.next() {
        if is_hard_url_stop(c) {
            return true;
        }
        if is_idna_dot(c) {
            if in_authority {
                // Another IDNA dot followed immediately by a non-stop label char
                // (e.g. `api.service。客户专域。中国` or `api.service。客户专域。中国/v1`)
                // indicates a multi-label IDN host rather than a single Chinese sentence!
                if let Some(&(_, next_c)) = iter.peek() {
                    if !is_hard_url_stop(next_c)
                        && !is_idna_dot(next_c)
                        && !is_host_terminator(next_c)
                        && !matches!(next_c, '/' | '?' | '#')
                    {
                        return false;
                    }
                }
                continue;
            }
            return true;
        }
        if (c == ',' || c == ';')
            && starts_with_http_scheme(&rest_after_dot[idx + c.len_utf8()..]).is_some()
        {
            return true;
        }
        if c == '&' || c == '#' {
            return !allow_amp_hash_as_continuation;
        }
        if is_url_ascii_continuation(c) {
            return false;
        }
    }
    true
}

/// True if an `@` appears before any hard query/wrapper stop, `/`, `?`, `#`, or list-separated
/// next URL, indicating the current position is still inside HTTP(S) `userinfo`
/// (e.g. `user:pass。中文@host`, `user:pass，密码@host`, `user:pass【密码】@host`).
fn has_at_sign_in_authority_ahead(rest: &str) -> bool {
    for (idx, c) in rest.char_indices() {
        if c == '@' {
            return true;
        }
        if matches!(c, '/' | '?' | '#') || is_query_hard_stop(c) {
            return false;
        }
        if (c == ',' || c == ';') && starts_with_http_scheme(&rest[idx + c.len_utf8()..]).is_some()
        {
            return false;
        }
    }
    false
}

fn starts_with_http_scheme(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    if b.len() >= 8 && b[..8].eq_ignore_ascii_case(b"https://") {
        Some(8)
    } else if b.len() >= 7 && b[..7].eq_ignore_ascii_case(b"http://") {
        Some(7)
    } else {
        None
    }
}

fn find_next_http_scheme(s: &str) -> Option<(usize, usize)> {
    let bytes = s.as_bytes();
    for idx in 0..bytes.len() {
        if (bytes[idx] == b'h' || bytes[idx] == b'H') && bytes.len() - idx >= 7 {
            if bytes.len() - idx >= 8 && bytes[idx..idx + 8].eq_ignore_ascii_case(b"https://") {
                return Some((idx, 8));
            }
            if bytes[idx..idx + 7].eq_ignore_ascii_case(b"http://") {
                return Some((idx, 7));
            }
        }
    }
    None
}

/// True ONLY when the punctuation character is followed by a chain of closing wrappers/delimiters
/// ending at EOF, whitespace/hard stop, an outer unclosed fullwidth wrapper, a sentence-ending
/// `。` (outside query/credential values), or the next `http(s)://` URL.
/// Prevents `,'FICTITIOUS_SUFFIX`, `,)FICTITIOUS_SUFFIX`, `,'。测试密钥`, or `】测试密钥` from
/// prematurely truncating redaction while preserving `'https://...', retry`, `(https://...), next`,
/// `（目标：https://...），已拦截`, and comma-separated URL lists.
fn is_trailing_boundary_after_punct(
    rest_after_punct: &str,
    opening_single_quote: bool,
    in_query_or_value: bool,
    outer_unclosed: &[bool; WRAPPER_COUNT],
    depths: &[usize; WRAPPER_COUNT],
) -> bool {
    // While inside ANY unclosed inner wrapper (e.g. `【x{内部密钥}，】尾部密钥` or `(a,)xyz`),
    // punctuation can NEVER terminate the query/token before that inner wrapper closes!
    if in_query_or_value && depths.iter().any(|&n| n > 0) {
        return false;
    }
    let mut s = rest_after_punct;
    loop {
        if s.is_empty() || starts_with_http_scheme(s).is_some() {
            return true;
        }
        let Some(c) = s.chars().next() else {
            return true;
        };
        if in_query_or_value {
            if is_query_hard_stop(c) {
                return true;
            }
        } else if is_hard_url_stop(c) {
            return true;
        }
        let next = &s[c.len_utf8()..];
        if is_idna_dot(c) {
            if in_query_or_value {
                // Inside query/fragment or sensitive values, `。` only ends redaction if strictly
                // trailing (followed only by closing wrappers / whitespace / EOF), NEVER if
                // followed by CJK or other credential text like `,'。测试密钥`.
                s = next;
                continue;
            }
            return is_idna_dot_sentence_stop(next, false, false);
        }
        if in_query_or_value && is_fullwidth_value_punct(c) {
            s = next;
            continue;
        }
        if let Some(close_idx) = wrapper_close_index(c) {
            if c == '’' && is_inner_apostrophe_continuation(next) {
                return false;
            }
            if close_idx >= OUTER_AUTO_CLOSE_START {
                if in_query_or_value && outer_unclosed[close_idx] {
                    return true;
                }
                s = next;
                continue;
            }
        }
        match c {
            '\'' => {
                if !opening_single_quote {
                    return false;
                }
                s = next;
            }
            ')' | ']' | ',' | ';' => {
                s = next;
            }
            _ => return false,
        }
    }
}

fn is_host_terminator(c: char) -> bool {
    matches!(c, ',' | ';' | '(' | ')' | ']' | '\'')
}

fn find_sensitive_value_end(
    tail: &str,
    stop_at_amp_or_hash: bool,
    opening_single_quote: bool,
    outer_unclosed: &[bool; WRAPPER_COUNT],
) -> usize {
    let mut depths = [0usize; WRAPPER_COUNT];
    for (idx, c) in tail.char_indices() {
        if is_query_hard_stop(c) {
            return idx;
        }
        if stop_at_amp_or_hash && (c == '&' || c == '#') {
            return idx;
        }
        let after = &tail[idx + c.len_utf8()..];
        if is_idna_dot(c) || is_fullwidth_value_punct(c) {
            // Fail closed inside sensitive query/Bearer values: `。`/`．`/`｡` and fullwidth
            // `，`/`；`/`：` ONLY end the value when outside all inner wrappers AND strictly
            // trailing before EOF, whitespace, closing outer wrappers, or the next URL.
            if is_trailing_boundary_after_punct(
                after,
                opening_single_quote,
                true,
                outer_unclosed,
                &depths,
            ) {
                return idx;
            }
            continue;
        }
        if let Some(open_idx) = wrapper_open_index(c) {
            depths[open_idx] += 1;
            continue;
        }
        if let Some(close_idx) = wrapper_close_index(c) {
            if c == '’' && is_inner_apostrophe_continuation(after) {
                continue;
            }
            if depths[close_idx] > 0 {
                depths[close_idx] -= 1;
                continue;
            }
            if (close_idx >= OUTER_AUTO_CLOSE_START && outer_unclosed[close_idx])
                || is_trailing_boundary_after_punct(
                    after,
                    opening_single_quote,
                    true,
                    outer_unclosed,
                    &depths,
                )
            {
                return idx;
            }
            continue;
        }
        match c {
            '\'' => {
                if opening_single_quote
                    && is_trailing_boundary_after_punct(
                        after,
                        opening_single_quote,
                        true,
                        outer_unclosed,
                        &depths,
                    )
                {
                    return idx;
                }
            }
            ',' | ';' => {
                if is_trailing_boundary_after_punct(
                    after,
                    opening_single_quote,
                    true,
                    outer_unclosed,
                    &depths,
                ) {
                    return idx;
                }
            }
            _ => {}
        }
    }
    tail.len()
}

/// If the URL starting at `scheme_start` is directly enclosed by an explicit opening delimiter
/// (`"..."`, `\"...\"`, `'...'`, `` `...` ``, or any of the 9 paired wrappers `(...)`, `[...]`,
/// `{...}`, `<...>`, `（...）`, `【...】`, `《...》`, `「...」`, `『...』`), find its matching
/// closing delimiter and structurally redact the enclosed URL via WHATWG `try_redact_standalone_url`.
fn try_redact_delimited_url(text: &str, scheme_start: usize) -> Option<(usize, String)> {
    let prefix = &text[..scheme_start];
    let rest = &text[scheme_start..];
    if let Some(before_q) = prefix.strip_suffix('"') {
        let bs_count = before_q.bytes().rev().take_while(|&b| b == b'\\').count();
        if bs_count % 2 == 1 {
            for (idx, c) in rest.char_indices() {
                if c.is_whitespace() {
                    break;
                }
                if c == '\\' {
                    if rest[idx + 1..].starts_with('"') {
                        return try_redact_standalone_url(&rest[..idx]).map(|m| (idx, m));
                    }
                    break;
                }
            }
            return None;
        }
    }
    let open_ch = prefix.chars().next_back()?;
    if open_ch == '"' || open_ch == '`' {
        for (idx, c) in rest.char_indices() {
            if c.is_whitespace() || c == '\\' {
                break;
            }
            if c == open_ch {
                return try_redact_standalone_url(&rest[..idx]).map(|m| (idx, m));
            }
        }
        return None;
    }
    if open_ch == '\'' {
        let before_quote = &prefix[..prefix.len() - 1];
        if before_quote
            .chars()
            .next_back()
            .is_some_and(is_apostrophe_word_char)
        {
            return None;
        }
        for (idx, c) in rest.char_indices() {
            if c.is_whitespace() || c == '\\' {
                break;
            }
            if c == '\'' {
                let after = &rest[idx + 1..];
                // Treat `'` followed by a non-CJK letter/digit (`d'été`, `p'w`), percent-encoded
                // byte (`d'%C3%A9t%C3%A9` from `encodeURIComponent`), or a URL-internal char
                // preceding a later closing `'` in the same URL token as an inner apostrophe,
                // while CJK prose (`地址'https://...'已停用`) and prose delimiters close cleanly.
                let is_inner = is_inner_apostrophe_continuation(after)
                    || (after
                        .chars()
                        .next()
                        .is_some_and(is_url_internal_continuation_char)
                        && has_later_delimiter_in_url_token(after, '\''));
                if !is_inner {
                    let candidate = &rest[..idx];
                    if let Some(m) = try_redact_standalone_url(candidate) {
                        return Some((idx, m));
                    }
                }
            }
        }
        return None;
    }
    if let Some(open_idx) = wrapper_open_index(open_ch) {
        let (open_c, close_c) = WRAPPER_PAIRS[open_idx];
        let mut depth = 0usize;
        for (idx, c) in rest.char_indices() {
            if is_query_hard_stop(c) {
                break;
            }
            if c == open_c {
                depth += 1;
            } else if c == close_c {
                if close_c == '’' {
                    let after = &rest[idx + c.len_utf8()..];
                    let is_inner = is_inner_apostrophe_continuation(after)
                        || (after
                            .chars()
                            .next()
                            .is_some_and(is_url_internal_continuation_char)
                            && has_later_delimiter_in_url_token(after, '’'));
                    if is_inner {
                        continue;
                    }
                }
                if depth > 0 {
                    depth -= 1;
                } else {
                    let candidate = &rest[..idx];
                    if let Some(m) = try_redact_standalone_url(candidate) {
                        return Some((idx, m));
                    }
                    if close_c != '’' {
                        return None;
                    }
                }
            }
        }
    }
    None
}

fn mask_token_prefix(out: &mut String, prefix: &str, min_tail_len: usize) {
    let mut start = 0usize;
    while let Some(rel) = out[start..].find(prefix) {
        let abs = start + rel;
        let prev_is_ident = abs > 0
            && out[..abs]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
        let tail_start = abs + prefix.len();
        let tail_len = out[tail_start..]
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(out.len() - tail_start);
        if !prev_is_ident && tail_len >= min_tail_len {
            out.replace_range(abs..tail_start + tail_len, "***");
            start = abs + 3;
        } else {
            start = tail_start;
        }
    }
}

fn mask_sensitive_query_and_bearer_tokens(out: &mut String) {
    let mut start = 0usize;
    while let Some(rel) = find_ascii_case_insensitive(&out[start..], "bearer ") {
        let token_start = start + rel;
        let mut abs = token_start + "bearer ".len();
        let opening_sq = out[..token_start].ends_with('\'');
        let outer_unclosed = compute_outer_unclosed(&out[..token_start]);
        while out[abs..].starts_with(' ') || out[abs..].starts_with('\t') {
            abs += 1;
        }
        let end = abs + find_sensitive_value_end(&out[abs..], false, opening_sq, &outer_unclosed);
        if end > abs {
            out.replace_range(abs..end, "***");
            start = abs + 3;
        } else {
            start = abs;
        }
    }

    for param in [
        "access_token=",
        "api_key=",
        "apikey=",
        "password=",
        "signature=",
        "secret=",
        "token=",
        "auth=",
        "key=",
        "sig=",
    ] {
        let mut start = 0usize;
        while let Some(rel) = find_ascii_case_insensitive(&out[start..], param) {
            let abs = start + rel;
            let preceded_by_sep = abs > 0 && matches!(out.as_bytes()[abs - 1], b'?' | b'&' | b'#');
            let val_start = abs + param.len();
            if preceded_by_sep {
                let opening_sq = abs >= 2 && out.as_bytes()[abs - 2] == b'\'';
                let outer_unclosed = compute_outer_unclosed(&out[..abs - 1]);
                let end = val_start
                    + find_sensitive_value_end(
                        &out[val_start..],
                        true,
                        opening_sq,
                        &outer_unclosed,
                    );
                if end > val_start {
                    out.replace_range(val_start..end, "***");
                    start = val_start + 3;
                    continue;
                }
            }
            start = val_start;
        }
    }

    mask_token_prefix(out, "sk-", 6);
    mask_token_prefix(out, "AIza", 8);
}

/// Redact local user home directory segments (both plain `\Users\` and JSON-escaped
/// `\\Users\\`), HTTP(S) authorities (including full RFC 3986 userinfo with `'`, `,`, `;`, `()`,
/// and UTS #46 IDNA dots `。`/`．`/`｡`), nested proxy-path URLs (`https://a/v1/https://b/v1`),
/// URL query/fragment credentials (`?token=abc,'SUFFIX`, `?token=abc。SUFFIX`,
/// `?token=abc【测试密钥】`, `#...`), and echoed API keys for livestream-safe display and export.
pub fn mask_sensitive(input: &str) -> String {
    if let Some(standalone) = try_redact_standalone_url(input) {
        return standalone;
    }
    let mut out = input.to_string();
    for (prefix, sep, is_windows) in [
        ("\\\\Users\\\\", '\\', true),
        ("\\Users\\", '\\', true),
        ("\\/Users\\/", '\\', false),
        ("\\/home\\/", '\\', false),
        ("/Users/", '/', false),
        ("/home/", '/', false),
    ] {
        mask_user_path_segments(&mut out, prefix, sep, is_windows);
    }

    let mut start = 0usize;
    while let Some((rel, scheme_len)) = find_next_http_scheme(&out[start..]) {
        let scheme_start = start + rel;
        if let Some((close_rel, masked)) = try_redact_delimited_url(&out, scheme_start) {
            out.replace_range(scheme_start..scheme_start + close_rel, &masked);
            start = scheme_start + masked.len();
            continue;
        }
        let opening_sq = out[..scheme_start].ends_with('\'');
        let outer_unclosed = compute_outer_unclosed(&out[..scheme_start]);
        let abs = scheme_start + scheme_len;
        let rest = &out[abs..];

        // Step 1: Bound authority candidate before `/`, `?`, `#`, hard stops, sentence-ending `。`
        // (preserving bare & mixed IDN domains like `https://api。客户专域。中国` and
        // `https://api.service。客户专域。中国/v1` and `userinfo@host` while keeping Chinese prose
        // stops after ASCII FQDNs like `https://api.example.com。请重试`), or `,http(s)://`.
        let mut auth_limit = rest.len();
        let mut saw_ascii_dot = false;
        let mut saw_idna_dot = false;
        for (idx, c) in rest.char_indices() {
            if matches!(c, '/' | '?' | '#') || is_query_hard_stop(c) {
                auth_limit = idx;
                break;
            }
            let after = &rest[idx + c.len_utf8()..];
            if is_fullwidth_value_punct(c)
                || is_fullwidth_wrapper_char(c)
                || matches!(c, '{' | '}' | '<' | '>')
            {
                if !has_at_sign_in_authority_ahead(after) {
                    auth_limit = idx;
                    break;
                }
                continue;
            }
            if c == '.' {
                saw_ascii_dot = true;
                continue;
            }
            if is_idna_dot(c) {
                if has_at_sign_in_authority_ahead(after) {
                    continue;
                }
                if is_trailing_boundary_after_punct(
                    after,
                    opening_sq,
                    false,
                    &outer_unclosed,
                    &[0usize; WRAPPER_COUNT],
                ) {
                    auth_limit = idx;
                    break;
                }
                if !saw_ascii_dot || saw_idna_dot || !is_idna_dot_sentence_stop(after, true, true) {
                    saw_idna_dot = true;
                    continue;
                }
                auth_limit = idx;
                break;
            }
            if (c == ',' || c == ';') && starts_with_http_scheme(after).is_some() {
                auth_limit = idx;
                break;
            }
        }
        let cand = &rest[..auth_limit];
        let auth_rel_end = if let Some(at_pos) = cand.rfind('@') {
            let after_at = &cand[at_pos + 1..];
            let ipv6_skip = if after_at.starts_with('[') {
                after_at.find(']').map(|p| p + 1).unwrap_or(0)
            } else {
                0
            };
            after_at[ipv6_skip..]
                .find(is_host_terminator)
                .map(|o| at_pos + 1 + ipv6_skip + o)
                .unwrap_or(auth_limit)
        } else {
            let ipv6_skip = if cand.starts_with('[') {
                cand.find(']').map(|p| p + 1).unwrap_or(0)
            } else {
                0
            };
            cand[ipv6_skip..]
                .find(is_host_terminator)
                .map(|o| ipv6_skip + o)
                .unwrap_or(auth_limit)
        };
        let auth_end = abs + auth_rel_end;
        let after_auth = if auth_end > abs {
            out.replace_range(abs..auth_end, "***");
            abs + 3
        } else {
            abs
        };

        // Step 2: Scan path + `?query` / `#fragment` with RFC 3986, IDNA, and balanced wrapper
        // awareness, stopping before any nested `http(s)://` embedded in the path.
        let tail = &out[after_auth..];
        let mut first_qf: Option<usize> = None;
        let mut depths = [0usize; WRAPPER_COUNT];
        let mut rel_end = tail.len();
        for (idx, c) in tail.char_indices() {
            let in_qf = first_qf.is_some();
            if !in_qf && starts_with_http_scheme(&tail[idx..]).is_some() {
                rel_end = idx;
                break;
            }
            if in_qf {
                if is_query_hard_stop(c) {
                    rel_end = idx;
                    break;
                }
            } else if is_hard_url_stop(c) {
                rel_end = idx;
                break;
            }
            let after = &tail[idx + c.len_utf8()..];
            if is_idna_dot(c) {
                let is_stop = if in_qf {
                    // Fail closed inside URL `?query`/`#fragment`: redact pure-CJK credential
                    // tails (e.g. `?token=abc。测试密钥` at EOF or before whitespace) completely!
                    is_trailing_boundary_after_punct(
                        after,
                        opening_sq,
                        true,
                        &outer_unclosed,
                        &depths,
                    )
                } else {
                    is_idna_dot_sentence_stop(after, false, false)
                };
                if is_stop {
                    rel_end = idx;
                    break;
                }
                continue;
            }
            if in_qf && is_fullwidth_value_punct(c) {
                if is_trailing_boundary_after_punct(
                    after,
                    opening_sq,
                    true,
                    &outer_unclosed,
                    &depths,
                ) {
                    rel_end = idx;
                    break;
                }
                continue;
            }
            if !in_qf && (c == '?' || c == '#') {
                first_qf = Some(idx);
                continue;
            }
            if let Some(open_idx) = wrapper_open_index(c) {
                depths[open_idx] += 1;
                continue;
            }
            if let Some(close_idx) = wrapper_close_index(c) {
                if c == '’' && is_inner_apostrophe_continuation(after) {
                    continue;
                }
                if depths[close_idx] > 0 {
                    depths[close_idx] -= 1;
                    continue;
                }
                if (in_qf && close_idx >= OUTER_AUTO_CLOSE_START && outer_unclosed[close_idx])
                    || is_trailing_boundary_after_punct(
                        after,
                        opening_sq,
                        in_qf,
                        &outer_unclosed,
                        &depths,
                    )
                {
                    rel_end = idx;
                    break;
                }
                continue;
            }
            match c {
                '\'' => {
                    if opening_sq
                        && is_trailing_boundary_after_punct(
                            after,
                            opening_sq,
                            in_qf,
                            &outer_unclosed,
                            &depths,
                        )
                    {
                        rel_end = idx;
                        break;
                    }
                }
                ',' | ';' => {
                    if is_trailing_boundary_after_punct(
                        after,
                        opening_sq,
                        in_qf,
                        &outer_unclosed,
                        &depths,
                    ) {
                        rel_end = idx;
                        break;
                    }
                }
                _ => {}
            }
        }
        let url_tail_end = after_auth + rel_end;
        if let Some(qf_rel) = first_qf {
            let qf_abs = after_auth + qf_rel + 1;
            if url_tail_end > qf_abs {
                out.replace_range(qf_abs..url_tail_end, "***");
                start = qf_abs + 3;
            } else {
                start = qf_abs;
            }
        } else {
            start = url_tail_end;
        }
    }
    mask_sensitive_query_and_bearer_tokens(&mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct GoldenFixture {
        cases: Vec<GoldenCase>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct GoldenCase {
        id: String,
        input: String,
        expected_rust: String,
        forbidden: Vec<String>,
        #[serde(default)]
        must_contain: Vec<String>,
    }

    #[test]
    fn shared_cross_language_golden_privacy_fixture_passes_in_rust() {
        let fixture_json = include_str!("../../../tests/fixtures/privacy_redaction_cases.json");
        let fixture: GoldenFixture =
            serde_json::from_str(fixture_json).expect("parse shared golden privacy fixture");
        assert!(
            fixture.cases.len() >= 15,
            "golden privacy fixture must contain comprehensive cases"
        );
        for case in &fixture.cases {
            let actual = mask_sensitive(&case.input);
            assert_eq!(
                actual, case.expected_rust,
                "golden case '{}' mismatch for input={}",
                case.id, case.input
            );
            for leak in &case.forbidden {
                assert!(
                    !actual.contains(leak),
                    "golden case '{}' leaked '{}' in output={}",
                    case.id,
                    leak,
                    actual
                );
            }
            for req in &case.must_contain {
                assert!(
                    actual.contains(req),
                    "golden case '{}' missing required substring '{}' in output={}",
                    case.id,
                    req,
                    actual
                );
            }
        }
    }

    #[test]
    fn redact_url_or_path_field_structurally_masks_full_idn_hosts_and_non_ascii_queries() {
        let masked_mixed = redact_url_or_path_field(
            "https://api.service。客户专域。中国/v1?token=abc【测试密钥】",
        );
        assert_eq!(masked_mixed, "https://***/v1?***");
        let masked_single_idna = redact_url_or_path_field("https://api.example.com。秘密域");
        assert_eq!(masked_single_idna, "https://***");
        let masked_path_secret = redact_url_or_path_field(
            "https://api.example.com/v1/sk-testsecret123456/AIzaSyFakeSecret999",
        );
        assert_eq!(masked_path_secret, "https://***/v1/***/***");
        assert!(!masked_path_secret.contains("sk-testsecret123456"));
        assert!(!masked_path_secret.contains("AIzaSyFakeSecret999"));
        let masked_local =
            redact_url_or_path_field(r"C:\Users\John O'Connor\AppData\Local\Codex\app.asar");
        assert_eq!(masked_local, r"C:\Users\***\AppData\Local\Codex\app.asar");
        let masked_comma = redact_url_or_path_field("/Users/Doe, Jane/work/app.asar");
        assert_eq!(masked_comma, "/Users/***/work/app.asar");
        let masked_curly =
            redact_url_or_path_field("C:\\Users\\O\u{2019}Connor\\AppData\\Local\\Codex\\app.asar");
        assert_eq!(masked_curly, r"C:\Users\***\AppData\Local\Codex\app.asar");

        let mut legacy_verify = AuditRecord {
            timestamp: "2026-11-27T00:00:00Z".into(),
            app: "verifier".into(),
            action: "verify-models".into(),
            root_id: None,
            tx_id: None,
            target_path: "https://relay.example/tenant/LEGACY_OPAQUE_CRED/v1/models".into(),
            before_sha256: None,
            after_sha256: None,
            backup_path: None,
            files: vec![],
            note: "最终地址=https://relay.example/tenant/LEGACY_OPAQUE_CRED/v1/models（10 ms）"
                .into(),
        };
        redact_audit_record(&mut legacy_verify);
        assert!(!legacy_verify.target_path.contains("LEGACY_OPAQUE_CRED"));
        assert!(!legacy_verify.target_path.contains("tenant"));
        assert!(!legacy_verify.note.contains("LEGACY_OPAQUE_CRED"));
        assert!(legacy_verify.target_path.ends_with("/v1/models"));

        // Historical verify-models URLs whose path segments contain straight apostrophe,
        // curly apostrophe, percent-encoded space, or hyphen must mask the full non-standard path.
        for (raw_seg, forbidden_sub) in [
            ("Example%20O'Connor", "Connor"),
            ("Example%20O\u{2019}Connor", "Connor"),
            ("Example%20O-Connor", "Connor"),
            ("Example%20O'Connor", "Example"),
        ] {
            let mut rec = AuditRecord {
                timestamp: "2026-11-27T00:00:00Z".into(),
                app: "verifier".into(),
                action: "verify-models".into(),
                root_id: None,
                tx_id: None,
                target_path: format!("https://relay.example/tenant/{raw_seg}/v1/models"),
                before_sha256: None,
                after_sha256: None,
                backup_path: None,
                files: vec![],
                note: format!("最终地址=https://relay.example/tenant/{raw_seg}/v1/models（15 ms）"),
            };
            redact_audit_record(&mut rec);
            assert_eq!(rec.target_path, "https://***/***/***/v1/models");
            assert_eq!(rec.note, "最终地址=https://***/***/***/v1/models（15 ms）");
            assert!(!rec.target_path.contains(forbidden_sub));
            assert!(!rec.note.contains(forbidden_sub));
        }

        // URL-encoded path segments pushed via `url::Url::path_segments_mut()` (with `/`, `+`, `=`)
        // as well as double-encoded and `+`-as-space forms must be scrubbed against known secrets.
        let mut built = url::Url::parse("https://relay.example/tenant").unwrap();
        let slash_plus_secret = "Fixture/Label+Value=";
        built
            .path_segments_mut()
            .unwrap()
            .push(slash_plus_secret)
            .push("v1")
            .push("models");
        let sanitized_built =
            sanitize_endpoint_url_for_audit_with_secrets(built.as_str(), &[slash_plus_secret]);
        assert_eq!(
            sanitized_built,
            "https://relay.example/tenant/***/v1/models"
        );
        assert!(!sanitized_built.contains("Fixture"));
        assert!(!sanitized_built.contains("Label"));
        assert!(!sanitized_built.contains("Value"));

        let multi_seg_raw = "https://relay.example/tenant/Fixture/Label+Value=/v1/models";
        let sanitized_multi =
            sanitize_endpoint_url_for_audit_with_secrets(multi_seg_raw, &[slash_plus_secret]);
        assert_eq!(
            sanitized_multi,
            "https://relay.example/tenant/***/***/v1/models"
        );

        let double_enc = "https://relay.example/tenant/Fixture%252FLabel%252BValue%253D/v1/models";
        let sanitized_double =
            sanitize_endpoint_url_for_audit_with_secrets(double_enc, &[slash_plus_secret]);
        assert_eq!(
            sanitized_double,
            "https://relay.example/tenant/***/v1/models"
        );

        // Structured URL sanitization and prose description scrubbing must agree on WHATWG
        // `path_segments_mut().push(secret)` URLs (no secret retained in either projection).
        let mut display_url = url::Url::parse("https://fixture.invalid/display").unwrap();
        display_url
            .path_segments_mut()
            .unwrap()
            .push(slash_plus_secret);
        let encoded_marker = display_url.path_segments().unwrap().last().unwrap();
        let structured_proj = sanitize_endpoint_url_for_audit_with_secrets(
            display_url.as_str(),
            &[slash_plus_secret],
        );
        let prose_proj = scrub_known_secrets_in_text(
            &format!("目标：{}", display_url.as_str()),
            &[slash_plus_secret],
        );
        assert!(
            !structured_proj.contains(encoded_marker)
                && !structured_proj.contains(slash_plus_secret),
            "structured projection retained marker: {structured_proj}"
        );
        assert!(
            !prose_proj.contains(encoded_marker) && !prose_proj.contains(slash_plus_secret),
            "prose description projection retained marker: {prose_proj}"
        );
    }
}
