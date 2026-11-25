//! Codex Desktop ASAR localization planner:
//! 1. Safe Statsig `enable_i18n` gate patching (aborts cleanly on any ambiguous occurrence)
//! 2. Pure-Rust JS lexical string literal scanner for native menu & shell strings using
//!    verified `i18n-pack` dictionaries while strictly avoiding structural traps (comments,
//!    regex literals, imports/requires, object keys, `icon`/`role`/`type` property values,
//!    and protected JS literals).
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::BTreeMap;

use asar_core::{parse_asar_bytes, AsarPatchSpec};
use i18n_pack::{lint_pack, LocalizationPack, PROTECTED_JS_LITERALS};
use regex::Regex;
use serde::{Deserialize, Serialize};

use crate::{CodexError, Result};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum I18nGateStatus {
    Missing,
    AlreadyEnabled,
    Patched,
    Ambiguous,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct I18nGateResult {
    pub status: I18nGateStatus,
    pub changed_count: usize,
    pub recognized_count: usize,
    pub ambiguous_count: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JsLiteralPatchStats {
    pub replaced_count: usize,
    pub already_localized_count: usize,
    pub skipped_trap_count: usize,
}

#[derive(Debug, Clone)]
pub struct CodexAsarPatchPlan {
    pub spec: AsarPatchSpec,
    pub i18n_gate: I18nGateResult,
    pub menu_stats: JsLiteralPatchStats,
    pub patched_entries: Vec<String>,
    pub pack_version: String,
    pub pack_sha256: String,
}

/// Safely rewrite Statsig `get("enable_i18n", false)` / `get("enable_i18n", !1)` fallbacks.
/// Rejects modification if any `enable_i18n` occurrence does not match the known safe call shape.
pub fn patch_i18n_gate_source(source: &str) -> (I18nGateResult, String) {
    let key_re =
        Regex::new(r#"(?:"enable_i18n"|'enable_i18n'|`enable_i18n`)"#).expect("valid key regex");
    let call_re = Regex::new(
        r#"(?P<prefix>(?:[\w$?]+\.)?get\(\s*(?:"enable_i18n"|'enable_i18n'|`enable_i18n`)\s*,\s*)(?P<val>false|true|!1|!0)(?P<suffix>\s*\))"#,
    )
    .expect("valid call regex");

    let key_count = key_re.find_iter(source).count();
    if key_count == 0 {
        return (
            I18nGateResult {
                status: I18nGateStatus::Missing,
                changed_count: 0,
                recognized_count: 0,
                ambiguous_count: 0,
            },
            source.to_string(),
        );
    }

    let captures: Vec<_> = call_re.captures_iter(source).collect();
    if captures.len() != key_count {
        return (
            I18nGateResult {
                status: I18nGateStatus::Ambiguous,
                changed_count: 0,
                recognized_count: captures.len(),
                ambiguous_count: key_count.saturating_sub(captures.len()),
            },
            source.to_string(),
        );
    }

    let mut changed = 0usize;
    let patched = call_re
        .replace_all(source, |caps: &regex::Captures| {
            let prefix = &caps["prefix"];
            let val = &caps["val"];
            let suffix = &caps["suffix"];
            match val {
                "false" => {
                    changed += 1;
                    format!("{prefix}true{suffix}")
                }
                "!1" => {
                    changed += 1;
                    format!("{prefix}!0{suffix}")
                }
                _ => format!("{prefix}{val}{suffix}"),
            }
        })
        .into_owned();

    let status = if changed > 0 {
        I18nGateStatus::Patched
    } else {
        I18nGateStatus::AlreadyEnabled
    };

    (
        I18nGateResult {
            status,
            changed_count: changed,
            recognized_count: captures.len(),
            ambiguous_count: 0,
        },
        patched,
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TokKind {
    Ident,
    Punct,
    Literal,
}

#[derive(Debug, Clone)]
struct SimpleTok {
    kind: TokKind,
    text: String,
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_ident_continue(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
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

fn is_structural_property_name(ident: &str) -> bool {
    let lower = ident.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "as" | "component"
            | "displayname"
            | "glyph"
            | "icon"
            | "iconname"
            | "name"
            | "role"
            | "type"
            | "id"
            | "key"
            | "event"
            | "action"
            | "command"
    ) || lower.ends_with("icon")
        || lower.ends_with("iconname")
}

fn prev_allows_regex(prev: Option<&SimpleTok>) -> bool {
    let Some(tok) = prev else {
        return true;
    };
    match tok.kind {
        TokKind::Literal => false,
        TokKind::Ident => matches!(
            tok.text.as_str(),
            "return" | "case" | "throw" | "in" | "of" | "typeof" | "void" | "delete" | "new"
        ),
        TokKind::Punct => !matches!(tok.text.as_str(), ")" | "]" | "}"),
    }
}

fn is_expr_prefix_keyword(ident: &str) -> bool {
    matches!(
        ident,
        "return"
            | "case"
            | "throw"
            | "in"
            | "of"
            | "typeof"
            | "void"
            | "delete"
            | "new"
            | "await"
            | "yield"
            | "else"
            | "do"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArgListKind {
    Normal,
    ArrayOf,
    ArrayFrom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PropKeyArgRule {
    /// Ordinary non-property-lookup call.
    None,
    /// Direct property-key argument at 0-based `arg_index` (handles spread arguments
    /// `Object.hasOwn(...Array.of(obj, key))` and nested expressions inside that argument).
    ExactArg(usize),
    /// `.apply` / `Reflect.apply` targeting a property-key API: `array_arg_index` is the
    /// args-array parameter (`1` for `fn.apply`, `2` for `Reflect.apply`), and `key_elem_index`
    /// is the 0-based element index of the property key inside that args array.
    ApplyArgs {
        array_arg_index: usize,
        key_elem_index: usize,
    },
    /// `Reflect.apply(fn, thisArg, argsArray)` before arg 0 finishes; resolved on the first comma.
    ReflectApplyPending,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DelimKind {
    MemberSubscript,
    ComputedKey,
    ArrayLiteral {
        min_elem: usize,
        exact_elem: bool,
        elem_is_spread: bool,
        spread_len: Option<usize>,
        transformed: bool,
    },
    GroupingParen,
    CallParen {
        rule: PropKeyArgRule,
        arg_list_kind: ArgListKind,
        min_arg: usize,
        exact_arg: bool,
        arg_is_spread: bool,
        spread_len: Option<usize>,
    },
    Brace,
}

fn find_matching_delim(bytes: &[u8], open_idx: usize, open: u8, close: u8) -> Option<usize> {
    let mut i = open_idx + 1;
    let limit = (open_idx + 4096).min(bytes.len());
    let mut depth = 1usize;
    while i < limit {
        let b = bytes[i];
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b == b'"' || b == b'\'' || b == b'`' {
            let quote = b;
            i += 1;
            let mut expr_brace_depth = 0usize;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if quote == b'`' {
                    if expr_brace_depth > 0 {
                        if c == b'{' {
                            expr_brace_depth += 1;
                        } else if c == b'}' {
                            expr_brace_depth -= 1;
                        }
                        i += 1;
                        continue;
                    }
                    if c == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                        expr_brace_depth = 1;
                        i += 2;
                        continue;
                    }
                }
                if c == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if b == open {
            depth += 1;
        } else if b == close {
            depth -= 1;
            if depth == 0 {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

fn find_matching_rbracket(bytes: &[u8], lbracket_idx: usize) -> Option<usize> {
    find_matching_delim(bytes, lbracket_idx, b'[', b']')
}

fn is_chained_member_after(bytes: &[u8], close_idx: usize) -> bool {
    let Some((pos, b)) = peek_next_non_ws_non_comment_with_pos(bytes, close_idx + 1) else {
        return false;
    };
    b == b'.' || b == b'[' || (b == b'?' && bytes.get(pos + 1) == Some(&b'.'))
}

fn has_top_level_comma(bytes: &[u8], open_idx: usize, close_idx: usize) -> bool {
    let mut i = open_idx + 1;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    while i < close_idx {
        let b = bytes[i];
        if b == b'/' && i + 1 < close_idx && bytes[i + 1] == b'/' {
            i += 2;
            while i < close_idx && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < close_idx && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < close_idx && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(close_idx);
            continue;
        }
        if b == b'"' || b == b'\'' || b == b'`' {
            let q = b;
            i += 1;
            while i < close_idx {
                if bytes[i] == b'\\' && i + 1 < close_idx {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        match b {
            b'(' => paren += 1,
            b')' => paren = paren.saturating_sub(1),
            b'[' => bracket += 1,
            b']' => bracket = bracket.saturating_sub(1),
            b'{' => brace += 1,
            b'}' => brace = brace.saturating_sub(1),
            b',' if paren == 0 && bracket == 0 && brace == 0 => {
                // Ignore a trailing comma immediately before `close_idx`.
                if let Some((next_pos, _)) = peek_next_non_ws_non_comment_with_pos(bytes, i + 1) {
                    if next_pos < close_idx {
                        return true;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    false
}

fn count_static_spread_elements(bytes: &[u8], open_idx: usize, close_idx: usize) -> Option<usize> {
    let mut i = open_idx + 1;
    let mut paren = 0usize;
    let mut bracket = 0usize;
    let mut brace = 0usize;
    let mut count = 0usize;
    let mut saw_token_in_elem = false;
    while i < close_idx {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < close_idx && bytes[i + 1] == b'/' {
            i += 2;
            while i < close_idx && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && i + 1 < close_idx && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < close_idx && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(close_idx);
            continue;
        }
        if paren == 0
            && bracket == 0
            && brace == 0
            && b == b'.'
            && i + 2 < close_idx
            && bytes[i + 1] == b'.'
            && bytes[i + 2] == b'.'
        {
            return None;
        }
        if b == b'"' || b == b'\'' || b == b'`' {
            let q = b;
            i += 1;
            while i < close_idx {
                if bytes[i] == b'\\' && i + 1 < close_idx {
                    i += 2;
                    continue;
                }
                if bytes[i] == q {
                    i += 1;
                    break;
                }
                i += 1;
            }
            saw_token_in_elem = true;
            continue;
        }
        match b {
            b'(' => {
                paren += 1;
                saw_token_in_elem = true;
            }
            b')' => {
                paren = paren.saturating_sub(1);
                saw_token_in_elem = true;
            }
            b'[' => {
                bracket += 1;
                saw_token_in_elem = true;
            }
            b']' => {
                bracket = bracket.saturating_sub(1);
                saw_token_in_elem = true;
            }
            b'{' => {
                brace += 1;
                saw_token_in_elem = true;
            }
            b'}' => {
                brace = brace.saturating_sub(1);
                saw_token_in_elem = true;
            }
            b',' if paren == 0 && bracket == 0 && brace == 0 => {
                count += 1;
                saw_token_in_elem = false;
            }
            _ => {
                saw_token_in_elem = true;
            }
        }
        i += 1;
    }
    if saw_token_in_elem {
        count += 1;
    }
    Some(count)
}

/// If a `...expr` spread argument expands an unchained, spread-free array literal `[...]` or
/// `Array.of(...)`, return its exact static element count so subsequent arguments after the
/// spread (e.g. `Reflect.set(...[host, key], { label: "Quit Codex" })`) retain exact positions.
fn static_spread_len(bytes: &[u8], after_dots_idx: usize) -> Option<usize> {
    let (mut pos, mut b) = peek_next_non_ws_non_comment_with_pos(bytes, after_dots_idx)?;
    while b == b'(' {
        let close_paren = find_matching_delim(bytes, pos, b'(', b')')?;
        if is_chained_member_after(bytes, close_paren) {
            return None;
        }
        (pos, b) = peek_next_non_ws_non_comment_with_pos(bytes, pos + 1)?;
    }
    if b == b'[' {
        let close = find_matching_delim(bytes, pos, b'[', b']')?;
        if is_chained_member_after(bytes, close) {
            return None;
        }
        return count_static_spread_elements(bytes, pos, close);
    }
    if bytes[pos..].starts_with(b"Array")
        && !bytes.get(pos + 5).is_some_and(|&c| is_ident_continue(c))
    {
        let (dot_pos, dot_b) = peek_next_non_ws_non_comment_with_pos(bytes, pos + 5)?;
        if dot_b == b'.' {
            let (of_pos, _) = peek_next_non_ws_non_comment_with_pos(bytes, dot_pos + 1)?;
            if bytes[of_pos..].starts_with(b"of")
                && !bytes.get(of_pos + 2).is_some_and(|&c| is_ident_continue(c))
            {
                let (lp_pos, lp_b) = peek_next_non_ws_non_comment_with_pos(bytes, of_pos + 2)?;
                if lp_b == b'(' {
                    let close = find_matching_delim(bytes, lp_pos, b'(', b')')?;
                    if is_chained_member_after(bytes, close) {
                        return None;
                    }
                    return count_static_spread_elements(bytes, lp_pos, close);
                }
            }
        }
    }
    None
}

fn classify_lbracket(history: &[SimpleTok], bytes: &[u8], lbracket_idx: usize) -> DelimKind {
    if let Some(prev_tok) = history.last() {
        let is_member_subscript = match prev_tok.kind {
            TokKind::Ident => !is_expr_prefix_keyword(&prev_tok.text),
            TokKind::Literal => true,
            TokKind::Punct => matches!(prev_tok.text.as_str(), ")" | "]" | "}" | "." | "?."),
        };
        if is_member_subscript {
            return DelimKind::MemberSubscript;
        }
    }

    if let Some(rbracket_pos) = find_matching_rbracket(bytes, lbracket_idx) {
        let after_rbracket = peek_next_non_ws_non_comment_with_pos(bytes, rbracket_pos + 1);
        let after_byte = after_rbracket.map(|(_, b)| b);
        if matches!(after_byte, Some(b':' | b'(' | b'=')) {
            return DelimKind::ComputedKey;
        }
        let in_class_member_start = match history.last() {
            Some(prev_tok) => match prev_tok.kind {
                TokKind::Punct => matches!(prev_tok.text.as_str(), "{" | ";" | "}"),
                TokKind::Ident => matches!(
                    prev_tok.text.as_str(),
                    "static" | "accessor" | "get" | "set" | "async"
                ),
                TokKind::Literal => false,
            },
            None => false,
        };
        if in_class_member_start {
            let has_newline_after = after_rbracket.is_some_and(|(next_pos, _)| {
                bytes[rbracket_pos + 1..next_pos]
                    .iter()
                    .any(|&c| c == b'\n' || c == b'\r')
            });
            if matches!(after_byte, Some(b';' | b'}')) || has_newline_after {
                return DelimKind::ComputedKey;
            }
        }
    }

    let transformed = find_matching_rbracket(bytes, lbracket_idx)
        .map(|rb| is_chained_member_after(bytes, rb))
        .unwrap_or(true);

    DelimKind::ArrayLiteral {
        min_elem: 0,
        exact_elem: true,
        elem_is_spread: false,
        spread_len: None,
        transformed,
    }
}

fn is_call_prefix_token(tok: &SimpleTok) -> bool {
    match tok.kind {
        TokKind::Ident => !matches!(
            tok.text.as_str(),
            "if" | "for"
                | "while"
                | "switch"
                | "catch"
                | "with"
                | "return"
                | "throw"
                | "typeof"
                | "void"
                | "delete"
                | "in"
                | "of"
                | "case"
                | "await"
                | "yield"
                | "new"
                | "else"
                | "do"
        ),
        TokKind::Punct => matches!(tok.text.as_str(), ")" | "]"),
        TokKind::Literal => false,
    }
}

fn is_call_prefix_at(history: &[SimpleTok], idx: usize) -> bool {
    let tok = &history[idx];
    if tok.kind == TokKind::Ident
        && idx > 0
        && history[idx - 1].kind == TokKind::Punct
        && matches!(history[idx - 1].text.as_str(), "." | "?.")
    {
        return true;
    }
    is_call_prefix_token(tok)
}

/// Unwrap grouping parentheses around a callee expression (e.g. `(Object.hasOwn)`,
/// `((Object.hasOwn))`, `(0, Object.hasOwn)`), while refusing to unwrap real function calls
/// like `wrap(Object.hasOwn)`.
fn unwrap_grouping_parens(history: &[SimpleTok], mut idx: usize) -> Option<usize> {
    loop {
        let tok = history.get(idx)?;
        if !(tok.kind == TokKind::Punct && tok.text == ")") {
            return Some(idx);
        }
        let mut depth = 1usize;
        let mut open_idx = None;
        let mut k = idx;
        while k > 0 {
            k -= 1;
            let t = &history[k];
            if t.kind == TokKind::Punct {
                if t.text == ")" {
                    depth += 1;
                } else if t.text == "(" {
                    depth -= 1;
                    if depth == 0 {
                        open_idx = Some(k);
                        break;
                    }
                }
            }
        }
        let open = open_idx?;
        if open > 0 && is_call_prefix_at(history, open - 1) {
            return Some(idx);
        }
        if idx == open + 1 {
            return None;
        }
        idx -= 1;
    }
}

/// Extract the property/callee name ending at `idx` (handling both `.foo` / `foo` identifiers
/// and bracketed `["foo"]` literals, after unwrapping grouping parens), returning
/// `(name, token_index_immediately_before_access)`.
fn extract_callee_name_at(history: &[SimpleTok], idx: usize) -> Option<(&str, Option<usize>)> {
    let idx = unwrap_grouping_parens(history, idx)?;
    let tok = history.get(idx)?;
    if tok.kind == TokKind::Ident {
        return Some((tok.text.as_str(), idx.checked_sub(1)));
    }
    if tok.kind == TokKind::Punct && tok.text == "]" && idx >= 2 {
        let lit = history.get(idx - 1)?;
        let lb = history.get(idx - 2)?;
        if lit.kind == TokKind::Literal && lb.kind == TokKind::Punct && lb.text == "[" {
            let before = if idx >= 3
                && history
                    .get(idx - 3)
                    .is_some_and(|t| t.kind == TokKind::Punct && t.text == "?.")
            {
                idx.checked_sub(4)
            } else {
                idx.checked_sub(3)
            };
            return Some((lit.text.as_str(), before));
        }
    }
    None
}

fn step_before_member_op(history: &[SimpleTok], idx: Option<usize>) -> Option<usize> {
    let i = idx?;
    if history
        .get(i)
        .is_some_and(|t| t.kind == TokKind::Punct && matches!(t.text.as_str(), "." | "?."))
    {
        i.checked_sub(1)
    } else {
        Some(i)
    }
}

fn classify_prop_lookup_key_arg_at(history: &[SimpleTok], idx: usize) -> Option<usize> {
    let (name, before_name) = extract_callee_name_at(history, idx)?;
    if matches!(name, "hasOwnProperty" | "propertyIsEnumerable") {
        return Some(0);
    }
    if matches!(
        name,
        "hasOwn" | "getOwnPropertyDescriptor" | "defineProperty"
    ) {
        return Some(1);
    }
    if matches!(name, "has" | "get" | "set" | "deleteProperty") {
        let recv_idx = step_before_member_op(history, before_name)
            .and_then(|i| unwrap_grouping_parens(history, i))?;
        if history
            .get(recv_idx)
            .is_some_and(|recv| recv.kind == TokKind::Ident && recv.text == "Reflect")
        {
            return Some(1);
        }
    }
    None
}

fn classify_arg_list_kind(history: &[SimpleTok], callee_idx: usize) -> ArgListKind {
    let Some((name, before_name)) = extract_callee_name_at(history, callee_idx) else {
        return ArgListKind::Normal;
    };
    if name == "Array" {
        return ArgListKind::ArrayOf;
    }
    if matches!(name, "of" | "from") {
        if let Some(recv_idx) = step_before_member_op(history, before_name)
            .and_then(|i| unwrap_grouping_parens(history, i))
        {
            if history
                .get(recv_idx)
                .is_some_and(|recv| recv.kind == TokKind::Ident && recv.text == "Array")
            {
                return if name == "of" {
                    ArgListKind::ArrayOf
                } else {
                    ArgListKind::ArrayFrom
                };
            }
        }
    }
    ArgListKind::Normal
}

fn classify_lparen(history: &[SimpleTok], bytes: &[u8], lparen_idx: usize) -> DelimKind {
    let Some(mut callee_idx) = history.len().checked_sub(1) else {
        return DelimKind::GroupingParen;
    };
    if history[callee_idx].kind == TokKind::Punct && history[callee_idx].text == "?." {
        let Some(prev_idx) = callee_idx.checked_sub(1) else {
            return DelimKind::GroupingParen;
        };
        callee_idx = prev_idx;
    }

    if !is_call_prefix_at(history, callee_idx) {
        return DelimKind::GroupingParen;
    }

    let mut arg_list_kind = classify_arg_list_kind(history, callee_idx);
    if arg_list_kind != ArgListKind::Normal {
        match find_matching_delim(bytes, lparen_idx, b'(', b')') {
            Some(rparen_idx) => {
                // If `Array.of(...)` / `Array.from(...)` is chained with a transforming method
                // (`.slice(1)`, `.reverse()`, etc.), OR `Array.from(iter, mapFn)` passes a mapping
                // callback, fall back to `ArgListKind::Normal` so all generated keys stay protected!
                if is_chained_member_after(bytes, rparen_idx)
                    || (arg_list_kind == ArgListKind::ArrayFrom
                        && has_top_level_comma(bytes, lparen_idx, rparen_idx))
                {
                    arg_list_kind = ArgListKind::Normal;
                }
            }
            None => {
                arg_list_kind = ArgListKind::Normal;
            }
        }
    }
    let rule = if let Some(key_arg) = classify_prop_lookup_key_arg_at(history, callee_idx) {
        PropKeyArgRule::ExactArg(key_arg)
    } else if let Some((name, before_name)) = extract_callee_name_at(history, callee_idx) {
        if name == "call" {
            if let Some(target_idx) = step_before_member_op(history, before_name) {
                if let Some(key_arg) = classify_prop_lookup_key_arg_at(history, target_idx) {
                    PropKeyArgRule::ExactArg(key_arg + 1)
                } else {
                    PropKeyArgRule::None
                }
            } else {
                PropKeyArgRule::None
            }
        } else if name == "apply" {
            if let Some(target_idx) = step_before_member_op(history, before_name) {
                let unwrapped_target = unwrap_grouping_parens(history, target_idx);
                if unwrapped_target
                    .and_then(|i| history.get(i))
                    .is_some_and(|t| t.kind == TokKind::Ident && t.text == "Reflect")
                {
                    PropKeyArgRule::ReflectApplyPending
                } else if let Some(key_arg) = classify_prop_lookup_key_arg_at(history, target_idx) {
                    PropKeyArgRule::ApplyArgs {
                        array_arg_index: 1,
                        key_elem_index: key_arg,
                    }
                } else {
                    PropKeyArgRule::None
                }
            } else {
                PropKeyArgRule::None
            }
        } else {
            PropKeyArgRule::None
        }
    } else {
        PropKeyArgRule::None
    };

    DelimKind::CallParen {
        rule,
        arg_list_kind,
        min_arg: 0,
        exact_arg: true,
        arg_is_spread: false,
        spread_len: None,
    }
}

fn pop_matching_delim(stack: &mut Vec<DelimKind>, close: u8) {
    let matches_kind = |k: &DelimKind| match close {
        b']' => matches!(
            k,
            DelimKind::MemberSubscript | DelimKind::ComputedKey | DelimKind::ArrayLiteral { .. }
        ),
        b')' => matches!(k, DelimKind::GroupingParen | DelimKind::CallParen { .. }),
        b'}' => matches!(k, DelimKind::Brace),
        _ => false,
    };
    if let Some(pos) = stack.iter().rposition(matches_kind) {
        stack.truncate(pos);
    }
}

fn args_expr_protects_elem(frames: &[DelimKind], needed_elem: usize) -> bool {
    let mut idx = 0usize;
    while idx < frames.len() {
        match frames[idx] {
            DelimKind::GroupingParen => {
                idx += 1;
            }
            DelimKind::ArrayLiteral {
                min_elem,
                exact_elem,
                elem_is_spread,
                transformed,
                ..
            } => {
                if transformed {
                    return true;
                }
                if elem_is_spread {
                    if exact_elem {
                        return min_elem <= needed_elem
                            && args_expr_protects_elem(&frames[idx + 1..], needed_elem - min_elem);
                    }
                    return min_elem <= needed_elem;
                }
                if exact_elem {
                    return min_elem == needed_elem;
                }
                return min_elem <= needed_elem;
            }
            DelimKind::CallParen {
                arg_list_kind: ArgListKind::ArrayOf,
                min_arg,
                exact_arg,
                arg_is_spread,
                ..
            } => {
                if arg_is_spread {
                    if exact_arg {
                        return min_arg <= needed_elem
                            && args_expr_protects_elem(&frames[idx + 1..], needed_elem - min_arg);
                    }
                    return min_arg <= needed_elem;
                }
                if exact_arg {
                    return min_arg == needed_elem;
                }
                return min_arg <= needed_elem;
            }
            DelimKind::CallParen {
                arg_list_kind: ArgListKind::ArrayFrom,
                min_arg: 0,
                exact_arg: true,
                arg_is_spread: false,
                ..
            } => {
                return args_expr_protects_elem(&frames[idx + 1..], needed_elem);
            }
            // Unknown or transformed array-constructing expression (e.g. `[obj].concat(...)`,
            // `[null, obj, k].slice(1)`, `Array.from(arr, mapFn)`): fail safe and protect keys.
            _ => return true,
        }
    }
    true
}

fn is_protected_by_delim_stack(delim_stack: &[DelimKind]) -> bool {
    for (idx, frame) in delim_stack.iter().enumerate() {
        match *frame {
            DelimKind::MemberSubscript | DelimKind::ComputedKey => return true,
            DelimKind::CallParen {
                rule,
                min_arg,
                exact_arg,
                arg_is_spread,
                ..
            } => match rule {
                PropKeyArgRule::None | PropKeyArgRule::ReflectApplyPending => {}
                PropKeyArgRule::ExactArg(target_arg) => {
                    if arg_is_spread {
                        if exact_arg {
                            if min_arg <= target_arg
                                && args_expr_protects_elem(
                                    &delim_stack[idx + 1..],
                                    target_arg - min_arg,
                                )
                            {
                                return true;
                            }
                        } else if min_arg <= target_arg {
                            return true;
                        }
                    } else if exact_arg {
                        if min_arg == target_arg {
                            return true;
                        }
                    } else if min_arg <= target_arg {
                        return true;
                    }
                }
                PropKeyArgRule::ApplyArgs {
                    array_arg_index,
                    key_elem_index,
                } => {
                    if arg_is_spread {
                        if exact_arg {
                            if min_arg <= array_arg_index
                                && args_expr_protects_elem(
                                    &delim_stack[idx + 1..],
                                    array_arg_index - min_arg,
                                )
                            {
                                return true;
                            }
                        } else if min_arg <= array_arg_index {
                            return true;
                        }
                    } else if exact_arg {
                        if min_arg == array_arg_index
                            && args_expr_protects_elem(&delim_stack[idx + 1..], key_elem_index)
                        {
                            return true;
                        }
                    } else if min_arg <= array_arg_index {
                        return true;
                    }
                }
            },
            DelimKind::ArrayLiteral { .. } | DelimKind::GroupingParen | DelimKind::Brace => {}
        }
    }
    false
}

fn should_skip_by_context(
    history: &[SimpleTok],
    delim_stack: &[DelimKind],
    next_non_ws: Option<u8>,
    bytes: &[u8],
    after_lit_idx: usize,
) -> bool {
    let last = history.last();
    let prev = history.len().checked_sub(2).and_then(|i| history.get(i));
    let prev2 = history.len().checked_sub(3).and_then(|i| history.get(i));

    if is_protected_by_delim_stack(delim_stack) {
        return true;
    }

    // Skip `import "..."`, `from "..."`, `case "..."`, `export ... from "..."`.
    if let Some(l) = last {
        if l.kind == TokKind::Ident
            && matches!(l.text.as_str(), "from" | "import" | "case" | "typeof")
        {
            return true;
        }
    }

    // Skip `require("...")` and `import("...")`.
    if let (Some(l), Some(p)) = (last, prev) {
        if l.kind == TokKind::Punct
            && l.text == "("
            && p.kind == TokKind::Ident
            && matches!(p.text.as_str(), "require" | "import")
        {
            return true;
        }
    }

    // Skip equality/inequality logic comparisons (`x === "Quit Codex"`, `role !== "New Thread"`).
    if let Some(l) = last {
        if l.kind == TokKind::Punct && matches!(l.text.as_str(), "===" | "!==" | "==" | "!=") {
            return true;
        }
    }

    // Skip structural property assignments — both unquoted (`role: "..."`) and quoted (`"role": "..."`).
    if let (Some(l), Some(p)) = (last, prev) {
        if l.kind == TokKind::Punct
            && matches!(l.text.as_str(), ":" | "=")
            && matches!(p.kind, TokKind::Ident | TokKind::Literal)
            && is_structural_property_name(&p.text)
        {
            return true;
        }
    }

    if let (Some(l), Some(p), Some(p2)) = (last, prev, prev2) {
        if l.kind == TokKind::Punct
            && l.text == "="
            && p.kind == TokKind::Punct
            && p.text == "]"
            && p2.kind == TokKind::Literal
            && is_structural_property_name(&p2.text)
        {
            return true;
        }
    }

    // Skip JS property-existence operator (`"Quit Codex" in obj`).
    if let Some((pos, b'i')) = peek_next_non_ws_non_comment_with_pos(bytes, after_lit_idx) {
        if bytes.get(pos + 1) == Some(&b'n')
            && !bytes.get(pos + 2).is_some_and(|&c| is_ident_continue(c))
        {
            return true;
        }
    }

    // Skip object literal property keys `{ "New Thread": value }` while allowing ternaries `c ? "New Thread" : "Quit Codex"`.
    if next_non_ws == Some(b':') {
        let is_obj_key_pos = match last {
            None => false,
            Some(l) => l.kind == TokKind::Punct && matches!(l.text.as_str(), "{" | "," | ";"),
        };
        if is_obj_key_pos {
            return true;
        }
    }

    false
}

fn peek_next_non_ws_non_comment_with_pos(bytes: &[u8], mut idx: usize) -> Option<(usize, u8)> {
    while idx < bytes.len() {
        let b = bytes[idx];
        if b.is_ascii_whitespace() {
            idx += 1;
            continue;
        }
        if b == b'/' && idx + 1 < bytes.len() && bytes[idx + 1] == b'/' {
            idx += 2;
            while idx < bytes.len() && bytes[idx] != b'\n' {
                idx += 1;
            }
            continue;
        }
        if b == b'/' && idx + 1 < bytes.len() && bytes[idx + 1] == b'*' {
            idx += 2;
            while idx + 1 < bytes.len() && !(bytes[idx] == b'*' && bytes[idx + 1] == b'/') {
                idx += 1;
            }
            idx = (idx + 2).min(bytes.len());
            continue;
        }
        return Some((idx, b));
    }
    None
}

fn peek_next_two_non_ws_non_comment(bytes: &[u8], idx: usize) -> (Option<u8>, Option<u8>) {
    let Some((pos1, b1)) = peek_next_non_ws_non_comment_with_pos(bytes, idx) else {
        return (None, None);
    };
    let b2 = peek_next_non_ws_non_comment_with_pos(bytes, pos1 + 1).map(|(_, b)| b);
    (Some(b1), b2)
}

fn decode_simple_js_string(raw_inner: &str) -> Option<String> {
    let mut out = String::with_capacity(raw_inner.len());
    let mut chars = raw_inner.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next()? {
                '\\' => out.push('\\'),
                '\'' => out.push('\''),
                '"' => out.push('"'),
                '`' => out.push('`'),
                _ => return None,
            }
        } else {
            out.push(ch);
        }
    }
    Some(out)
}

fn encode_js_string(value: &str, quote: char) -> Option<String> {
    if value.contains('\n') || value.contains('\r') || value.contains('\0') {
        return None;
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push(quote);
    for ch in value.chars() {
        if ch == '\\' || ch == quote {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push(quote);
    Some(out)
}

/// Lexically scan JS source and safely replace only non-structural string literals present in
/// `dictionary`, leaving comments, regex literals, imports/requires, object keys, protected
/// identifiers, and structural property values (`icon:`, `role:`, `type:`, etc.) untouched.
pub fn patch_js_menu_literals(
    source: &str,
    dictionary: &BTreeMap<String, String>,
) -> (JsLiteralPatchStats, String) {
    let mut stats = JsLiteralPatchStats::default();
    if dictionary.is_empty() || source.is_empty() {
        return (stats, source.to_string());
    }

    let target_values: std::collections::HashSet<&str> =
        dictionary.values().map(String::as_str).collect();
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut history: Vec<SimpleTok> = Vec::with_capacity(32);
    let mut delim_stack: Vec<DelimKind> = Vec::with_capacity(16);
    let mut i = 0usize;

    let push_tok = |hist: &mut Vec<SimpleTok>, kind: TokKind, text: String| {
        if hist.len() >= 32 {
            hist.remove(0);
        }
        hist.push(SimpleTok { kind, text });
    };

    while i < bytes.len() {
        let b = bytes[i];

        // Line comment
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            out.push_str(&source[start..i]);
            continue;
        }

        // Block comment
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            let start = i;
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push_str(&source[start..i]);
            continue;
        }

        // Regex literal (when `/` appears in expression-start position)
        if b == b'/' && prev_allows_regex(history.last()) {
            let start = i;
            i += 1;
            let mut in_class = false;
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if c == b'\n' || c == b'\r' {
                    break;
                }
                if c == b'[' {
                    in_class = true;
                } else if c == b']' {
                    in_class = false;
                } else if c == b'/' && !in_class {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                        i += 1;
                    }
                    closed = true;
                    break;
                }
                i += 1;
            }
            if closed {
                out.push_str(&source[start..i]);
                push_tok(&mut history, TokKind::Literal, "/re/".into());
                continue;
            } else {
                // Fallback: treat as `/` operator
                out.push('/');
                i = start + 1;
                push_tok(&mut history, TokKind::Punct, "/".into());
                continue;
            }
        }

        // Quoted string literal (`'...'`, `"..."`, or interpolation-free `` `...` ``)
        if b == b'"' || b == b'\'' || b == b'`' {
            let quote = b as char;
            let start = i;
            i += 1;
            let mut has_interpolation = false;
            let mut closed = false;
            let mut expr_brace_depth = 0usize;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' && i + 1 < bytes.len() {
                    i += 2;
                    continue;
                }
                if b == b'`' {
                    if expr_brace_depth > 0 {
                        if c == b'{' {
                            expr_brace_depth += 1;
                        } else if c == b'}' {
                            expr_brace_depth -= 1;
                        }
                        i += 1;
                        continue;
                    }
                    if c == b'$' && i + 1 < bytes.len() && bytes[i + 1] == b'{' {
                        has_interpolation = true;
                        expr_brace_depth = 1;
                        i += 2;
                        continue;
                    }
                }
                if c == b {
                    i += 1;
                    closed = true;
                    break;
                }
                if b != b'`' && (c == b'\n' || c == b'\r') {
                    break;
                }
                i += 1;
            }

            let raw_slice = &source[start..i];
            let mut replaced = false;
            let mut decoded_for_history = String::new();
            if closed && !has_interpolation && raw_slice.len() >= 2 {
                let inner = &raw_slice[1..raw_slice.len() - 1];
                if let Some(decoded) = decode_simple_js_string(inner) {
                    if decoded.len() <= 64 {
                        decoded_for_history = decoded.clone();
                    }
                    if let Some(translation) = dictionary.get(&decoded) {
                        let (next_sig, _) = peek_next_two_non_ws_non_comment(bytes, i);
                        let is_protected = is_pure_lowercase_identifier(&decoded)
                            || PROTECTED_JS_LITERALS.contains(&decoded.trim())
                            || should_skip_by_context(&history, &delim_stack, next_sig, bytes, i);
                        if is_protected {
                            stats.skipped_trap_count += 1;
                        } else if let Some(encoded) = encode_js_string(translation, quote) {
                            out.push_str(&encoded);
                            stats.replaced_count += 1;
                            replaced = true;
                        }
                    } else if target_values.contains(decoded.as_str()) {
                        let (next_sig, _) = peek_next_two_non_ws_non_comment(bytes, i);
                        if !should_skip_by_context(&history, &delim_stack, next_sig, bytes, i) {
                            stats.already_localized_count += 1;
                        }
                    }
                }
            }
            if !replaced {
                out.push_str(raw_slice);
            }
            push_tok(&mut history, TokKind::Literal, decoded_for_history);
            continue;
        }

        // Identifier / keyword
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < bytes.len() && is_ident_continue(bytes[i]) {
                i += 1;
            }
            let ident = &source[start..i];
            out.push_str(ident);
            push_tok(&mut history, TokKind::Ident, ident.to_string());
            continue;
        }

        // Whitespace (copy without pushing into token history)
        if b.is_ascii_whitespace() {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            out.push_str(&source[start..i]);
            continue;
        }

        // Multi-character equality operators (`===`, `!==`, `==`, `!=`)
        if (b == b'=' || b == b'!') && i + 1 < bytes.len() && bytes[i + 1] == b'=' {
            let len = if i + 2 < bytes.len() && bytes[i + 2] == b'=' {
                3
            } else {
                2
            };
            let op = &source[i..i + len];
            out.push_str(op);
            push_tok(&mut history, TokKind::Punct, op.to_string());
            i += len;
            continue;
        }

        // Optional chaining operator `?.` (unless followed by a digit, e.g. `cond ? .5 : 1`)
        if b == b'?'
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'.'
            && !bytes.get(i + 2).is_some_and(u8::is_ascii_digit)
        {
            out.push_str("?.");
            push_tok(&mut history, TokKind::Punct, "?.".into());
            i += 2;
            continue;
        }

        // Spread operator `...` (marks current argument / array element as spread and records
        // exact element count when spreading an unchained, spread-free literal or `Array.of(...)`)
        if b == b'.' && i + 2 < bytes.len() && bytes[i + 1] == b'.' && bytes[i + 2] == b'.' {
            out.push_str("...");
            let slen = static_spread_len(bytes, i + 3);
            if let Some(top) = delim_stack.last_mut() {
                match top {
                    DelimKind::CallParen {
                        arg_is_spread,
                        spread_len,
                        ..
                    } => {
                        *arg_is_spread = true;
                        *spread_len = slen;
                    }
                    DelimKind::ArrayLiteral {
                        elem_is_spread,
                        spread_len,
                        ..
                    } => {
                        *elem_is_spread = true;
                        *spread_len = slen;
                    }
                    _ => {}
                }
            }
            push_tok(&mut history, TokKind::Punct, "...".into());
            i += 3;
            continue;
        }

        // UTF-8 multi-byte character or ASCII punctuation/digit
        let ch = source[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();
        out.push(ch);
        match b {
            b'[' => delim_stack.push(classify_lbracket(&history, bytes, i)),
            b'(' => delim_stack.push(classify_lparen(&history, bytes, i)),
            b'{' => delim_stack.push(DelimKind::Brace),
            b']' | b')' | b'}' => pop_matching_delim(&mut delim_stack, b),
            b',' => {
                if let Some(top) = delim_stack.last_mut() {
                    match top {
                        DelimKind::CallParen {
                            rule,
                            min_arg,
                            exact_arg,
                            arg_is_spread,
                            spread_len,
                            ..
                        } => {
                            if *min_arg == 0
                                && *exact_arg
                                && !*arg_is_spread
                                && *rule == PropKeyArgRule::ReflectApplyPending
                            {
                                *rule = match history.len().checked_sub(1).and_then(|last_idx| {
                                    classify_prop_lookup_key_arg_at(&history, last_idx)
                                }) {
                                    Some(key_arg) => PropKeyArgRule::ApplyArgs {
                                        array_arg_index: 2,
                                        key_elem_index: key_arg,
                                    },
                                    None => PropKeyArgRule::None,
                                };
                            }
                            if *arg_is_spread {
                                if let Some(len) = *spread_len {
                                    *min_arg += len;
                                } else {
                                    *exact_arg = false;
                                }
                            } else {
                                *min_arg += 1;
                            }
                            *arg_is_spread = false;
                            *spread_len = None;
                        }
                        DelimKind::ArrayLiteral {
                            min_elem,
                            exact_elem,
                            elem_is_spread,
                            spread_len,
                            ..
                        } => {
                            if *elem_is_spread {
                                if let Some(len) = *spread_len {
                                    *min_elem += len;
                                } else {
                                    *exact_elem = false;
                                }
                            } else {
                                *min_elem += 1;
                            }
                            *elem_is_spread = false;
                            *spread_len = None;
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        if b.is_ascii_digit() {
            push_tok(&mut history, TokKind::Literal, ch.to_string());
        } else {
            push_tok(&mut history, TokKind::Punct, ch.to_string());
        }
        i += ch_len;
    }

    (stats, out)
}

fn is_patchable_js_entry(relative_path: &str) -> bool {
    let lower = relative_path.to_ascii_lowercase();
    if lower.starts_with("node_modules/") || lower.contains("/node_modules/") {
        return false;
    }
    lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".cjs")
}

/// Build a complete, self-checked `AsarPatchSpec` for Codex Desktop `app.asar`:
/// - Validates `pack` via `i18n_pack::lint_pack`
/// - Applies `enable_i18n` Statsig gate patching (refusing immediately on any ambiguity)
/// - Applies lexically guarded menu/UI string replacements from `pack`
pub fn build_codex_asar_patch_spec(
    asar_bytes: &[u8],
    pack: &LocalizationPack,
) -> Result<CodexAsarPatchPlan> {
    let lint = lint_pack(pack);
    if !lint.ok {
        let detail = lint
            .issues
            .first()
            .map(|i| i.message.clone())
            .unwrap_or_default();
        return Err(CodexError::InvalidPack(format!(
            "Codex 词库质检未通过（{} 项错误）: {detail}",
            lint.error_count
        )));
    }

    let mut dictionary = BTreeMap::new();
    for entry in &pack.entries {
        if entry.static_js {
            dictionary.insert(entry.source.clone(), entry.target.clone());
        }
    }

    let parsed = parse_asar_bytes(asar_bytes.to_vec())?;
    let entries = parsed.list_entries()?;

    let mut spec = AsarPatchSpec::new();
    let mut patched_entries = Vec::new();
    let mut gate_changed = 0usize;
    let mut gate_recognized = 0usize;
    let mut menu_stats = JsLiteralPatchStats::default();

    for entry in entries {
        if entry.unpacked || entry.is_symlink || !is_patchable_js_entry(&entry.relative_path) {
            continue;
        }
        let Ok(raw) = parsed.read_entry_utf8(&entry.relative_path) else {
            continue;
        };

        let mut working = raw.clone();
        if working.contains("enable_i18n") {
            let (gate_res, updated) = patch_i18n_gate_source(&working);
            if gate_res.status == I18nGateStatus::Ambiguous {
                return Err(CodexError::AmbiguousI18nGate(gate_res.ambiguous_count));
            }
            gate_changed += gate_res.changed_count;
            gate_recognized += gate_res.recognized_count;
            working = updated;
        }

        let (file_menu_stats, updated_menu) = patch_js_menu_literals(&working, &dictionary);
        menu_stats.replaced_count += file_menu_stats.replaced_count;
        menu_stats.already_localized_count += file_menu_stats.already_localized_count;
        menu_stats.skipped_trap_count += file_menu_stats.skipped_trap_count;
        working = updated_menu;

        if working != raw {
            patched_entries.push(entry.relative_path.clone());
            spec.replace(entry.relative_path, working.into_bytes());
        }
    }

    let gate_status = if gate_recognized == 0 {
        I18nGateStatus::Missing
    } else if gate_changed > 0 {
        I18nGateStatus::Patched
    } else {
        I18nGateStatus::AlreadyEnabled
    };

    if gate_status == I18nGateStatus::Missing
        && menu_stats.replaced_count == 0
        && menu_stats.already_localized_count == 0
    {
        return Err(CodexError::NoPatchTargetsFound);
    }

    let pack_sha256 = pack
        .fingerprint_sha256()
        .map_err(|e| CodexError::InvalidPack(e.to_string()))?;

    Ok(CodexAsarPatchPlan {
        spec,
        i18n_gate: I18nGateResult {
            status: gate_status,
            changed_count: gate_changed,
            recognized_count: gate_recognized,
            ambiguous_count: 0,
        },
        menu_stats,
        patched_entries,
        pack_version: pack.pack_version.clone(),
        pack_sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_lexical_scanner_translates_menu_labels_and_avoids_structural_traps() {
        let mut dict = BTreeMap::new();
        dict.insert("New Thread".into(), "新建对话".into());
        dict.insert("Quit Codex".into(), "退出 Codex".into());
        dict.insert("Settings".into(), "设置".into()); // protected structural literal!

        let src = r#"
// New Thread comment must stay intact
/* Quit Codex block comment */
import x from "New Thread";
const mod = require("Quit Codex");
const re = /"New Thread"/g;
if (item.role === "Quit Codex" || label !== "New Thread") { console.log(1); }
const menu = [
  { role: "Quit Codex", icon: "New Thread", label: "New Thread" },
  { type: "Quit Codex", label: cond ? "New Thread" : "Quit Codex" },
  { "New Thread": "Settings", title: "Quit Codex" },
];
"#;

        let (stats, patched) = patch_js_menu_literals(src, &dict);
        // Only the 4 genuine UI values should be replaced:
        // label: "New Thread", ternary "New Thread", ternary "Quit Codex", title: "Quit Codex"
        assert_eq!(stats.replaced_count, 4);
        assert!(stats.skipped_trap_count >= 7);
        assert!(patched.contains("// New Thread comment must stay intact"));
        assert!(patched.contains("/* Quit Codex block comment */"));
        assert!(patched.contains(r#"import x from "New Thread";"#));
        assert!(patched.contains(r#"require("Quit Codex")"#));
        assert!(patched.contains(r#"const re = /"New Thread"/g;"#));
        assert!(patched.contains(r#"if (item.role === "Quit Codex" || label !== "New Thread")"#));
        assert!(patched.contains(r#"role: "Quit Codex", icon: "New Thread", label: "新建对话""#));
        assert!(patched.contains(r#"type: "Quit Codex", label: cond ? "新建对话" : "退出 Codex""#));
        assert!(patched.contains(r#"{ "New Thread": "Settings", title: "退出 Codex" }"#));
    }

    #[test]
    fn codex_js_scanner_preserves_property_lookups_and_conditional_subscripts_at_runtime() {
        let mut dict = BTreeMap::new();
        dict.insert("Quit Codex".into(), "退出 Codex".into());
        dict.insert("New Thread".into(), "新建对话".into());

        let js = r#"
const items = { "Quit Codex": 7 };
const flag = true;
const val = items["Quit Codex"];
const optVal = items?.["Quit Codex"];
const parenOptVal = items?.[("Quit Codex")];
const hasOwnCheck = Object.hasOwn(items, "Quit Codex");
const hasOwnParenCheck = (Object.hasOwn)(items, "Quit Codex");
const hasOwnCommaParenCheck = (0, Object.hasOwn)(items, "Quit Codex");
const hasOwnApplyCheck = Object.hasOwn.apply(Object, [items, "Quit Codex"]);
const hasOwnApplyArrayOfCheck = Object.hasOwn.apply(Object, Array.of(items, "Quit Codex"));
const hasOwnApplyConcatCheck = Object.hasOwn.apply(Object, [items].concat("Quit Codex"));
const hasOwnApplySliceCheck = Object.hasOwn.apply(Object, [null, items, "Quit Codex"].slice(1));
const hasOwnApplyReverseCheck = Object.hasOwn.apply(Object, ["Quit Codex", items].reverse());
const hasOwnApplyFromMapCheck = Object.hasOwn.apply(Object, Array.from([items, null], (v, i) => (i ? "Quit Codex" : v)));
const hasOwnSpreadArrayOfCheck = Object.hasOwn(...Array.of(items, "Quit Codex"));
const hasOwnSpreadArrayLitCheck = Object.hasOwn(...[items, "Quit Codex"]);
const hasOwnCallSpreadCheck = Object.hasOwn.call(Object, ...Array.of(items, "Quit Codex"));
const hasOwnReflectApplyCheck = Reflect.apply(Object.hasOwn, Object, [items, "Quit Codex"]);
const hasOwnReflectApplyArrayOfCheck = Reflect.apply(Object.hasOwn, Object, Array.of(items, "Quit Codex"));
const hasOwnProtoApplyCheck = Object.prototype.hasOwnProperty.apply(items, ["Quit Codex"]);
const hasOwnOptCallCheck = Object.hasOwn?.(items, "Quit Codex");
const hasOwnNestedStringCheck = Object.hasOwn(items, String("Quit Codex"));
const hasOwnOptNestedStringCheck = Object.hasOwn?.(items, String("Quit Codex"));
const hasOwnBracketOptCheck = Object["hasOwn"]?.(items, String("Quit Codex"));
const hasOwnProtoCheck = Object.prototype.hasOwnProperty.call(items, "Quit Codex");
const hasOwnProtoOptCheck = Object.prototype.hasOwnProperty?.call?.(items, String("Quit Codex"));
const hasOwnMethodCheck = items.hasOwnProperty("Quit Codex");
const reflectHasCheck = Reflect.has(items, "Quit Codex");
const reflectOptNestedCheck = Reflect.has?.(items, String("Quit Codex"));
const reflectGetVal = Reflect.get(items, "Quit Codex");
const reflectGetApplyMenuLabel = Reflect.get.apply(Reflect, [{ label: "Quit Codex" }, "label"]);
const reflectApplyGetMenuLabel = Reflect.apply(Reflect.get, Reflect, [{ label: "Quit Codex" }, "label"]);
const reflectGetSpreadMenuLabel = Reflect.get(...[{ label: "Quit Codex" }, "label"]);
const reflectSetApplyHost = {};
Reflect.set.apply(Reflect, Array.of(reflectSetApplyHost, ({ label: "Quit Codex" }).label, { label: "Quit Codex" }));
const reflectSetApplyLabel = reflectSetApplyHost["Quit Codex"].label;
const reflectSetSpreadHost = {};
Reflect.set(...[reflectSetSpreadHost, ({ label: "Quit Codex" }).label], { label: "Quit Codex" });
const reflectSetSpreadLabel = reflectSetSpreadHost["Quit Codex"].label;
const getterMenuHost = {};
Object.defineProperty(getterMenuHost, "Quit Codex", {
  enumerable: true,
  get() { return { label: "Quit Codex" }; },
});
const getterMenuLabel = getterMenuHost["Quit Codex"].label;
const getterApplyHost = {};
Object.defineProperty.apply(Object, [getterApplyHost, "Quit Codex", {
  enumerable: true,
  get() { return { label: "Quit Codex" }; },
}]);
const getterApplyLabel = getterApplyHost["Quit Codex"].label;
const defineApplyArrayOfHost = {};
Object.defineProperty.apply(Object, Array.of(defineApplyArrayOfHost, ({ label: "Quit Codex" }).label, {
  enumerable: true,
  get() { return { label: "Quit Codex" }; },
}));
const defineApplyArrayOfLabel = defineApplyArrayOfHost["Quit Codex"].label;
const condLookupVal = items[flag ? "Quit Codex" : "Other"];
const condOptLookupVal = items?.[flag ? ("Quit Codex") : "Other"];
const nestedCallLookupVal = items[String("Quit Codex")];
const objExprSubscriptVal = items[({ label: "Quit Codex" }).label];
const condComputedDef = { [flag ? "Quit Codex" : "Other"]: 7 };
const condComputedVal = condComputedDef["Quit Codex"];
class UninitField {
  ["Quit Codex"];
  static [("Quit Codex")];
}
const uninitOwnKey = Object.keys(new UninitField())[0];
const uninitStaticKey = Object.keys(UninitField)[0];
const uiTernary = flag ? "Quit Codex" : "New Thread";
const uiArrTernary = [flag ? "Quit Codex" : "New Thread"];
const uiTopString = String("Quit Codex");
const renderLabel = (s) => s;
const uiOptCallLabel = renderLabel?.("New Thread");
const uiReflectApplyLabel = Reflect.apply(renderLabel, null, ["New Thread"]);
const obj = { "role": "Quit Codex", "icon": "New Thread", "label": "Quit Codex" };
console.log(JSON.stringify({
  val, optVal, parenOptVal, hasOwnCheck, hasOwnParenCheck, hasOwnCommaParenCheck,
  hasOwnApplyCheck, hasOwnApplyArrayOfCheck, hasOwnApplyConcatCheck,
  hasOwnApplySliceCheck, hasOwnApplyReverseCheck, hasOwnApplyFromMapCheck,
  hasOwnSpreadArrayOfCheck, hasOwnSpreadArrayLitCheck, hasOwnCallSpreadCheck,
  hasOwnReflectApplyCheck, hasOwnReflectApplyArrayOfCheck, hasOwnProtoApplyCheck,
  hasOwnOptCallCheck, hasOwnNestedStringCheck,
  hasOwnOptNestedStringCheck, hasOwnBracketOptCheck, hasOwnProtoCheck, hasOwnProtoOptCheck,
  hasOwnMethodCheck, reflectHasCheck, reflectOptNestedCheck, reflectGetVal,
  reflectGetApplyMenuLabel, reflectApplyGetMenuLabel, reflectGetSpreadMenuLabel,
  reflectSetApplyLabel, reflectSetSpreadLabel, getterMenuLabel, getterApplyLabel, defineApplyArrayOfLabel,
  condLookupVal, condOptLookupVal, nestedCallLookupVal, objExprSubscriptVal, condComputedVal,
  uninitOwnKey, uninitStaticKey, uiTernary, firstArrTernary: uiArrTernary[0],
  uiTopString, uiOptCallLabel, uiReflectApplyLabel,
  role: obj.role, icon: obj.icon, label: obj.label,
}));
"#;
        let (stats, patched) = patch_js_menu_literals(js, &dict);
        assert_eq!(stats.replaced_count, 16, "patched:\n{patched}");
        assert!(patched.contains(r#"Object.hasOwn(items, "Quit Codex")"#));
        assert!(patched.contains(r#"(Object.hasOwn)(items, "Quit Codex")"#));
        assert!(patched.contains(r#"(0, Object.hasOwn)(items, "Quit Codex")"#));
        assert!(patched.contains(r#"Object.hasOwn.apply(Object, [items, "Quit Codex"])"#));
        assert!(patched.contains(r#"Object.hasOwn.apply(Object, Array.of(items, "Quit Codex"))"#));
        assert!(patched.contains(r#"Object.hasOwn.apply(Object, [items].concat("Quit Codex"))"#));
        assert!(patched
            .contains(r#"Object.hasOwn.apply(Object, [null, items, "Quit Codex"].slice(1))"#));
        assert!(patched.contains(r#"Object.hasOwn.apply(Object, ["Quit Codex", items].reverse())"#));
        assert!(patched.contains(
            r#"Object.hasOwn.apply(Object, Array.from([items, null], (v, i) => (i ? "Quit Codex" : v)))"#
        ));
        assert!(patched.contains(r#"Object.hasOwn(...Array.of(items, "Quit Codex"))"#));
        assert!(patched.contains(r#"Object.hasOwn(...[items, "Quit Codex"])"#));
        assert!(patched.contains(r#"Object.hasOwn.call(Object, ...Array.of(items, "Quit Codex"))"#));
        assert!(patched.contains(r#"Reflect.apply(Object.hasOwn, Object, [items, "Quit Codex"])"#));
        assert!(patched
            .contains(r#"Reflect.apply(Object.hasOwn, Object, Array.of(items, "Quit Codex"))"#));
        assert!(patched.contains(r#"Object.prototype.hasOwnProperty.apply(items, ["Quit Codex"])"#));
        assert!(patched.contains(r#"Object.hasOwn?.(items, "Quit Codex")"#));
        assert!(patched.contains(r#"Object.hasOwn(items, String("Quit Codex"))"#));
        assert!(patched.contains(r#"Object.hasOwn?.(items, String("Quit Codex"))"#));
        assert!(patched.contains(r#"Object["hasOwn"]?.(items, String("Quit Codex"))"#));
        assert!(patched.contains(r#"Object.prototype.hasOwnProperty.call(items, "Quit Codex")"#));
        assert!(patched
            .contains(r#"Object.prototype.hasOwnProperty?.call?.(items, String("Quit Codex"))"#));
        assert!(patched.contains(r#"Reflect.has?.(items, String("Quit Codex"))"#));
        assert!(
            patched.contains(r#"Reflect.get.apply(Reflect, [{ label: "退出 Codex" }, "label"])"#)
        );
        assert!(patched.contains(
            r#"Reflect.apply(Reflect.get, Reflect, [{ label: "退出 Codex" }, "label"])"#
        ));
        assert!(patched.contains(r#"Reflect.get(...[{ label: "退出 Codex" }, "label"])"#));
        assert!(patched.contains(
            r#"Reflect.set.apply(Reflect, Array.of(reflectSetApplyHost, ({ label: "Quit Codex" }).label, { label: "退出 Codex" }))"#
        ));
        assert!(patched.contains(
            r#"Reflect.set(...[reflectSetSpreadHost, ({ label: "Quit Codex" }).label], { label: "退出 Codex" })"#
        ));
        assert!(patched.contains(
            r#"Object.defineProperty.apply(Object, Array.of(defineApplyArrayOfHost, ({ label: "Quit Codex" }).label,"#
        ));
        assert!(patched.contains(r#"Object.defineProperty(getterMenuHost, "Quit Codex""#));
        assert!(patched.contains(r#"get() { return { label: "退出 Codex" }; }"#));
        assert!(patched.contains(r#"items[({ label: "Quit Codex" }).label]"#));
        assert!(patched.contains(r#"items[flag ? "Quit Codex" : "Other"]"#));
        assert!(patched.contains(r#"items?.[flag ? ("Quit Codex") : "Other"]"#));
        assert!(patched.contains(r#"items[String("Quit Codex")]"#));
        assert!(patched.contains(r#"{ [flag ? "Quit Codex" : "Other"]: 7 }"#));
        assert!(patched.contains(r#"const uiTernary = flag ? "退出 Codex" : "新建对话";"#));
        assert!(patched.contains(r#"const uiArrTernary = [flag ? "退出 Codex" : "新建对话"];"#));
        assert!(patched.contains(r#"const uiTopString = String("退出 Codex");"#));
        assert!(patched.contains(r#"const uiOptCallLabel = renderLabel?.("新建对话");"#));
        assert!(patched.contains(r#"Reflect.apply(renderLabel, null, ["新建对话"])"#));

        let run_node = |code: &str| -> serde_json::Value {
            let out = std::process::Command::new("node")
                .args(["-e", code])
                .output()
                .expect("node executable must be available for Codex JS runtime test");
            assert!(
                out.status.success(),
                "Node runtime execution failed:\nstderr={}\ncode:\n{code}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).expect("parse JSON output from node")
        };
        let before = run_node(js);
        let after = run_node(&patched);
        for key in [
            "val",
            "optVal",
            "parenOptVal",
            "reflectGetVal",
            "condLookupVal",
            "condOptLookupVal",
            "nestedCallLookupVal",
            "objExprSubscriptVal",
            "condComputedVal",
        ] {
            assert_eq!(before[key], 7);
            assert_eq!(
                after[key], 7,
                "patched {key} changed runtime result! before={before}, after={after}"
            );
        }
        for bool_key in [
            "hasOwnCheck",
            "hasOwnParenCheck",
            "hasOwnCommaParenCheck",
            "hasOwnApplyCheck",
            "hasOwnApplyArrayOfCheck",
            "hasOwnApplyConcatCheck",
            "hasOwnApplySliceCheck",
            "hasOwnApplyReverseCheck",
            "hasOwnApplyFromMapCheck",
            "hasOwnSpreadArrayOfCheck",
            "hasOwnSpreadArrayLitCheck",
            "hasOwnCallSpreadCheck",
            "hasOwnReflectApplyCheck",
            "hasOwnReflectApplyArrayOfCheck",
            "hasOwnProtoApplyCheck",
            "hasOwnOptCallCheck",
            "hasOwnNestedStringCheck",
            "hasOwnOptNestedStringCheck",
            "hasOwnBracketOptCheck",
            "hasOwnProtoCheck",
            "hasOwnProtoOptCheck",
            "hasOwnMethodCheck",
            "reflectHasCheck",
            "reflectOptNestedCheck",
        ] {
            assert_eq!(before[bool_key], true);
            assert_eq!(
                after[bool_key], true,
                "patched {bool_key} broke runtime property existence check! before={before}, after={after}"
            );
        }
        assert_eq!(after["reflectGetApplyMenuLabel"], "退出 Codex");
        assert_eq!(after["reflectApplyGetMenuLabel"], "退出 Codex");
        assert_eq!(after["reflectGetSpreadMenuLabel"], "退出 Codex");
        assert_eq!(after["reflectSetApplyLabel"], "退出 Codex");
        assert_eq!(after["reflectSetSpreadLabel"], "退出 Codex");
        assert_eq!(after["getterMenuLabel"], "退出 Codex");
        assert_eq!(after["getterApplyLabel"], "退出 Codex");
        assert_eq!(after["defineApplyArrayOfLabel"], "退出 Codex");
        assert_eq!(after["uninitOwnKey"], "Quit Codex");
        assert_eq!(after["uninitStaticKey"], "Quit Codex");
        assert_eq!(after["uiTernary"], "退出 Codex");
        assert_eq!(after["firstArrTernary"], "退出 Codex");
        assert_eq!(after["uiTopString"], "退出 Codex");
        assert_eq!(after["uiOptCallLabel"], "新建对话");
        assert_eq!(after["uiReflectApplyLabel"], "新建对话");
        assert_eq!(after["role"], "Quit Codex");
        assert_eq!(after["icon"], "New Thread");
        assert_eq!(after["label"], "退出 Codex");
    }
}
