//! Claude Desktop (3P API mode) dual-ASAR (`app.asar` + optional `ion-dist.asar`)
//! localization planner with pure-Rust JS lexical structural-trap protection.
//!
//! Strictly avoids translating:
//! - comments (`//`, `/* */`), regex literals (`/re/`), interpolated template strings
//! - imports/requires (`import`, `from`, `require`), `case`, `typeof`, equality comparisons
//! - object literal property keys (`{ "New Conversation": ... }`)
//! - structural property values (`icon:`, `glyph:`, `role:`, `type:`, `*Icon:`, etc.)
//! - pure lowercase identifiers (`tokens`, `hours`, ...) and `STRUCTURAL_JS_LITERALS`
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashSet};

use asar_core::{parse_asar_bytes, AsarPatchSpec};
use i18n_pack::{lint_pack, LocalizationPack, TargetApp};
use serde::{Deserialize, Serialize};

use crate::{should_skip_js_replacement, ClaudeError, Result, STRUCTURAL_JS_LITERALS};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JsLiteralPatchStats {
    pub replaced_count: usize,
    pub already_localized_count: usize,
    pub skipped_trap_count: usize,
}

impl JsLiteralPatchStats {
    pub fn add_assign(&mut self, other: &Self) {
        self.replaced_count += other.replaced_count;
        self.already_localized_count += other.already_localized_count;
        self.skipped_trap_count += other.skipped_trap_count;
    }
}

