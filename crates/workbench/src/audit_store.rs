//! Durable JSONL audit ledger. Writers serialize replay detection, torn-tail repair and append.
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::PathBuf;

use tx_engine::{
    atomic_replace_file_with_tx_id, create_synced_directories, sync_parent, AuditRecord, AuditSink,
};

const MAX_DISPLAY_RECORDS: usize = 500;

pub struct AuditStore {
    log_path: PathBuf,
}

/// A crash before the newline can leave either a complete event or partial UTF-8/JSON.
#[derive(Default)]
struct Tail {
    valid_len: u64,
    needs_newline: bool,
}

fn scan(file: &File, mut visit: impl FnMut(AuditRecord) -> io::Result<()>) -> io::Result<Tail> {
    let mut reader = BufReader::new(file);
    let mut line = Vec::new();
    let mut tail = Tail::default();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(tail);
        }
        let complete = line.last() == Some(&b'\n');
        if !line.iter().all(u8::is_ascii_whitespace) {
            match serde_json::from_slice::<AuditRecord>(&line) {
                Ok(mut record) => {
                    sanitize_record(&mut record);
                    visit(record)?;
                }
                Err(_) if !complete => return Ok(tail),
                Err(err) => return Err(io::Error::new(io::ErrorKind::InvalidData, err)),
            }
        }
        tail.valid_len += line.len() as u64;
        tail.needs_newline = !complete;
    }
}

impl AuditStore {
    pub fn open(log_path: PathBuf) -> Self {
        Self { log_path }
    }

    pub fn default_log_path() -> Result<PathBuf, String> {
        let base = directories::BaseDirs::new().ok_or("无法确定持久化审计目录")?;
        Ok(base
            .data_dir()
            .join("CCA-App-Manager")
            .join("audit")
            .join("audit.jsonl"))
    }

    pub fn log_path(&self) -> &PathBuf {
        &self.log_path
    }

    pub fn try_push(&self, record: AuditRecord) -> Result<(), String> {
        self.append_idempotent(record)
    }

    // Use a stable sibling lock: replaying a partially finalized older, per-file journal
    // can require replacing the ledger inode. A lock on that inode would then be lost.
    fn lock_path(&self) -> PathBuf {
        self.log_path.with_added_extension("lock")
    }

    fn read_records(&self, limit: Option<usize>) -> io::Result<Vec<AuditRecord>> {
        let _lock = match File::open(self.lock_path()) {
            Ok(lock) => {
                lock.lock_shared()?;
                Some(lock)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let file = match File::open(&self.log_path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut records = VecDeque::new();
        scan(&file, |r| {
            if limit == Some(records.len()) {
                records.pop_front();
            }
            records.push_back(r);
            Ok(())
        })?;
        Ok(records.into_iter().rev().collect())
    }

    pub fn list(&self) -> Result<Vec<AuditRecord>, String> {
        self.read_records(Some(MAX_DISPLAY_RECORDS))
            .map_err(|e| e.to_string())
    }

    pub fn export_json(&self, privacy_mode: bool) -> Result<String, String> {
        let mut records = self.read_records(None).map_err(|e| e.to_string())?;
        if privacy_mode {
            for rec in &mut records {
                rec.target_path = mask_sensitive(&rec.target_path);
                rec.backup_path = rec.backup_path.as_deref().map(mask_sensitive);
                rec.note = mask_sensitive(&rec.note);
                for f in &mut rec.files {
                    f.target_path = mask_sensitive(&f.target_path);
                }
            }
        }
        serde_json::to_string_pretty(&records).map_err(|e| e.to_string())
    }

    fn persist(&self, record: &AuditRecord) -> io::Result<()> {
        if let Some(parent) = self.log_path.parent() {
            create_synced_directories(parent)?;
        }
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.lock_path())?;
        lock.lock()?;
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&self.log_path)?;
        let matches = |r: &AuditRecord| {
            let legacy_rollback = record.action == "crash-recovery-rollback"
                && r.files.is_empty()
                && r.action.ends_with("-rollback");
            // Older per-file rows have no root ID. Match only the targets in this event.
            let same_installation = match (&record.root_id, &r.root_id) {
                (Some(a), Some(b)) => a == b,
                _ => {
                    record.target_path == r.target_path
                        || record.files.iter().any(|f| f.target_path == r.target_path)
                }
            };
            same_installation
                && record.tx_id.is_some()
                && r.tx_id == record.tx_id
                && (r.action == record.action || legacy_rollback)
        };
        let mut found = false;
        let mut legacy = false;
        let tail = scan(&file, |r| {
            if matches(&r) {
                found = true;
                legacy |= r.files.is_empty() && !record.files.is_empty();
            }
            Ok(())
        })?;

        if legacy {
            // Recover a legacy WAL that already wrote one or more per-file rows.
            // Retain unrelated history while replacing that group by one complete event.
            let tmp = self.log_path.with_added_extension("upgrade.tmp");
            match fs::remove_file(&tmp) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                Err(e) => return Err(e),
            }
            let mut opts = OpenOptions::new();
            opts.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut staged = opts.open(&tmp)?;
            #[cfg(unix)]
            staged.set_permissions(file.metadata()?.permissions())?;
            file.rewind()?;
            scan(&file, |r| {
                if !matches(&r) {
                    write_event(&mut staged, &r)?;
                }
                Ok(())
            })?;
            write_event(&mut staged, record)?;
            staged.sync_all()?;
            drop(staged);
            drop(file);
            atomic_replace_file_with_tx_id(&tmp, &self.log_path, "audit-upgrade")?;
            return Ok(());
        }

        if file.metadata()?.len() != tail.valid_len {
            file.set_len(tail.valid_len)?;
        }
        file.seek(SeekFrom::End(0))?;
        if tail.needs_newline {
            file.write_all(b"\n")?;
        }
        if !found {
            write_event(&mut file, record)?;
        }
        // Also sync a replay: the previous writer may have failed its own sync.
        file.sync_all()?;
        sync_parent(&self.log_path)
    }
}