#[derive(Debug, Clone)]
pub struct ClaudeDualAsarPatchPlan {
    pub primary_spec: AsarPatchSpec,
    pub secondary_spec: Option<AsarPatchSpec>,
    pub primary_stats: JsLiteralPatchStats,
    pub secondary_stats: Option<JsLiteralPatchStats>,
    pub total_stats: JsLiteralPatchStats,
    pub patched_primary_entries: Vec<String>,
    pub patched_secondary_entries: Vec<String>,
    pub pack_version: String,
    pub pack_sha256: String,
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
            | "aria-keyshortcuts"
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

/// Peek the next significant byte, its raw adjacent byte (for `==` / `!=`), and the next
/// significant byte AFTER skipping whitespace/comments (for computed property keys `["k"] :` / `(` / `=`).
fn peek_next_sig_context(bytes: &[u8], idx: usize) -> (Option<(u8, Option<u8>)>, Option<u8>) {
    let Some((pos1, b1)) = peek_next_non_ws_non_comment_with_pos(bytes, idx) else {
        return (None, None);
    };
    let raw_adj = bytes.get(pos1 + 1).copied();
    let after_next = peek_next_non_ws_non_comment_with_pos(bytes, pos1 + 1).map(|(_, b)| b);
    (Some((b1, raw_adj)), after_next)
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
        // Find matching `(` in `history`.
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
            // This `(...)` was a function call result (`getFn()`), NOT a grouping paren.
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

/// If the expression ending at `idx` refers to a known JS property-key introspection/definition
/// function, returns the 0-based argument index that receives the property key when invoked
/// directly:
/// - `hasOwnProperty(key)` / `propertyIsEnumerable(key)` -> `Some(0)`
/// - `Object.hasOwn(obj, key)` / `Object.getOwnPropertyDescriptor(obj, key)` /
///   `Object.defineProperty(obj, key, desc)` / `Reflect.has|get|set|deleteProperty|
///   getOwnPropertyDescriptor|defineProperty(obj, key, ...)` -> `Some(1)`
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
    // Optional call `fn?.(...)` or `(Object.hasOwn)?.(...)`: inspect callee before `?.`.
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
    next_pair: Option<(u8, Option<u8>)>,
    bytes: &[u8],
    after_lit_idx: usize,
) -> bool {
    let last = history.last();
    let prev = history.len().checked_sub(2).and_then(|i| history.get(i));
    let prev2 = history.len().checked_sub(3).and_then(|i| history.get(i));

    if is_protected_by_delim_stack(delim_stack) {
        return true;
    }

    if let Some(l) = last {
        if l.kind == TokKind::Ident
            && matches!(l.text.as_str(), "from" | "import" | "case" | "typeof")
        {
            return true;
        }
    }

    if let (Some(l), Some(p)) = (last, prev) {
        if l.kind == TokKind::Punct
            && l.text == "("
            && p.kind == TokKind::Ident
            && matches!(p.text.as_str(), "require" | "import")
        {
            return true;
        }
    }

    // Preceding equality/inequality comparison (`x === "New Conversation"`).
    if let Some(l) = last {
        if l.kind == TokKind::Punct && matches!(l.text.as_str(), "===" | "!==" | "==" | "!=") {
            return true;
        }
    }

    // Following equality/inequality comparison (`"New Conversation" === x`).
    if let Some((b1, Some(b2))) = next_pair {
        if (b1 == b'=' || b1 == b'!') && b2 == b'=' {
            return true;
        }
    }

    // Structural property / JSX attribute assignment — covering BOTH unquoted (`{ icon: "..." }`,
    // `role="..."`) AND quoted JSON/object keys (`{ "icon": "...", "role": "..." }`)!
    if let (Some(l), Some(p)) = (last, prev) {
        if l.kind == TokKind::Punct
            && matches!(l.text.as_str(), ":" | "=")
            && matches!(p.kind, TokKind::Ident | TokKind::Literal)
            && is_structural_property_name(&p.text)
        {
            return true;
        }
    }

    // Bracket assignment to structural property (`obj["icon"] = "New Conversation"`).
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

    // Skip JS property-existence operator (`"Quit Claude" in obj`).
    if let Some((pos, b'i')) = peek_next_non_ws_non_comment_with_pos(bytes, after_lit_idx) {
        if bytes.get(pos + 1) == Some(&b'n')
            && !bytes.get(pos + 2).is_some_and(|&c| is_ident_continue(c))
        {
            return true;
        }
    }

    // Object literal keys `{ "New Conversation": value }`, allowing ternaries `cond ? "A" : "B"`.
    if let Some((b':', _)) = next_pair {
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

/// Lexically scan Claude Desktop JS source and replace only non-structural UI string literals
/// found in `dictionary`.
pub fn patch_claude_js_literals(
    source: &str,
    dictionary: &BTreeMap<String, String>,
) -> (JsLiteralPatchStats, String) {
    let mut stats = JsLiteralPatchStats::default();
    if dictionary.is_empty() || source.is_empty() {
        return (stats, source.to_string());
    }

    let target_values: HashSet<&str> = dictionary.values().map(String::as_str).collect();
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

        // Regex literal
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
                    let (next_sig, _) = peek_next_sig_context(bytes, i);
                    if let Some(translation) = dictionary.get(&decoded) {
                        let ctx_start = start.saturating_sub(64);
                        let mut ctx_boundary = ctx_start;
                        while ctx_boundary < start && !source.is_char_boundary(ctx_boundary) {
                            ctx_boundary += 1;
                        }
                        let preceding_ctx = &source[ctx_boundary..start];
                        let is_protected = is_pure_lowercase_identifier(&decoded)
                            || STRUCTURAL_JS_LITERALS.contains(&decoded.trim())
                            || should_skip_by_context(&history, &delim_stack, next_sig, bytes, i)
                            || should_skip_js_replacement(&decoded, preceding_ctx);
                        if is_protected {
                            stats.skipped_trap_count += 1;
                        } else if let Some(encoded) = encode_js_string(translation, quote) {
                            out.push_str(&encoded);
                            stats.replaced_count += 1;
                            replaced = true;
                        }
                    } else if target_values.contains(decoded.as_str())
                        && !should_skip_by_context(&history, &delim_stack, next_sig, bytes, i)
                    {
                        stats.already_localized_count += 1;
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

        // Whitespace
        if b.is_ascii_whitespace() {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            out.push_str(&source[start..i]);
            continue;
        }

        // Multi-character equality operators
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

fn plan_single_asar(
    asar_bytes: &[u8],
    dictionary: &BTreeMap<String, String>,
) -> Result<(AsarPatchSpec, JsLiteralPatchStats, Vec<String>)> {
    let parsed = parse_asar_bytes(asar_bytes.to_vec())?;
    let entries = parsed.list_entries()?;

    let mut spec = AsarPatchSpec::new();
    let mut stats = JsLiteralPatchStats::default();
    let mut patched_entries = Vec::new();

    for entry in entries {
        if entry.unpacked || entry.is_symlink || !is_patchable_js_entry(&entry.relative_path) {
            continue;
        }
        let Ok(raw) = parsed.read_entry_utf8(&entry.relative_path) else {
            continue;
        };
        let (file_stats, updated) = patch_claude_js_literals(&raw, dictionary);
        stats.add_assign(&file_stats);
        if updated != raw {
            patched_entries.push(entry.relative_path.clone());
            spec.replace(entry.relative_path, updated.into_bytes());
        }
    }

    Ok((spec, stats, patched_entries))
}

/// Build a dual-ASAR patch plan for Claude Desktop (`app.asar` + optional `ion-dist.asar`):
/// - Verifies `pack.app == TargetApp::Claude` and `i18n_pack::lint_pack(pack)`
/// - Lexically replaces only non-structural JS UI strings (`static_js == true`)
/// - Aborts with `ClaudeError::NoPatchTargetsFound` if neither package contains matching strings
pub fn build_claude_asar_patch_plan(
    primary_asar_bytes: &[u8],
    secondary_asar_bytes: Option<&[u8]>,
    pack: &LocalizationPack,
) -> Result<ClaudeDualAsarPatchPlan> {
    if pack.app != TargetApp::Claude {
        return Err(ClaudeError::InvalidPack(format!(
            "词库目标应用不匹配：期望 claude，实际 {}",
            pack.app.as_str()
        )));
    }
    let lint = lint_pack(pack);
    if !lint.ok {
        let detail = lint
            .issues
            .first()
            .map(|i| i.message.clone())
            .unwrap_or_default();
        return Err(ClaudeError::InvalidPack(format!(
            "Claude 词库质检未通过（{} 项错误）: {detail}",
            lint.error_count
        )));
    }

    let mut dictionary = BTreeMap::new();
    for entry in &pack.entries {
        if entry.static_js {
            dictionary.insert(entry.source.clone(), entry.target.clone());
        }
    }

    let (primary_spec, primary_stats, patched_primary_entries) =
        plan_single_asar(primary_asar_bytes, &dictionary)?;

    let mut total_stats = primary_stats.clone();
    let (secondary_spec, secondary_stats, patched_secondary_entries) =
        if let Some(sec_bytes) = secondary_asar_bytes {
            let (sec_spec, sec_stats, sec_entries) = plan_single_asar(sec_bytes, &dictionary)?;
            total_stats.add_assign(&sec_stats);
            (Some(sec_spec), Some(sec_stats), sec_entries)
        } else {
            (None, None, Vec::new())
        };

    if total_stats.replaced_count == 0 && total_stats.already_localized_count == 0 {
        return Err(ClaudeError::NoPatchTargetsFound);
    }

    let pack_sha256 = pack
        .fingerprint_sha256()
        .map_err(|e| ClaudeError::InvalidPack(e.to_string()))?;

    Ok(ClaudeDualAsarPatchPlan {
        primary_spec,
        secondary_spec,
        primary_stats,
        secondary_stats,
        total_stats,
        patched_primary_entries,
        patched_secondary_entries,
        pack_version: pack.pack_version.clone(),
        pack_sha256,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use asar_core::fixture::AsarFixtureBuilder;
    use i18n_pack::{builtin_pack, PackLocale};

    #[test]
    fn claude_js_scanner_protects_icons_roles_keys_comparisons_and_translates_ui_labels() {
        let mut dict = BTreeMap::new();
        dict.insert("New Conversation".into(), "新建对话".into());
        dict.insert("Quit Claude".into(), "退出 Claude".into());
        dict.insert("Copy".into(), "复制".into()); // protected structural literal
        dict.insert("tokens".into(), "令牌".into()); // pure lowercase identifier

        let src = r#"
// New Conversation comment
/* Quit Claude block comment */
import x from "New Conversation";
const m = require("Quit Claude");
const re = /"New Conversation"/g;
if (a === "Quit Claude" || "New Conversation" !== b) { log("tokens"); }
const ui = [
  { icon: "New Conversation", primaryIcon: "Quit Claude", role: "Quit Claude", label: "New Conversation" },
  { type: "Quit Claude", glyph: "New Conversation", title: cond ? "New Conversation" : "Quit Claude" },
  { "New Conversation": "Copy", caption: "Quit Claude" },
];
const jsx = <Btn icon="New Conversation" title="New Conversation" />;
"#;

        let (stats, patched) = patch_claude_js_literals(src, &dict);
        // Expected genuine replacements:
        // 1. label: "New Conversation"
        // 2. cond ? "New Conversation"
        // 3. : "Quit Claude"
        // 4. caption: "Quit Claude"
        // 5. title="New Conversation"
        assert_eq!(stats.replaced_count, 5, "patched:\n{patched}");
        assert!(stats.skipped_trap_count >= 11, "stats: {stats:?}");
        assert!(patched.contains(r#"icon: "New Conversation""#));
        assert!(patched.contains(r#"primaryIcon: "Quit Claude""#));
        assert!(patched.contains(r#"role: "Quit Claude""#));
        assert!(patched.contains(r#"label: "新建对话""#));
        assert!(patched.contains(r#"title: cond ? "新建对话" : "退出 Claude""#));
        assert!(patched.contains(r#"{ "New Conversation": "Copy", caption: "退出 Claude" }"#));
        assert!(patched.contains(r#"<Btn icon="New Conversation" title="新建对话" />"#));
        assert!(patched.contains(r#"log("tokens")"#));
    }

    #[test]
    fn claude_js_scanner_preserves_computed_subscript_and_quoted_structural_keys_at_runtime() {
        let mut dict = BTreeMap::new();
        dict.insert("Quit Claude".into(), "退出 Claude".into());
        dict.insert("New Conversation".into(), "新建对话".into());

        let js = r#"
const items = { "Quit Claude": 7 };
const val = items["Quit Claude"];
const optVal = items?.["Quit Claude"];
const parenOptVal = items?.[("Quit Claude")];
const nestedParenVal = items?.[(("Quit Claude"))];
const mapFn = () => items;
const val2 = mapFn()["Quit Claude"];
const optVal2 = mapFn()?.["Quit Claude"];
const computedDef = { ["Quit Claude"]: 7 };
const parenComputedDef = { [("Quit Claude")]: 7 };
const computedLookup = computedDef["Quit Claude"];
const parenComputedLookup = parenComputedDef[("Quit Claude")];
const { ["Quit Claude"]: destructured } = items;
class MenuActions {
  ["Quit Claude"]() { return 7; }
}
class MenuFields {
  ["Quit Claude"] = 7;
}
class UninitField {
  ["Quit Claude"];
  static [("Quit Claude")];
}
class UninitAsiField {
  ["Quit Claude"]
  other = 1
}
const methodVal = new MenuActions()["Quit Claude"]();
const fieldVal = new MenuFields()["Quit Claude"];
const uninitOwnKey = Object.keys(new UninitField())[0];
const uninitStaticKey = Object.keys(UninitField)[0];
const uninitAsiKey = Object.keys(new UninitAsiField())[0];
const uninitInCheck = "Quit Claude" in new UninitField();
const hasOwnCheck = Object.hasOwn(items, "Quit Claude");
const hasOwnParenCheck = (Object.hasOwn)(items, "Quit Claude");
const hasOwnCommaParenCheck = (0, Object.hasOwn)(items, "Quit Claude");
const hasOwnApplyCheck = Object.hasOwn.apply(Object, [items, "Quit Claude"]);
const hasOwnApplyArrayOfCheck = Object.hasOwn.apply(Object, Array.of(items, "Quit Claude"));
const hasOwnApplyConcatCheck = Object.hasOwn.apply(Object, [items].concat("Quit Claude"));
const hasOwnApplySliceCheck = Object.hasOwn.apply(Object, [null, items, "Quit Claude"].slice(1));
const hasOwnApplyReverseCheck = Object.hasOwn.apply(Object, ["Quit Claude", items].reverse());
const hasOwnApplyFromMapCheck = Object.hasOwn.apply(Object, Array.from([items, null], (v, i) => (i ? "Quit Claude" : v)));
const hasOwnSpreadArrayOfCheck = Object.hasOwn(...Array.of(items, "Quit Claude"));
const hasOwnSpreadArrayLitCheck = Object.hasOwn(...[items, "Quit Claude"]);
const hasOwnCallSpreadCheck = Object.hasOwn.call(Object, ...Array.of(items, "Quit Claude"));
const hasOwnReflectApplyCheck = Reflect.apply(Object.hasOwn, Object, [items, "Quit Claude"]);
const hasOwnReflectApplyArrayOfCheck = Reflect.apply(Object.hasOwn, Object, Array.of(items, "Quit Claude"));
const hasOwnProtoApplyCheck = Object.prototype.hasOwnProperty.apply(items, ["Quit Claude"]);
const hasOwnOptCallCheck = Object.hasOwn?.(items, "Quit Claude");
const hasOwnNestedStringCheck = Object.hasOwn(items, String("Quit Claude"));
const hasOwnOptNestedStringCheck = Object.hasOwn?.(items, String("Quit Claude"));
const hasOwnBracketOptCheck = Object["hasOwn"]?.(items, String("Quit Claude"));
const hasOwnProtoCheck = Object.prototype.hasOwnProperty.call(items, "Quit Claude");
const hasOwnProtoOptCheck = Object.prototype.hasOwnProperty?.call?.(items, String("Quit Claude"));
const hasOwnMethodCheck = items.hasOwnProperty("Quit Claude");
const reflectHasCheck = Reflect.has(items, "Quit Claude");
const reflectOptNestedCheck = Reflect.has?.(items, String("Quit Claude"));
const reflectGetVal = Reflect.get(items, "Quit Claude");
const reflectGetApplyMenuLabel = Reflect.get.apply(Reflect, [{ label: "Quit Claude" }, "label"]);
const reflectApplyGetMenuLabel = Reflect.apply(Reflect.get, Reflect, [{ label: "Quit Claude" }, "label"]);
const reflectGetSpreadMenuLabel = Reflect.get(...[{ label: "Quit Claude" }, "label"]);
const reflectSetApplyHost = {};
Reflect.set.apply(Reflect, Array.of(reflectSetApplyHost, ({ label: "Quit Claude" }).label, { label: "Quit Claude" }));
const reflectSetApplyLabel = reflectSetApplyHost["Quit Claude"].label;
const reflectSetSpreadHost = {};
Reflect.set(...[reflectSetSpreadHost, ({ label: "Quit Claude" }).label], { label: "Quit Claude" });
const reflectSetSpreadLabel = reflectSetSpreadHost["Quit Claude"].label;
const getterMenuHost = {};
Object.defineProperty(getterMenuHost, "Quit Claude", {
  enumerable: true,
  get() { return { label: "Quit Claude" }; },
});
const getterMenuLabel = getterMenuHost["Quit Claude"].label;
const getterApplyHost = {};
Object.defineProperty.apply(Object, [
  getterApplyHost,
  "Quit Claude",
  {
    enumerable: true,
    get() { return { label: "Quit Claude" }; },
  },
]);
const getterApplyMenuLabel = getterApplyHost["Quit Claude"].label;
const defineApplyArrayOfHost = {};
Object.defineProperty.apply(
  Object,
  Array.of(defineApplyArrayOfHost, ({ label: "Quit Claude" }).label, {
    enumerable: true,
    get() { return { label: "Quit Claude" }; },
  }),
);
const defineApplyArrayOfLabel = defineApplyArrayOfHost["Quit Claude"].label;
const flag = true;
const condLookupVal = items[flag ? "Quit Claude" : "Other"];
const condOptLookupVal = items?.[flag ? ("Quit Claude") : "Other"];
const nestedCallLookupVal = items[String("Quit Claude")];
const objLiteralSubscriptVal = items[({ label: "Quit Claude" }).label];
const condComputedDef = { [flag ? "Quit Claude" : "Other"]: 7 };
const condComputedVal = condComputedDef["Quit Claude"];
const uiTernary = flag ? "Quit Claude" : "New Conversation";
const uiArrTernary = [flag ? "Quit Claude" : "New Conversation"];
const uiTopString = String("Quit Claude");
const renderLabel = (s) => s;
const uiOptCallLabel = renderLabel?.("New Conversation");
const uiReflectApplyLabel = Reflect.apply(renderLabel, null, ["New Conversation"]);
const obj = { "role": "Quit Claude", "icon": "New Conversation", "label": "Quit Claude" };
obj["icon"] = "New Conversation";
const list = ["Quit Claude"];
console.log(JSON.stringify({
  val, optVal, parenOptVal, nestedParenVal, val2, optVal2,
  computedLookup, parenComputedLookup, destructured, methodVal, fieldVal,
  uninitOwnKey, uninitStaticKey, uninitAsiKey, uninitInCheck,
  hasOwnCheck, hasOwnParenCheck, hasOwnCommaParenCheck, hasOwnApplyCheck,
  hasOwnApplyArrayOfCheck, hasOwnApplyConcatCheck, hasOwnApplySliceCheck,
  hasOwnApplyReverseCheck, hasOwnApplyFromMapCheck, hasOwnSpreadArrayOfCheck,
  hasOwnSpreadArrayLitCheck, hasOwnCallSpreadCheck, hasOwnReflectApplyCheck,
  hasOwnReflectApplyArrayOfCheck, hasOwnProtoApplyCheck, hasOwnOptCallCheck,
  hasOwnNestedStringCheck, hasOwnOptNestedStringCheck,
  hasOwnBracketOptCheck, hasOwnProtoCheck, hasOwnProtoOptCheck, hasOwnMethodCheck,
  reflectHasCheck, reflectOptNestedCheck, reflectGetVal,
  reflectGetApplyMenuLabel, reflectApplyGetMenuLabel, reflectGetSpreadMenuLabel,
  reflectSetApplyLabel, reflectSetSpreadLabel, getterMenuLabel, getterApplyMenuLabel, defineApplyArrayOfLabel,
  condLookupVal, condOptLookupVal, nestedCallLookupVal,
  objLiteralSubscriptVal, condComputedVal,
  uiTernary, firstArrTernary: uiArrTernary[0], uiTopString, uiOptCallLabel, uiReflectApplyLabel,
  role: obj.role, icon: obj.icon, label: obj.label, firstList: list[0],
}));
"#;
        let (stats, patched) = patch_claude_js_literals(js, &dict);
        assert_eq!(stats.replaced_count, 17, "patched:\n{patched}");
        assert!(patched.contains(r#"items["Quit Claude"]"#));
        assert!(patched.contains(r#"items?.["Quit Claude"]"#));
        assert!(patched.contains(r#"items?.[("Quit Claude")]"#));
        assert!(patched.contains(r#"items?.[(("Quit Claude"))]"#));
        assert!(patched.contains(r#"mapFn()?.["Quit Claude"]"#));
        assert!(patched.contains(r#"{ ["Quit Claude"]: 7 }"#));
        assert!(patched.contains(r#"{ [("Quit Claude")]: 7 }"#));
        assert!(patched.contains(r#"const { ["Quit Claude"]: destructured } = items;"#));
        assert!(patched.contains(r#"["Quit Claude"]() { return 7; }"#));
        assert!(patched.contains(r#"["Quit Claude"] = 7;"#));
        assert!(patched.contains(r#"["Quit Claude"];"#));
        assert!(patched.contains(r#"static [("Quit Claude")];"#));
        assert!(patched.contains(r#"Object.hasOwn(items, "Quit Claude")"#));
        assert!(patched.contains(r#"(Object.hasOwn)(items, "Quit Claude")"#));
        assert!(patched.contains(r#"(0, Object.hasOwn)(items, "Quit Claude")"#));
        assert!(patched.contains(r#"Object.hasOwn.apply(Object, [items, "Quit Claude"])"#));
        assert!(patched.contains(r#"Object.hasOwn.apply(Object, Array.of(items, "Quit Claude"))"#));
        assert!(patched.contains(r#"Object.hasOwn.apply(Object, [items].concat("Quit Claude"))"#));
        assert!(patched
            .contains(r#"Object.hasOwn.apply(Object, [null, items, "Quit Claude"].slice(1))"#));
        assert!(
            patched.contains(r#"Object.hasOwn.apply(Object, ["Quit Claude", items].reverse())"#)
        );
        assert!(patched.contains(
            r#"Object.hasOwn.apply(Object, Array.from([items, null], (v, i) => (i ? "Quit Claude" : v)))"#
        ));
        assert!(patched.contains(r#"Object.hasOwn(...Array.of(items, "Quit Claude"))"#));
        assert!(patched.contains(r#"Object.hasOwn(...[items, "Quit Claude"])"#));
        assert!(
            patched.contains(r#"Object.hasOwn.call(Object, ...Array.of(items, "Quit Claude"))"#)
        );
        assert!(patched.contains(r#"Reflect.apply(Object.hasOwn, Object, [items, "Quit Claude"])"#));
        assert!(patched
            .contains(r#"Reflect.apply(Object.hasOwn, Object, Array.of(items, "Quit Claude"))"#));
        assert!(
            patched.contains(r#"Object.prototype.hasOwnProperty.apply(items, ["Quit Claude"])"#)
        );
        assert!(patched.contains(r#"Object.hasOwn?.(items, "Quit Claude")"#));
        assert!(patched.contains(r#"Object.hasOwn(items, String("Quit Claude"))"#));
        assert!(patched.contains(r#"Object.hasOwn?.(items, String("Quit Claude"))"#));
        assert!(patched.contains(r#"Object["hasOwn"]?.(items, String("Quit Claude"))"#));
        assert!(patched.contains(r#"Object.prototype.hasOwnProperty.call(items, "Quit Claude")"#));
        assert!(patched
            .contains(r#"Object.prototype.hasOwnProperty?.call?.(items, String("Quit Claude"))"#));
        assert!(patched.contains(r#"items.hasOwnProperty("Quit Claude")"#));
        assert!(patched.contains(r#"Reflect.has(items, "Quit Claude")"#));
        assert!(patched.contains(r#"Reflect.has?.(items, String("Quit Claude"))"#));
        assert!(patched.contains(r#"Reflect.get(items, "Quit Claude")"#));
        assert!(
            patched.contains(r#"Reflect.get.apply(Reflect, [{ label: "退出 Claude" }, "label"])"#)
        );
        assert!(patched.contains(
            r#"Reflect.apply(Reflect.get, Reflect, [{ label: "退出 Claude" }, "label"])"#
        ));
        assert!(patched.contains(r#"Reflect.get(...[{ label: "退出 Claude" }, "label"])"#));
        assert!(patched.contains(
            r#"Reflect.set.apply(Reflect, Array.of(reflectSetApplyHost, ({ label: "Quit Claude" }).label, { label: "退出 Claude" }))"#
        ));
        assert!(patched.contains(
            r#"Reflect.set(...[reflectSetSpreadHost, ({ label: "Quit Claude" }).label], { label: "退出 Claude" })"#
        ));
        assert!(patched
            .contains(r#"Array.of(defineApplyArrayOfHost, ({ label: "Quit Claude" }).label,"#));
        assert!(patched.contains(r#"Object.defineProperty(getterMenuHost, "Quit Claude""#));
        assert!(patched.contains(r#"get() { return { label: "退出 Claude" }; }"#));
        assert!(patched.contains(r#"getterApplyHost,"#));
        assert!(patched.contains(r#"items[flag ? "Quit Claude" : "Other"]"#));
        assert!(patched.contains(r#"items?.[flag ? ("Quit Claude") : "Other"]"#));
        assert!(patched.contains(r#"items[String("Quit Claude")]"#));
        assert!(patched.contains(r#"items[({ label: "Quit Claude" }).label]"#));
        assert!(patched.contains(r#"{ [flag ? "Quit Claude" : "Other"]: 7 }"#));
        assert!(patched.contains(r#"const uiTernary = flag ? "退出 Claude" : "新建对话";"#));
        assert!(patched.contains(r#"const uiArrTernary = [flag ? "退出 Claude" : "新建对话"];"#));
        assert!(patched.contains(r#"const uiTopString = String("退出 Claude");"#));
        assert!(patched.contains(r#"const uiOptCallLabel = renderLabel?.("新建对话");"#));
        assert!(patched.contains(r#"Reflect.apply(renderLabel, null, ["新建对话"])"#));
        assert!(patched.contains(r#""role": "Quit Claude""#));
        assert!(patched.contains(r#""icon": "New Conversation""#));
        assert!(patched.contains(r#"obj["icon"] = "New Conversation""#));
        assert!(patched.contains(r#""label": "退出 Claude""#));
        assert!(patched.contains(r#"const list = ["退出 Claude"]"#));

        // Execute BOTH unpatched and patched JS in real Node.js and assert every property lookup
        // preserves exact runtime value `7` (and own-property presence `true`) while UI strings translate!
        let run_node = |code: &str| -> serde_json::Value {
            let out = std::process::Command::new("node")
                .args(["-e", code])
                .output()
                .expect("node executable must be available for Claude JS runtime test");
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
            "nestedParenVal",
            "val2",
            "optVal2",
            "computedLookup",
            "parenComputedLookup",
            "destructured",
            "methodVal",
            "fieldVal",
            "reflectGetVal",
            "condLookupVal",
            "condOptLookupVal",
            "nestedCallLookupVal",
            "objLiteralSubscriptVal",
            "condComputedVal",
        ] {
            assert_eq!(before[key], 7, "unpatched {key} should be 7");
            assert_eq!(
                after[key], 7,
                "patched {key} changed runtime result! before={before}, after={after}"
            );
        }
        for prop_key in ["uninitOwnKey", "uninitStaticKey", "uninitAsiKey"] {
            assert_eq!(
                before[prop_key], "Quit Claude",
                "unpatched {prop_key} should be 'Quit Claude'"
            );
            assert_eq!(
                after[prop_key], "Quit Claude",
                "patched {prop_key} broke uninitialized computed class field! before={before}, after={after}"
            );
        }
        for bool_key in [
            "uninitInCheck",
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
        assert_eq!(after["reflectGetApplyMenuLabel"], "退出 Claude");
        assert_eq!(after["reflectApplyGetMenuLabel"], "退出 Claude");
        assert_eq!(after["reflectGetSpreadMenuLabel"], "退出 Claude");
        assert_eq!(after["reflectSetApplyLabel"], "退出 Claude");
        assert_eq!(after["reflectSetSpreadLabel"], "退出 Claude");
        assert_eq!(after["getterMenuLabel"], "退出 Claude");
        assert_eq!(after["getterApplyMenuLabel"], "退出 Claude");
        assert_eq!(after["defineApplyArrayOfLabel"], "退出 Claude");
        assert_eq!(after["uiTernary"], "退出 Claude");
        assert_eq!(after["firstArrTernary"], "退出 Claude");
        assert_eq!(after["uiTopString"], "退出 Claude");
        assert_eq!(after["uiOptCallLabel"], "新建对话");
        assert_eq!(after["uiReflectApplyLabel"], "新建对话");
        assert_eq!(after["role"], "Quit Claude");
        assert_eq!(after["icon"], "New Conversation");
        assert_eq!(after["label"], "退出 Claude");
        assert_eq!(after["firstList"], "退出 Claude");
    }

    #[test]
    fn dual_asar_plan_covers_both_app_and_ion_dist_and_is_idempotent() {
        let pack = builtin_pack(TargetApp::Claude, PackLocale::ZhCn).unwrap();

        let mut primary = AsarFixtureBuilder::new();
        primary
            .with_package_version("claude", "1.0.10")
            .add_text(
                "dist/main.js",
                r#"const m = [{ label: "Quit Claude" }, { label: "Check for Updates..." }];"#,
            )
            .add_text(
                "node_modules/pkg/index.js",
                r#"export const s = "Quit Claude";"#,
            );
        let (primary_bytes, _) = primary.build_bytes().unwrap();

        let mut secondary = AsarFixtureBuilder::new();
        secondary.add_text(
            "assets/index.js",
            r#"const ui = { title: "New Conversation", hint: "Extended thinking", icon: "New Conversation" };"#,
        );
        let (secondary_bytes, _) = secondary.build_bytes().unwrap();

        let plan =
            build_claude_asar_patch_plan(&primary_bytes, Some(&secondary_bytes), &pack).unwrap();
        assert_eq!(plan.primary_stats.replaced_count, 2);
        assert_eq!(plan.secondary_stats.as_ref().unwrap().replaced_count, 2);
        assert_eq!(plan.secondary_stats.as_ref().unwrap().skipped_trap_count, 1);
        assert_eq!(plan.total_stats.replaced_count, 4);
        assert_eq!(plan.patched_primary_entries, vec!["dist/main.js"]);
        assert_eq!(plan.patched_secondary_entries, vec!["assets/index.js"]);

        // Applying specs and re-planning must report zero new changes (idempotent!).
        let patched_primary =
            asar_core::patch_asar_with_spec(primary_bytes, &plan.primary_spec).unwrap();
        let patched_secondary =
            asar_core::patch_asar_with_spec(secondary_bytes, plan.secondary_spec.as_ref().unwrap())
                .unwrap();
        let second_plan = build_claude_asar_patch_plan(
            &patched_primary.bytes,
            Some(&patched_secondary.bytes),
            &pack,
        )
        .unwrap();
        assert!(second_plan.primary_spec.is_empty());
        assert!(second_plan.secondary_spec.as_ref().unwrap().is_empty());
        assert_eq!(second_plan.total_stats.replaced_count, 0);
        assert_eq!(second_plan.total_stats.already_localized_count, 4);
    }
}