fn write_event(file: &mut File, record: &AuditRecord) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(record)?;
    bytes.push(b'\n');
    file.write_all(&bytes)
}

impl AuditSink for AuditStore {
    fn append_idempotent(&self, mut record: AuditRecord) -> Result<(), String> {
        sanitize_record(&mut record);
        self.persist(&record)
            .map_err(|e| format!("persist audit log failed: {e}"))
    }
}

/// Strip URL credentials (`user:pass@`), query parameters (`?key=...`), and fragments (`#...`)
/// before persisting any verification endpoint URL into `audit.jsonl`.
pub fn sanitize_endpoint_url_for_audit(raw: &str) -> String {
    match url::Url::parse(raw.trim()) {
        Ok(mut parsed) => {
            let _ = parsed.set_username("");
            let _ = parsed.set_password(None);
            parsed.set_query(None);
            parsed.set_fragment(None);
            parsed.to_string()
        }
        Err(_) => "<redacted-invalid-url>".to_string(),
    }
}

fn sanitize_record(record: &mut AuditRecord) {
    if record.action == "verify-models" {
        record.target_path = sanitize_endpoint_url_for_audit(&record.target_path);
    }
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

fn find_closing_single_quote_end(tail: &str) -> Option<usize> {
    let mut iter = tail.char_indices().peekable();
    while let Some((idx, c)) = iter.next() {
        if is_hard_path_segment_boundary(c) {
            return None;
        }
        if c == '\'' {
            let is_inner_apostrophe = iter
                .peek()
                .is_some_and(|(_, next_c)| next_c.is_alphanumeric());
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
    // Pure ASCII suffix guarantees `bytes.len() - scheme_len` is a valid UTF-8 char boundary.
    let before_scheme = &before_colon[..bytes.len() - scheme_len];
    if before_scheme.ends_with(char::is_whitespace) {
        let trimmed = before_scheme.trim_end();
        if !trimmed.is_empty() {
            return Some(trimmed.len());
        }
    }
    None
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
            | '（'
            | '）'
            | '【'
            | '】'
    )
}

fn mask_user_path_segments(out: &mut String, prefix: &str, sep: char, is_windows: bool) {
    let mut start = 0usize;
    while let Some(rel) = find_ascii_case_insensitive(&out[start..], prefix) {
        let prefix_start = start + rel;
        let abs = prefix_start + prefix.len();
        let tail = &out[abs..];
        let double_quoted_start = is_preceded_by_quote(out, prefix_start, is_windows, '"');
        let single_quoted_start = is_preceded_by_quote(out, prefix_start, is_windows, '\'');

        // Pass 1: Separator-terminated path segment (`C:\Users\John O'Connor\AppData`,
        // `/Users/Jane Doe/Library`, JSON-escaped `C:\\Users\\John Doe\\AppData`).
        // Stops before forbidden path/clause chars (`:`, `/`, `\`, `"`, newlines, punctuation)
        // so spaces and apostrophes inside usernames are fully masked without crossing into
        // a second path or unrelated text.
        let mut hard_stop: Option<(usize, char)> = None;
        for (idx, c) in tail.char_indices() {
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
            // Pass 2a: Double-quoted path ending directly at the username (`"C:\\Users\\John Doe"`).
            Some((idx, '"')) if double_quoted_start && idx > 0 => abs + idx,
            // Pass 2b: Single-quoted path ending directly at the username (`'C:\Users\Test Surname'`,
            // `'C:\Users\D'Élodie Martin'`, `'C:\Users\alice' and 'D:\Users\Bob Smith'`).
            _ if single_quote_end.is_some() => abs + single_quote_end.unwrap(),
            // Pass 2c: Unquoted path ending directly at the username at end-of-string / end-of-line
            // or Chinese clause punctuation (`failed to open C:\Users\Test Surname`, `无法打开 C:\Users\D'Élodie Martin。`)
            // without crossing another path (`:` / `\` / `/`) or quotes.
            None if !tail.is_empty() && !tail.contains('\'') => abs + tail.len(),
            None if !tail.is_empty() && !single_quoted_start => {
                // Allow Unicode inner apostrophes (`D'Élodie Martin`) right up to end-of-string.
                let mut end_rel = tail.len();
                let mut iter = tail.char_indices().peekable();
                while let Some((idx, c)) = iter.next() {
                    if c == '\''
                        && !iter
                            .peek()
                            .is_some_and(|(_, next_c)| next_c.is_alphanumeric())
                    {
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
                let mut iter = tail[..idx].char_indices().peekable();
                while let Some((ci, ch)) = iter.next() {
                    if ch == '\''
                        && !iter
                            .peek()
                            .is_some_and(|(_, next_c)| next_c.is_alphanumeric())
                    {
                        end_rel = ci;
                        break;
                    }
                }
                abs + end_rel
            }
            // Pass 2d: Unquoted path followed by whitespace (including full-width U+3000)
            // and an HTTP(S) URL (`C:\Users\Test Surname https://example.com/v1/test`):
            // stop right before the whitespace preceding `http://` / `https://`.
            Some((idx, ':'))
                if idx > 0
                    && !single_quoted_start
                    && tail[idx..].starts_with("://")
                    && find_url_prefix_end_before_colon(&tail[..idx]).is_some() =>
            {
                let user_end = find_url_prefix_end_before_colon(&tail[..idx]).unwrap_or(0);
                let user_slice = &tail[..user_end];
                let mut end_rel = user_slice.len();
                let mut iter = user_slice.char_indices().peekable();
                while let Some((ci, ch)) = iter.next() {
                    if ch == '\''
                        && !iter
                            .peek()
                            .is_some_and(|(_, next_c)| next_c.is_alphanumeric())
                    {
                        end_rel = ci;
                        break;
                    }
                }
                abs + end_rel
            }
            // Pass 3: Unquoted trailing path fallback — preserve Unicode inner apostrophes (`O'Connor`,
            // `D'Élodie`) while stopping at whitespace, closing quotes, or punctuation.
            _ => {
                let mut end_rel = tail.len();
                let mut iter = tail.char_indices().peekable();
                while let Some((idx, c)) = iter.next() {
                    let is_inner_apostrophe = c == '\''
                        && iter
                            .peek()
                            .is_some_and(|(_, next_c)| next_c.is_alphanumeric());
                    if c.is_whitespace()
                        || is_hard_path_segment_boundary(c)
                        || matches!(c, ')' | ']' | '}')
                        || (c == '\'' && !is_inner_apostrophe)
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

/// Mask Windows/macOS/Linux usernames (including spaces, apostrophes, and JSON-escaped
fn is_hard_url_stop(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\\'
                | '<'
                | '>'
                | '{'
                | '}'
                | '，'
                | '；'
                | '。'
                | '：'
                | '（'
                | '）'
                | '【'
                | '】'
        )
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

/// True when a punctuation character (`,`, `;`, `'`, unbalanced `)` / `]`) is immediately
/// followed by EOF, whitespace/hard stop, another closing wrapper, or the next `http(s)://` URL.
/// Keeps RFC 3986 sub-delims inside tokens (`?token=x,FICTITIOUS_SUFFIX`, `?a=1;b=2`, `p'w`)
/// from truncating redaction while preserving comma-separated URLs and sentence punctuation.
fn is_trailing_boundary_after_punct(rest_after_punct: &str) -> bool {
    if rest_after_punct.is_empty() || starts_with_http_scheme(rest_after_punct).is_some() {
        return true;
    }
    let Some(next_c) = rest_after_punct.chars().next() else {
        return true;
    };
    if is_hard_url_stop(next_c) || matches!(next_c, '\'' | ')' | ']' | '}' | '>') {
        return true;
    }
    if matches!(next_c, ',' | ';') {
        let after_delim = &rest_after_punct[next_c.len_utf8()..];
        return after_delim.is_empty()
            || starts_with_http_scheme(after_delim).is_some()
            || after_delim.chars().next().is_some_and(is_hard_url_stop);
    }
    false
}

fn is_host_terminator(c: char) -> bool {
    matches!(c, ',' | ';' | '(' | ')' | ']' | '\'')
}

fn find_sensitive_value_end(
    tail: &str,
    stop_at_amp_or_hash: bool,
    opening_single_quote: bool,
) -> usize {
    let mut paren_depth = 0usize;
    let mut bracket_depth = 0usize;
    for (idx, c) in tail.char_indices() {
        if is_hard_url_stop(c) {
            return idx;
        }
        if stop_at_amp_or_hash && (c == '&' || c == '#') {
            return idx;
        }
        let after = &tail[idx + c.len_utf8()..];
        match c {
            '\'' => {
                if opening_single_quote && is_trailing_boundary_after_punct(after) {
                    return idx;
                }
            }
            ',' | ';' => {
                if is_trailing_boundary_after_punct(after) {
                    return idx;
                }
            }
            '(' => paren_depth += 1,
            ')' => {
                if paren_depth > 0 {
                    paren_depth -= 1;
                } else if is_trailing_boundary_after_punct(after) {
                    return idx;
                }
            }
            '[' => bracket_depth += 1,
            ']' => {
                if bracket_depth > 0 {
                    bracket_depth -= 1;
                } else if is_trailing_boundary_after_punct(after) {
                    return idx;
                }
            }
            _ => {}
        }
    }
    tail.len()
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
    // 1. Mask `Bearer <token>` headers / notes (case-insensitive, RFC 3986 / multi-space safe).
    let mut start = 0usize;
    while let Some(rel) = find_ascii_case_insensitive(&out[start..], "bearer ") {
        let mut abs = start + rel + "bearer ".len();
        let opening_sq = out[..start + rel].ends_with('\'');
        while out[abs..].starts_with(' ') || out[abs..].starts_with('\t') {
            abs += 1;
        }
        let end = abs + find_sensitive_value_end(&out[abs..], false, opening_sq);
        if end > abs {
            out.replace_range(abs..end, "***");
            start = abs + 3;
        } else {
            start = abs;
        }
    }

    // 2. Mask standalone sensitive query/form parameters (`?token=...`, `&api_key=...`, etc.),
    // preserving internal RFC 3986 sub-delims (`,`, `;`, `'`, balanced `()`/`[]`) inside values.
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
                let end = val_start + find_sensitive_value_end(&out[val_start..], true, opening_sq);
                if end > val_start {
                    out.replace_range(val_start..end, "***");
                    start = val_start + 3;
                    continue;
                }
            }
            start = val_start;
        }
    }

    // 3. Mask well-known API key prefixes (`sk-...`, `AIza...`).
    mask_token_prefix(out, "sk-", 6);
    mask_token_prefix(out, "AIza", 8);
}

/// Redact local user home directory segments (both plain `\Users\` and JSON-escaped
/// `\\Users\\`), HTTP(S) authorities (including full RFC 3986 userinfo with `'`, `,`, `;`, `()`),
/// nested proxy-path URLs (`https://a/v1/https://b/v1`), URL query/fragment credentials
/// (`?token=x,suffix`, `#...`), and echoed API keys for livestream-safe export.
pub fn mask_sensitive(input: &str) -> String {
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

    // Single left-to-right pass over the earliest `http://` or `https://` occurrence so mixed
    // schemes and proxy-path nested URLs (`https://first/v1/http://second/v1`) are always caught.
    let mut start = 0usize;
    while let Some((rel, scheme_len)) = find_next_http_scheme(&out[start..]) {
        let scheme_start = start + rel;
        let opening_sq = out[..scheme_start].ends_with('\'');
        let abs = scheme_start + scheme_len;
        let rest = &out[abs..];

        // Step 1: Bound authority candidate before `/`, `?`, `#`, hard URL stops (including `\`,
        // `"`, whitespace, CJK), or list-separated next URL (`,` / `;` followed by `http(s)://`).
        // Notice `'` and `,` / `;` / `(` / `)` are NOT stopped here so RFC 3986 userinfo
        // passwords like `user:p'w@host` or `user:p,w@host` are captured in full up to `@`.
        let mut auth_limit = rest.len();
        for (idx, c) in rest.char_indices() {
            if matches!(c, '/' | '?' | '#') || is_hard_url_stop(c) {
                auth_limit = idx;
                break;
            }
            if (c == ',' || c == ';')
                && starts_with_http_scheme(&rest[idx + c.len_utf8()..]).is_some()
            {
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

        // Step 2: Scan path + `?query` / `#fragment` with RFC 3986 sub-delim awareness,
        // stopping before any nested `http(s)://` embedded in the path (e.g. proxy URLs
        // `https://first/v1/https://second/v1`) so the loop immediately redacts the inner URL too.
        let tail = &out[after_auth..];
        let mut first_qf: Option<usize> = None;
        let mut paren_depth = 0usize;
        let mut bracket_depth = 0usize;
        let mut rel_end = tail.len();
        for (idx, c) in tail.char_indices() {
            if first_qf.is_none() && starts_with_http_scheme(&tail[idx..]).is_some() {
                rel_end = idx;
                break;
            }
            if is_hard_url_stop(c) {
                rel_end = idx;
                break;
            }
            if first_qf.is_none() && (c == '?' || c == '#') {
                first_qf = Some(idx);
                continue;
            }
            let after = &tail[idx + c.len_utf8()..];
            match c {
                '\'' => {
                    if opening_sq && is_trailing_boundary_after_punct(after) {
                        rel_end = idx;
                        break;
                    }
                }
                ',' | ';' => {
                    if is_trailing_boundary_after_punct(after) {
                        rel_end = idx;
                        break;
                    }
                }
                '(' => paren_depth += 1,
                ')' => {
                    if paren_depth > 0 {
                        paren_depth -= 1;
                    } else if is_trailing_boundary_after_punct(after) {
                        rel_end = idx;
                        break;
                    }
                }
                '[' => bracket_depth += 1,
                ']' => {
                    if bracket_depth > 0 {
                        bracket_depth -= 1;
                    } else if is_trailing_boundary_after_punct(after) {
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
    use std::process::Command;
    use tx_engine::{
        execute_journaled_file_transaction, load_journal_under_lock,
        reread_and_finalize_under_lock, AuditFileRecord, CrashPoint, SharedStateRoot,
        StagedFileWrite, TxState,
    };

    fn event() -> AuditRecord {
        let path = r"C:\Users\alice\AppData\Local\Codex\app.asar".to_owned();
        AuditRecord {
            timestamp: "2026-11-24T01:00:00Z".into(),
            app: "codex".into(),
            action: "localize".into(),
            tx_id: Some("tx-dedup-1".into()),
            root_id: Some("root-1".into()),
            target_path: path.clone(),
            before_sha256: Some("0".repeat(64)),
            after_sha256: Some("a".repeat(64)),
            backup_path: None,
            files: vec![
                AuditFileRecord {
                    target_path: path,
                    before_sha256: Some("0".repeat(64)),
                    after_sha256: Some("a".repeat(64)),
                },
                AuditFileRecord {
                    target_path: "/Users/bob/Codex.exe".into(),
                    before_sha256: Some("1".repeat(64)),
                    after_sha256: Some("b".repeat(64)),
                },
            ],
            note: "endpoint https://private.example/v1 checked".into(),
        }
    }

    fn temp_log(name: &str) -> PathBuf {
        std::env::temp_dir()
            .join(format!("cca-audit-{}-{name}", std::process::id()))
            .join("audit.jsonl")
    }

    #[test]
    #[ignore = "child process of audit_replay_across_processes"]
    fn child_persist_audit() {
        struct ExitAfterSync(AuditStore);
        impl AuditSink for ExitAfterSync {
            fn append_idempotent(&self, record: AuditRecord) -> Result<(), String> {
                self.0.try_push(record)?;
                // Exit while the kernel lock is still held, before audit_committed is saved.
                std::process::exit(73);
            }
        }
        let path = PathBuf::from(std::env::var_os("CCA_TEST_AUDIT_LEDGER").unwrap());
        let base = path.parent().unwrap();
        let app = base.join("app");
        let shared = SharedStateRoot::with_base_dir(base.join("shared"));
        let lock = shared
            .try_acquire_lock(&app, "writer", "tx-exit", "localize")
            .unwrap();
        let writes: Vec<_> = ["main", "helper"]
            .into_iter()
            .map(|name| StagedFileWrite {
                role: name.into(),
                target_path: app.join(name),
                new_bytes: Some(vec![2]),
            })
            .collect();
        execute_journaled_file_transaction(
            &lock,
            "tx-exit",
            "codex",
            "localize",
            "writer",
            "",
            &writes,
            &ExitAfterSync(AuditStore::open(path)),
            CrashPoint::None,
        )
        .unwrap();
        panic!("child must exit immediately after audit sync");
    }

    #[test]
    fn audit_replay_across_processes() {
        let path = temp_log("replay");
        let base = path.parent().unwrap();
        let app = base.join("app");
        fs::create_dir_all(&app).unwrap();
        for name in ["main", "helper"] {
            fs::write(app.join(name), [1]).unwrap();
        }
        let shared = SharedStateRoot::with_base_dir(base.join("shared"));
        let store = AuditStore::open(path.clone());
        assert!(store.list().unwrap().is_empty());
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "audit_store::tests::child_persist_audit",
                "--ignored",
            ])
            .env("CCA_TEST_AUDIT_LEDGER", &path)
            .status()
            .unwrap();
        assert_eq!(child.code(), Some(73));
        let lock = shared
            .try_acquire_lock(&app, "recovery", "boot", "recover")
            .unwrap();
        let journal = load_journal_under_lock(&lock, "tx-exit").unwrap();
        assert_eq!(journal.state, TxState::Committed);
        assert!(!journal.audit_committed && !journal.temp_cleaned);
        reread_and_finalize_under_lock(&lock, &store).unwrap();
        drop(lock);
        let lock = shared
            .try_acquire_lock(&app, "recovery", "boot2", "recover")
            .unwrap();
        let reopened = AuditStore::open(path.clone());
        reread_and_finalize_under_lock(&lock, &reopened).unwrap();
        let journal = load_journal_under_lock(&lock, "tx-exit").unwrap();
        assert!(journal.audit_committed && journal.temp_cleaned);
        assert!(!lock.tx_dir().join("tx-exit/preimages").exists());
        for name in ["main", "helper"] {
            assert_eq!(fs::read(app.join(name)).unwrap(), [2]);
        }
        drop(lock);
        assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 1);
        assert_eq!(reopened.list().unwrap()[0].files.len(), 2);
        store.try_push(event()).unwrap();
        let masked = store.export_json(true).unwrap();
        for private in ["alice", "bob", "private.example"] {
            assert!(!masked.contains(private));
        }
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn replay_repairs_torn_tail_and_preserves_complete_unterminated_record() {
        let path = temp_log("tail");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let store = AuditStore::open(path.clone());
        let mut older = event();
        older.tx_id = None;
        let mut bytes = serde_json::to_vec(&older).unwrap();
        bytes.extend_from_slice(b"\n{\"note\":\"\xe4\xb8");
        fs::write(&path, bytes).unwrap();
        store.try_push(event()).unwrap();
        assert_eq!(store.list().unwrap(), [event(), older]);
        fs::write(&path, serde_json::to_vec(&event()).unwrap()).unwrap();
        store.try_push(event()).unwrap();
        assert_eq!(store.list().unwrap(), [event()]);
        assert!(fs::read(&path).unwrap().ends_with(b"\n"));
        fs::write(&path, b"unreadable complete line\n").unwrap();
        assert!(store.try_push(event()).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"unreadable complete line\n");
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn legacy_per_file_replay_keeps_history_and_restores_missing_details() {
        let path = temp_log("legacy");
        let store = AuditStore::open(path.clone());
        let mut legacy = event();
        legacy.files.clear();
        legacy.root_id = None;
        let mut unrelated = legacy.clone();
        unrelated.action = "backup".into();
        store.try_push(unrelated.clone()).unwrap();
        store.try_push(legacy).unwrap();
        store.try_push(event()).unwrap();
        store.try_push(event()).unwrap();
        assert_eq!(store.list().unwrap(), [event(), unrelated]);
        let bad = AuditStore::open(path.parent().unwrap().into());
        assert!(bad.try_push(event()).is_err());
        fs::remove_file(bad.lock_path()).unwrap();
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn distinct_roots_keep_both_events_and_legacy_endpoint_reads_are_sanitized() {
        let path = temp_log("two-roots");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut old = event();
        old.action = "verify-models".into();
        old.target_path = "https://name:pw@example.org/v1/models?key=private_value".into();
        fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let store = AuditStore::open(path.clone());
        let mut other = event();
        other.root_id = Some("root-2".into());
        for record in [event(), other.clone(), other, event()] {
            store.try_push(record).unwrap();
        }
        let records = store.list().unwrap();
        assert_eq!(records.len(), 3);
        assert_eq!(records[2].target_path, "https://example.org/v1/models");
        assert!(!store.export_json(false).unwrap().contains("private_value"));
        assert!(!store.export_json(true).unwrap().contains("name:pw"));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn mask_sensitive_handles_usernames_with_spaces_apostrophes_and_multiple_paths() {
        let samples = [
            (
                r"C:\Users\John Doe\AppData\Local\Codex\app.asar",
                r"C:\Users\***\AppData\Local\Codex\app.asar",
                vec!["John", "Doe"],
            ),
            (
                r"C:\Users\O'Connor\AppData\Local\Codex\app.asar",
                r"C:\Users\***\AppData\Local\Codex\app.asar",
                vec!["O'Connor", "Connor"],
            ),
            (
                r"C:\Users\John O'Connor\AppData\Local\Codex\app.asar",
                r"C:\Users\***\AppData\Local\Codex\app.asar",
                vec!["John", "Connor"],
            ),
            (
                r#"{"targetPath":"C:\\Users\\John Doe\\AppData","home":"C:\\Users\\O'Connor"}"#,
                r#"{"targetPath":"C:\\Users\\***\\AppData","home":"C:\\Users\\***"}"#,
                vec!["John", "Doe", "Connor"],
            ),
            (
                "/Users/Jane O'Neill/Library/Application Support/Claude",
                "/Users/***/Library/Application Support/Claude",
                vec!["Jane", "Neill"],
            ),
            (
                r"copied C:\Users\alice and D:\Users\Bob Smith\Logs",
                r"copied C:\Users\*** and D:\Users\***\Logs",
                vec!["alice", "Bob", "Smith"],
            ),
            (r"C:\Users\John Doe", r"C:\Users\***", vec!["John", "Doe"]),
            (
                r"error for 'C:\Users\O'Connor', retry",
                r"error for 'C:\Users\***', retry",
                vec!["O'Connor", "Connor"],
            ),
            (
                r"failed to open 'C:\Users\Test Surname'",
                r"failed to open 'C:\Users\***'",
                vec!["Test", "Surname"],
            ),
            (
                r"failed to open 'C:\Users\John O'Connor' and 'D:\Users\Bob Smith'",
                r"failed to open 'C:\Users\***' and 'D:\Users\***'",
                vec!["John", "Connor", "Bob", "Smith"],
            ),
            (
                "failed to open '/Users/Jane O'Neill'",
                "failed to open '/Users/***'",
                vec!["Jane", "Neill"],
            ),
            (
                r"failed to open 'C:\Users\D'Élodie Martin'",
                r"failed to open 'C:\Users\***'",
                vec!["Élodie", "Martin"],
            ),
            (
                r"failed to open C:\Users\Test Surname",
                r"failed to open C:\Users\***",
                vec!["Test", "Surname"],
            ),
            (
                r"无法打开 C:\Users\D'Élodie Martin。",
                r"无法打开 C:\Users\***。",
                vec!["Élodie", "Martin"],
            ),
            (
                r"无法规范化路径 C:\Users\Test Surname: Access is denied.",
                r"无法规范化路径 C:\Users\***: Access is denied.",
                vec!["Test", "Surname"],
            ),
            (
                r"无法规范化路径 C:\Users\D'Élodie Martin：拒绝访问",
                r"无法规范化路径 C:\Users\***：拒绝访问",
                vec!["Élodie", "Martin"],
            ),
            (
                "failed to open /Users/Test Surname: Permission denied",
                "failed to open /Users/***: Permission denied",
                vec!["Test", "Surname"],
            ),
            (
                r"C:\Users\alice https://example.com/v1/test",
                r"C:\Users\*** https://***/v1/test",
                vec!["alice", "example.com"],
            ),
            (
                r"C:\Users\Test Surname https://example.com/v1/test",
                r"C:\Users\*** https://***/v1/test",
                vec!["Test", "Surname", "example.com"],
            ),
            (
                "/Users/Test Surname http://example.com/v1/test",
                "/Users/*** http://***/v1/test",
                vec!["Test", "Surname", "example.com"],
            ),
            (
                r"failed to open C:\Users\Test Surname, retry",
                r"failed to open C:\Users\***, retry",
                vec!["Test", "Surname"],
            ),
            (
                r"failed to open C:\Users\D'Élodie Martin; retry",
                r"failed to open C:\Users\***; retry",
                vec!["Élodie", "Martin"],
            ),
            (
                "C:\\Users\\Test Surname\u{3000}http://example.test/v1",
                "C:\\Users\\***\u{3000}http://***/v1",
                vec!["Test", "Surname", "example.test"],
            ),
            (
                "C:\\Users\\Test\u{3000}http://example.test/v1",
                "C:\\Users\\***\u{3000}http://***/v1",
                vec!["Test", "example.test"],
            ),
            (
                "C:\\Users\\Test Surname\thttps://example.test/v1",
                "C:\\Users\\***\thttps://***/v1",
                vec!["Test", "Surname", "example.test"],
            ),
            (
                "C:\\Users\\Test Surname\u{3000}HTTP://example.test/v1",
                "C:\\Users\\***\u{3000}HTTP://***/v1",
                vec!["Test", "Surname", "example.test"],
            ),
            (
                "upstream redirected to HTTPS://API.EXAMPLE.TEST/v1/models",
                "upstream redirected to HTTPS://***/v1/models",
                vec!["API.EXAMPLE.TEST", "EXAMPLE"],
            ),
            (
                "HTTPS://first.example,https://second.example/v1",
                "HTTPS://***,https://***/v1",
                vec!["first.example", "second.example"],
            ),
            (
                "HTTP://a.example;HTTPS://b.example:8443/api (http://[2001:db8::1]:8080/v1)",
                "HTTP://***;HTTPS://***/api (http://***/v1)",
                vec!["a.example", "b.example", "2001:db8"],
            ),
            (
                "目标：https://cn-a.example，http://cn-b.example/v1",
                "目标：https://***，http://***/v1",
                vec!["cn-a.example", "cn-b.example"],
            ),
            (
                "https://service.example?token=secret_tok_987",
                "https://***?***",
                vec!["service.example", "token", "secret_tok_987"],
            ),
            (
                "https://service.example/v1/models?api_key=leak_key_1&x=1#frag_secret",
                "https://***/v1/models?***",
                vec!["service.example", "leak_key_1", "frag_secret"],
            ),
            (
                "https://user:pass,word@service.example/v1",
                "https://***/v1",
                vec!["user", "pass", "word", "service.example"],
            ),
            (
                "https://u:p,w@first.example,https://u2:p2;w2@second.example/v1?token=s2",
                "https://***,https://***/v1?***",
                vec!["p,w", "first.example", "p2;w2", "second.example", "s2"],
            ),
            (
                "Authorization: Bearer super_secret_jwt and sk-live-secret-987654",
                "Authorization: Bearer *** and ***",
                vec!["super_secret_jwt", "sk-live-secret-987654"],
            ),
            (
                "https://user:p'w@service.example/v1",
                "https://***/v1",
                vec!["user", "p'w", "service.example"],
            ),
            (
                "error for 'https://user:p'w@service.example/v1?token=a'b,FICTITIOUS_SUFFIX', retry",
                "error for 'https://***/v1?***', retry",
                vec!["user", "p'w", "service.example", "FICTITIOUS_SUFFIX"],
            ),
            (
                "https://service.example?token=x,FICTITIOUS_SUFFIX",
                "https://***?***",
                vec!["service.example", "token", "FICTITIOUS_SUFFIX"],
            ),
            (
                "https://service.example/v1?token=a;b=c(d)'e,FICTITIOUS_SUFFIX",
                "https://***/v1?***",
                vec!["service.example", "FICTITIOUS_SUFFIX"],
            ),
            (
                "standalone ?token=x,FICTITIOUS_SUFFIX&ok=1 and Bearer tok,suffix;part2",
                "standalone ?token=***&ok=1 and Bearer ***",
                vec!["FICTITIOUS_SUFFIX", "tok,suffix", "part2"],
            ),
            (
                "https://first.example/v1/https://second.example/v1",
                "https://***/v1/https://***/v1",
                vec!["first.example", "second.example"],
            ),
            (
                "https://first.example/v1/http://second.example/v1?token=s1,FICTITIOUS_SUFFIX",
                "https://***/v1/http://***/v1?***",
                vec!["first.example", "second.example", "FICTITIOUS_SUFFIX"],
            ),
            (
                r#"GET "https://service.example/v1" failed"#,
                r#"GET "https://***/v1" failed"#,
                vec!["service.example"],
            ),
        ];

        for (raw, expected, forbidden) in samples {
            let masked = mask_sensitive(raw);
            assert_eq!(masked, expected, "raw={raw}");
            for leak in forbidden {
                assert!(
                    !masked.contains(leak),
                    "masked output leaked '{leak}': raw={raw} -> masked={masked}"
                );
            }
        }

        // Also exercise real `AuditStore::export_json(true)` end-to-end with U+3000 + tab + HTTP://,
        // query tokens with commas, single-quoted/comma passwords, proxy-path nested URLs, and
        // quoted URLs (verifying valid JSON output!).
        let log_path = temp_log("privacy_export_multibyte");
        let base = log_path.parent().unwrap().to_path_buf();
        let _ = fs::remove_dir_all(&base);
        let store = AuditStore::open(log_path);
        let mut rec = event();
        rec.target_path = "C:\\Users\\Test Surname\u{3000}HTTP://example.test/v1".into();
        rec.note = "failed\tC:\\Users\\Test Surname\tHTTPS://first.example,https://second.example/v1 https://service.example?token=x,FICTITIOUS_SUFFIX https://user:p'w@secret-sq.host/v1 https://user:pass,word@secret.host/v1 https://proxy1.example/v1/https://proxy2.example/v1 GET \"https://quoted.example/v1\" failed".into();
        store.try_push(rec).unwrap();
        let exported = store.export_json(true).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&exported)
            .expect("AuditStore::export_json(true) must produce valid JSON");
        assert_eq!(parsed.as_array().map(Vec::len), Some(1));
        for leak in [
            "Test",
            "Surname",
            "example.test",
            "first.example",
            "second.example",
            "service.example",
            "FICTITIOUS_SUFFIX",
            "p'w",
            "secret-sq.host",
            "pass",
            "word",
            "secret.host",
            "proxy1.example",
            "proxy2.example",
            "quoted.example",
        ] {
            assert!(
                !exported.contains(leak),
                "AuditStore::export_json(true) leaked '{leak}': {exported}"
            );
        }
        assert!(exported.contains("HTTP://***/v1"));
        assert!(exported.contains("HTTPS://***,https://***/v1"));
        assert!(exported.contains("https://***?***"));
        assert!(exported.contains("https://***/v1/https://***/v1"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn sanitize_endpoint_url_strips_userinfo_query_and_fragment_credentials() {
        assert_eq!(
            sanitize_endpoint_url_for_audit(
                "https://user:secretpass@api.example.com:8443/v1/models?key=sk-12345&x=1#frag"
            ),
            "https://api.example.com:8443/v1/models"
        );
        assert_eq!(
            sanitize_endpoint_url_for_audit("https://sk-token@api.example.com/v1/models"),
            "https://api.example.com/v1/models"
        );
        assert_eq!(
            sanitize_endpoint_url_for_audit("not a valid url?api_key=sk-secret"),
            "<redacted-invalid-url>"
        );
    }
}
