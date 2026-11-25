//! Shared token-stream structural JS string literal patcher for Codex & Claude Desktop.
//!
//! Operates on the complete, delimiter-matched `js_lexer::tokenize_js` token stream so regex
//! literals (`/,/`, `/]/`), nested template literals (`` `${a, b}` ``), grouping parens around
//! transformed arrays (`([null, obj, key]).slice(1)`), spread expressions, `.apply`/`.call`/
//! `.bind`/`Reflect.apply`, `in` operators, member subscripts, and computed keys are handled
//! uniformly with fail-closed precision.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::js_lexer::{
    decode_js_string_token, encode_js_string, is_expr_prefix_keyword, tokenize_js, JsTok, JsTokKind,
};
use crate::PROTECTED_JS_LITERALS;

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

pub struct JsPatchOptions<'a> {
    pub extra_structural_props: &'a [&'a str],
    pub extra_skip_literal: Option<&'a dyn Fn(&str, &str) -> bool>,
}

impl<'a> Default for JsPatchOptions<'a> {
    fn default() -> Self {
        Self {
            extra_structural_props: &[],
            extra_skip_literal: None,
        }
    }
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

fn is_structural_property_name(ident: &str, extra: &[&str]) -> bool {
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
        || extra.iter().any(|&e| lower == e)
}

fn is_punct(tok: &JsTok, source: &str, text: &str) -> bool {
    tok.kind == JsTokKind::Punct && tok.text(source) == text
}

fn is_member_dot(tok: &JsTok, source: &str) -> bool {
    tok.kind == JsTokKind::Punct && matches!(tok.text(source), "." | "?.")
}

fn is_call_prefix_at(tokens: &[JsTok], source: &str, idx: usize) -> bool {
    let tok = &tokens[idx];
    if tok.kind == JsTokKind::Ident && idx > 0 && is_member_dot(&tokens[idx - 1], source) {
        return true;
    }
    match tok.kind {
        JsTokKind::Ident => !matches!(
            tok.text(source),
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
                | "instanceof"
                | "else"
                | "do"
        ),
        JsTokKind::Punct => match tok.text(source) {
            ")" => !tok.is_control_paren,
            "]" => true,
            _ => false,
        },
        _ => false,
    }
}

/// Unwrap grouping parens ending at `idx`, e.g. `(Object.hasOwn)` or `(0, Object.hasOwn)`,
/// WITHOUT unwrapping real function calls like `wrap(Object.hasOwn)`.
fn unwrap_grouping_parens_back(tokens: &[JsTok], source: &str, mut idx: usize) -> Option<usize> {
    loop {
        let tok = tokens.get(idx)?;
        if !is_punct(tok, source, ")") {
            return Some(idx);
        }
        let open = tok.match_idx?;
        if open > 0 && is_call_prefix_at(tokens, source, open - 1) {
            // Function call result `getFn()`, NOT a grouping paren.
            return Some(idx);
        }
        if idx == open + 1 {
            return None;
        }
        idx -= 1;
    }
}

/// Extract property/callee name ending at `idx` (handling identifiers, bracketed static strings
/// `Object["hasOwn"]`, optional chaining `?.`, and grouping parens), returning
/// `(name, index_immediately_before_access)`.
fn extract_callee_name_at(
    tokens: &[JsTok],
    source: &str,
    idx: usize,
) -> Option<(String, Option<usize>)> {
    let idx = unwrap_grouping_parens_back(tokens, source, idx)?;
    let tok = tokens.get(idx)?;
    if tok.kind == JsTokKind::Ident {
        return Some((tok.text(source).to_string(), idx.checked_sub(1)));
    }
    if is_punct(tok, source, "]") {
        let open = tok.match_idx?;
        if open + 2 == idx {
            if let Some(decoded) = decode_js_string_token(&tokens[open + 1], source) {
                let before = if open > 0 && is_punct(&tokens[open - 1], source, "?.") {
                    open.checked_sub(2)
                } else {
                    open.checked_sub(1)
                };
                return Some((decoded, before));
            }
        }
    }
    None
}

fn step_before_member_op(tokens: &[JsTok], source: &str, idx: Option<usize>) -> Option<usize> {
    let i = idx?;
    if is_member_dot(tokens.get(i)?, source) {
        i.checked_sub(1)
    } else {
        Some(i)
    }
}

fn is_ident_at_unwrapped(tokens: &[JsTok], source: &str, idx: usize, expected: &str) -> bool {
    unwrap_grouping_parens_back(tokens, source, idx)
        .and_then(|i| tokens.get(i))
        .is_some_and(|t| t.kind == JsTokKind::Ident && t.text(source) == expected)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PropKeyTarget {
    /// Exact 0-based argument index receiving the property key.
    Exact(usize),
    /// Preceding `.bind(...)` used an unknown-length spread, so ANY argument at index `<= max_arg`
    /// could land on the property key slot.
    AnyUpTo(usize),
}

/// If the callee expression ending at `idx` is a known JS property-key introspection/definition
/// function (including arbitrarily chained `.bind(...)` wrappers such as
/// `Object.hasOwn.bind(Object, items)` or `Object.hasOwn.bind(Object).bind(null, items)`),
/// returns the argument position(s) receiving the property key when invoked directly.
fn classify_prop_lookup_key_arg_at(
    tokens: &[JsTok],
    source: &str,
    idx: usize,
) -> Option<PropKeyTarget> {
    classify_prop_lookup_key_arg_depth(tokens, source, idx, 0)
}

fn classify_prop_lookup_key_arg_depth(
    tokens: &[JsTok],
    source: &str,
    idx: usize,
    depth: usize,
) -> Option<PropKeyTarget> {
    if depth > 8 {
        return None;
    }
    let unwrapped = unwrap_grouping_parens_back(tokens, source, idx)?;
    // Handle `.bind(thisArg, ...boundArgs)` call result as a callee (e.g.
    // `Object.hasOwn.bind(Object, items)("Quit")`, `Object.hasOwn.bind(Object, items).apply(...)`,
    // `Reflect.apply(Object.hasOwn.bind(Object, items), null, ["Quit"])`, or chained `.bind().bind()`).
    if is_punct(&tokens[unwrapped], source, ")") {
        let bind_lp = tokens[unwrapped].match_idx?;
        let mut bind_callee_end = bind_lp.checked_sub(1)?;
        if is_punct(&tokens[bind_callee_end], source, "?.") {
            bind_callee_end = bind_callee_end.checked_sub(1)?;
        }
        let (bname, before_bind) = extract_callee_name_at(tokens, source, bind_callee_end)?;
        if bname == "bind" {
            let target_idx = step_before_member_op(tokens, source, before_bind)?;
            let inner_target =
                classify_prop_lookup_key_arg_depth(tokens, source, target_idx, depth + 1)?;
            let bind_args = split_top_level_commas(tokens, source, bind_lp + 1, unwrapped);
            return match inner_target {
                PropKeyTarget::Exact(key_arg) => {
                    if let Some(total_bind_len) = exact_seq_len(tokens, source, &bind_args, 0) {
                        let bound_params = total_bind_len.saturating_sub(1);
                        if bound_params <= key_arg {
                            Some(PropKeyTarget::Exact(key_arg - bound_params))
                        } else {
                            None
                        }
                    } else {
                        Some(PropKeyTarget::AnyUpTo(key_arg))
                    }
                }
                PropKeyTarget::AnyUpTo(max_arg) => Some(PropKeyTarget::AnyUpTo(max_arg)),
            };
        }
        return None;
    }

    let (name, before_name) = extract_callee_name_at(tokens, source, unwrapped)?;
    if matches!(name.as_str(), "hasOwnProperty" | "propertyIsEnumerable") {
        return Some(PropKeyTarget::Exact(0));
    }
    if matches!(
        name.as_str(),
        "hasOwn" | "getOwnPropertyDescriptor" | "defineProperty"
    ) {
        return Some(PropKeyTarget::Exact(1));
    }
    if matches!(name.as_str(), "has" | "get" | "set" | "deleteProperty") {
        let recv_idx = step_before_member_op(tokens, source, before_name)?;
        if is_ident_at_unwrapped(tokens, source, recv_idx, "Reflect") {
            return Some(PropKeyTarget::Exact(1));
        }
    }
    None
}

/// Split `tokens[start..end]` by top-level `,` tokens (respecting matched `()`, `[]`, `{}`).
/// Returns `(segments, had_trailing_comma)`.
fn split_top_level_commas(
    tokens: &[JsTok],
    source: &str,
    start: usize,
    end: usize,
) -> Vec<(usize, usize)> {
    let mut segs = Vec::new();
    if start >= end {
        return segs;
    }
    let mut cur = start;
    let mut i = start;
    while i < end {
        let t = &tokens[i];
        if t.kind == JsTokKind::TemplateHead {
            if let Some(close) = t.match_idx {
                if close > i && close < end {
                    i = close + 1;
                    continue;
                }
            }
        }
        if t.kind == JsTokKind::Punct {
            if let Some(close) = t.match_idx {
                if close > i && close < end {
                    i = close + 1;
                    continue;
                }
            }
            if t.text(source) == "," {
                segs.push((cur, i));
                cur = i + 1;
                i += 1;
                continue;
            }
        }
        i += 1;
    }
    segs.push((cur, end));
    // Drop a single trailing comma empty segment (`[a, b,]` -> 2 elems, `[,]` -> 1 elided elem,
    // `[a,,]` -> 2 elems, `fn(a,)` -> 1 arg).
    if segs.len() > 1 && segs.last().is_some_and(|&(s, e)| s == e) {
        segs.pop();
    }
    segs
}

/// Strip outer grouping parentheses ONLY when `(` at `start` matches `)` at `end - 1`
/// (i.e. wrapping the ENTIRE expression slice!).
///
/// Crucial invariant: `([null, obj, key]).slice(1)` has `(` matching index 8 != `end - 1`,
/// so it is NEVER unwrapped!
fn strip_enclosing_parens(
    tokens: &[JsTok],
    source: &str,
    mut start: usize,
    mut end: usize,
) -> (usize, usize) {
    while start + 1 < end
        && is_punct(&tokens[start], source, "(")
        && tokens[start].match_idx == Some(end - 1)
    {
        start += 1;
        end -= 1;
    }
    (start, end)
}

#[derive(Debug, Clone)]
enum ExactListForm {
    /// Provably untransformed element list (array literal `[...]`, `Array.of(...)`,
    /// multi-arg `Array(a, b, ...)`, or single-arg `Array.from(exactList)`).
    /// Each entry is a token slice `(start, end)` (empty slice = elided sparse slot).
    Elems(Vec<(usize, usize)>),
    /// Any other expression (`.slice`, `.reverse`, `.concat`, `Array.from(iter, mapFn)`,
    /// 1-arg `Array(n)`, `{ 0: ..., length: 2 }`, ternary, comma expr, variable, etc.).
    Unknown,
}

/// Strict whitelist analyzer: returns `ExactListForm::Elems` ONLY when `tokens[start..end]`
/// is provably an untransformed list of element expressions with exact positional semantics.
/// Returns `ExactListForm::Unknown` on ANY transformation, unknown call, or ambiguity.
fn analyze_exact_list_expr(
    tokens: &[JsTok],
    source: &str,
    start: usize,
    end: usize,
    depth: usize,
) -> ExactListForm {
    if depth > 16 || start >= end {
        return ExactListForm::Unknown;
    }
    let (s, e) = strip_enclosing_parens(tokens, source, start, end);
    if s >= e {
        return ExactListForm::Unknown;
    }

    // Form A: Exact array literal `[ ... ]` spanning the ENTIRE unwrapped slice!
    if is_punct(&tokens[s], source, "[") && tokens[s].match_idx == Some(e - 1) {
        let elems = split_top_level_commas(tokens, source, s + 1, e - 1);
        return ExactListForm::Elems(elems);
    }

    // Form B / C: Exact call `Array.of(...)`, multi-arg `Array(a, b, ...)`, or 1-arg `Array.from(iter)`
    // spanning the ENTIRE unwrapped slice!
    if is_punct(&tokens[e - 1], source, ")") {
        if let Some(lp) = tokens[e - 1].match_idx {
            if lp > s {
                let mut callee_end = lp - 1;
                if is_punct(&tokens[callee_end], source, "?.") {
                    if callee_end == s {
                        return ExactListForm::Unknown;
                    }
                    callee_end -= 1;
                }
                // Callee must start at `s` (rejects `(0, Array.of)(...)` or `new Array(...)`
                // unless strictly `Array.of` / `Array.from` / `Array`!).
                let (cs, ce) = strip_enclosing_parens(tokens, source, s, callee_end + 1);
                if cs < ce {
                    let is_array_bare = cs + 1 == ce
                        && tokens[cs].kind == JsTokKind::Ident
                        && tokens[cs].text(source) == "Array";
                    let array_method: Option<&str> = if !is_array_bare {
                        // Match `Array.of`, `Array.from`, `(Array).of`, `Array["of"]`, etc.
                        extract_callee_name_at(tokens, source, ce - 1).and_then(
                            |(mname, before)| {
                                if !matches!(mname.as_str(), "of" | "from") {
                                    return None;
                                }
                                let recv_end = step_before_member_op(tokens, source, before)?;
                                let (rs, re) =
                                    strip_enclosing_parens(tokens, source, cs, recv_end + 1);
                                if rs + 1 == re
                                    && tokens[rs].kind == JsTokKind::Ident
                                    && tokens[rs].text(source) == "Array"
                                {
                                    Some(if mname == "of" { "of" } else { "from" })
                                } else {
                                    None
                                }
                            },
                        )
                    } else {
                        None
                    };

                    if is_array_bare || array_method == Some("of") {
                        let args = split_top_level_commas(tokens, source, lp + 1, e - 1);
                        // Call expressions cannot contain elided empty slots; `Array(n)` with 1 arg
                        // allocates an n-slot array (unknown static length), so require >= 2 args
                        // for bare `Array(...)` while `Array.of(...)` always has exact length.
                        if args.iter().any(|&(as_, ae)| as_ == ae) {
                            return ExactListForm::Unknown;
                        }
                        if is_array_bare && args.len() < 2 {
                            return ExactListForm::Unknown;
                        }
                        return ExactListForm::Elems(args);
                    }

                    if array_method == Some("from") {
                        let args = split_top_level_commas(tokens, source, lp + 1, e - 1);
                        // ONLY 1-arg non-spread `Array.from(iterable)` preserves element indices;
                        // 2-arg `Array.from(iter, mapFn)` or `Array.from(...x)` fails closed!
                        if args.len() == 1
                            && args[0].0 < args[0].1
                            && !is_punct(&tokens[args[0].0], source, "...")
                        {
                            return analyze_exact_list_expr(
                                tokens,
                                source,
                                args[0].0,
                                args[0].1,
                                depth + 1,
                            );
                        }
                        return ExactListForm::Unknown;
                    }
                }
            }
        }
    }

    ExactListForm::Unknown
}

/// Compute the exact static length of an element sequence (including nested spreads) ONLY when
/// every spread inside it resolves to a provably-exact spread-free / exact-length list.
fn exact_seq_len(
    tokens: &[JsTok],
    source: &str,
    elems: &[(usize, usize)],
    depth: usize,
) -> Option<usize> {
    if depth > 16 {
        return None;
    }
    let mut total = 0usize;
    for &(s, e) in elems {
        if s < e && is_punct(&tokens[s], source, "...") {
            match analyze_exact_list_expr(tokens, source, s + 1, e, depth + 1) {
                ExactListForm::Elems(sub) => {
                    total += exact_seq_len(tokens, source, &sub, depth + 1)?;
                }
                ExactListForm::Unknown => return None,
            }
        } else {
            total += 1;
        }
    }
    Some(total)
}

fn mark_range_protected(protected: &mut [bool], start: usize, end: usize) {
    for slot in &mut protected[start..end] {
        *slot = true;
    }
}

/// Protect all tokens within `elems` that could land at `target_idx` (or `>= target_idx` if
/// an earlier unknown-length spread makes exact index unknown while `min_pos <= target_idx`).
/// Returns `Some(exact_len)` if the entire sequence has a provably exact length, else `None`.
fn protect_seq_at_target(
    tokens: &[JsTok],
    source: &str,
    elems: &[(usize, usize)],
    target_idx: usize,
    protected: &mut [bool],
    depth: usize,
) -> Option<usize> {
    if depth > 16 {
        for &(s, e) in elems {
            mark_range_protected(protected, s, e);
        }
        return None;
    }
    let mut min_pos = 0usize;
    let mut exact = true;
    for &(s, e) in elems {
        if s < e && is_punct(&tokens[s], source, "...") {
            match analyze_exact_list_expr(tokens, source, s + 1, e, depth + 1) {
                ExactListForm::Elems(sub) => {
                    if exact {
                        if min_pos <= target_idx {
                            let sub_len = protect_seq_at_target(
                                tokens,
                                source,
                                &sub,
                                target_idx - min_pos,
                                protected,
                                depth + 1,
                            );
                            if let Some(len) = sub_len {
                                min_pos += len;
                            } else {
                                exact = false;
                            }
                        } else if let Some(len) = exact_seq_len(tokens, source, &sub, depth + 1) {
                            min_pos += len;
                        } else {
                            exact = false;
                        }
                    } else if min_pos <= target_idx {
                        mark_range_protected(protected, s + 1, e);
                    }
                }
                ExactListForm::Unknown => {
                    if min_pos <= target_idx {
                        mark_range_protected(protected, s + 1, e);
                    }
                    exact = false;
                }
            }
        } else {
            if (exact && min_pos == target_idx) || (!exact && min_pos <= target_idx) {
                mark_range_protected(protected, s, e);
            }
            min_pos += 1;
        }
    }
    exact.then_some(min_pos)
}

fn protect_seq_for_target(
    tokens: &[JsTok],
    source: &str,
    elems: &[(usize, usize)],
    target: PropKeyTarget,
    protected: &mut [bool],
) {
    match target {
        PropKeyTarget::Exact(idx) => {
            let _ = protect_seq_at_target(tokens, source, elems, idx, protected, 0);
        }
        PropKeyTarget::AnyUpTo(max_idx) => {
            for idx in 0..=max_idx {
                let _ = protect_seq_at_target(tokens, source, elems, idx, protected, 0);
            }
        }
    }
}

fn protect_apply_for_target(
    tokens: &[JsTok],
    source: &str,
    call_args: &[(usize, usize)],
    array_arg: usize,
    target: PropKeyTarget,
    protected: &mut [bool],
) {
    match target {
        PropKeyTarget::Exact(key_elem) => {
            protect_apply_call(tokens, source, call_args, array_arg, key_elem, protected, 0);
        }
        PropKeyTarget::AnyUpTo(max_elem) => {
            for key_elem in 0..=max_elem {
                protect_apply_call(tokens, source, call_args, array_arg, key_elem, protected, 0);
            }
        }
    }
}

fn shift_prop_key_target(target: PropKeyTarget, delta: usize) -> PropKeyTarget {
    match target {
        PropKeyTarget::Exact(i) => PropKeyTarget::Exact(i + delta),
        PropKeyTarget::AnyUpTo(m) => PropKeyTarget::AnyUpTo(m + delta),
    }
}

/// Protect element `key_elem` inside an `argsArray` expression passed to `.apply` / `Reflect.apply`.
fn protect_apply_args_array(
    tokens: &[JsTok],
    source: &str,
    start: usize,
    end: usize,
    key_elem: usize,
    protected: &mut [bool],
) {
    match analyze_exact_list_expr(tokens, source, start, end, 0) {
        ExactListForm::Elems(elems) => {
            let _ = protect_seq_at_target(tokens, source, &elems, key_elem, protected, 0);
        }
        ExactListForm::Unknown => {
            mark_range_protected(protected, start, end);
        }
    }
}

/// Protect an `.apply`-style call where argument `array_arg` holds an args-array whose
/// `key_elem` slot is a property key (handling spreads at the outer call level too!).
fn protect_apply_call(
    tokens: &[JsTok],
    source: &str,
    call_args: &[(usize, usize)],
    array_arg: usize,
    key_elem: usize,
    protected: &mut [bool],
    depth: usize,
) {
    if depth > 16 {
        for &(s, e) in call_args {
            mark_range_protected(protected, s, e);
        }
        return;
    }
    let mut min_pos = 0usize;
    let mut exact = true;
    for &(s, e) in call_args {
        if s < e && is_punct(&tokens[s], source, "...") {
            match analyze_exact_list_expr(tokens, source, s + 1, e, depth + 1) {
                ExactListForm::Elems(sub) => {
                    if exact && min_pos <= array_arg {
                        protect_apply_call(
                            tokens,
                            source,
                            &sub,
                            array_arg - min_pos,
                            key_elem,
                            protected,
                            depth + 1,
                        );
                    } else if !exact && min_pos <= array_arg {
                        mark_range_protected(protected, s + 1, e);
                    }
                    if let Some(len) = exact_seq_len(tokens, source, &sub, depth + 1) {
                        min_pos += len;
                    } else {
                        exact = false;
                    }
                }
                ExactListForm::Unknown => {
                    if min_pos <= array_arg {
                        mark_range_protected(protected, s + 1, e);
                    }
                    exact = false;
                }
            }
        } else {
            if exact && min_pos == array_arg {
                protect_apply_args_array(tokens, source, s, e, key_elem, protected);
            } else if !exact && min_pos <= array_arg {
                mark_range_protected(protected, s, e);
            }
            min_pos += 1;
        }
    }
}

/// Protect LHS expression immediately preceding an `in` operator (`"k" in obj`, `("k") in obj`,
/// `(flag ? "k" : "o") in obj`, `String("k") in obj`).
fn protect_in_operator_lhs(tokens: &[JsTok], source: &str, in_idx: usize, protected: &mut [bool]) {
    let mut k = in_idx;
    while k > 0 {
        k -= 1;
        let t = &tokens[k];
        if t.kind == JsTokKind::Punct {
            if let Some(open) = t.match_idx {
                if open < k {
                    if is_punct(t, source, "}") && t.is_block_brace {
                        break;
                    }
                    mark_range_protected(protected, open, k + 1);
                    k = open;
                    continue;
                }
            }
            // Stop at binary/statement boundaries with lower or equal precedence than `in`.
            match t.text(source) {
                "." | "?." | "!" | "~" | "+" | "-" => continue,
                _ => break,
            }
        } else if t.kind == JsTokKind::Ident {
            if matches!(
                t.text(source),
                "return"
                    | "throw"
                    | "case"
                    | "yield"
                    | "await"
                    | "const"
                    | "let"
                    | "var"
                    | "else"
                    | "do"
            ) {
                break;
            }
            // Keep walking past `typeof` / `void` / `new` / callee idents.
            continue;
        } else {
            protected[k] = true;
        }
    }
}

/// Compute a per-token boolean protection mask for ALL structural property-key contexts.
fn compute_protected_tokens(tokens: &[JsTok], source: &str) -> Vec<bool> {
    let mut protected = vec![false; tokens.len()];

    for idx in 0..tokens.len() {
        let tok = &tokens[idx];

        // 1. `in` operator LHS protection (also safe for `for (let k in obj)` where LHS is a binding
        //    ident, while protecting `for (; "k" in obj; )` and `("k") in obj`).
        if tok.kind == JsTokKind::Ident
            && tok.text(source) == "in"
            && !(idx > 0 && is_member_dot(&tokens[idx - 1], source))
        {
            protect_in_operator_lhs(tokens, source, idx, &mut protected);
            continue;
        }

        // 2. Member subscripts `obj[...]` and computed property keys `{ [...]: ... }` / `class { [...]; }`
        if is_punct(tok, source, "[") {
            if let Some(close) = tok.match_idx {
                let is_member_subscript = idx > 0
                    && match tokens[idx - 1].kind {
                        JsTokKind::Ident => {
                            (idx >= 2 && is_member_dot(&tokens[idx - 2], source))
                                || !is_expr_prefix_keyword(tokens[idx - 1].text(source))
                        }
                        JsTokKind::Number
                        | JsTokKind::String
                        | JsTokKind::TemplateNoSub
                        | JsTokKind::TemplateTail
                        | JsTokKind::Regex => true,
                        JsTokKind::Punct => match tokens[idx - 1].text(source) {
                            ")" => !tokens[idx - 1].is_control_paren,
                            "]" | "." | "?." => true,
                            "}" => !tokens[idx - 1].is_block_brace,
                            _ => false,
                        },
                        JsTokKind::TemplateHead | JsTokKind::TemplateMid => false,
                    };

                if is_member_subscript {
                    mark_range_protected(&mut protected, idx, close + 1);
                    continue;
                }

                let is_computed_key = if let Some(after) = tokens.get(close + 1) {
                    if after.kind == JsTokKind::Punct
                        && matches!(after.text(source), ":" | "(" | "=")
                    {
                        true
                    } else {
                        let in_class_member_start = idx > 0
                            && match tokens[idx - 1].kind {
                                JsTokKind::Punct => {
                                    matches!(tokens[idx - 1].text(source), "{" | ";" | "}")
                                }
                                JsTokKind::Ident => matches!(
                                    tokens[idx - 1].text(source),
                                    "static" | "accessor" | "get" | "set" | "async"
                                ),
                                _ => false,
                            };
                        in_class_member_start
                            && (after.preceded_by_newline
                                || (after.kind == JsTokKind::Punct
                                    && matches!(after.text(source), ";" | "}")))
                    }
                } else {
                    false
                };

                if is_computed_key {
                    mark_range_protected(&mut protected, idx, close + 1);
                    continue;
                }
            }
        }

        // 3. Property-key API calls (`hasOwn`, `Reflect.*`, `.call`, `.apply`, `.bind(...)()`, `Reflect.apply`)
        if is_punct(tok, source, "(") {
            let Some(rp) = tok.match_idx else {
                continue;
            };
            let Some(mut callee_end) = idx.checked_sub(1) else {
                continue;
            };
            if is_punct(&tokens[callee_end], source, "?.") {
                let Some(prev) = callee_end.checked_sub(1) else {
                    continue;
                };
                callee_end = prev;
            }
            if !is_call_prefix_at(tokens, source, callee_end) {
                continue;
            }

            let call_args = split_top_level_commas(tokens, source, idx + 1, rp);

            // 3a. Direct property-key function call (including arbitrarily chained `.bind(...)`!)
            if let Some(target) = classify_prop_lookup_key_arg_at(tokens, source, callee_end) {
                protect_seq_for_target(tokens, source, &call_args, target, &mut protected);
                continue;
            }

            // 3b. `.call(...)`, `.apply(...)`, `.bind(...)`, `Reflect.apply(...)`, `Function.prototype.call/apply.call(...)`
            let Some((name, before_name)) = extract_callee_name_at(tokens, source, callee_end)
            else {
                continue;
            };
            match name.as_str() {
                "bind" => {
                    if let Some(target_idx) = step_before_member_op(tokens, source, before_name) {
                        if let Some(target) =
                            classify_prop_lookup_key_arg_at(tokens, source, target_idx)
                        {
                            // Protect bound key argument directly inside `.bind(thisArg, ..., key)`.
                            protect_seq_for_target(
                                tokens,
                                source,
                                &call_args,
                                shift_prop_key_target(target, 1),
                                &mut protected,
                            );
                        }
                    }
                }
                "call" => {
                    if let Some(target_idx) = step_before_member_op(tokens, source, before_name) {
                        if let Some(target) =
                            classify_prop_lookup_key_arg_at(tokens, source, target_idx)
                        {
                            protect_seq_for_target(
                                tokens,
                                source,
                                &call_args,
                                shift_prop_key_target(target, 1),
                                &mut protected,
                            );
                        } else if let Some((inner_name, _)) =
                            extract_callee_name_at(tokens, source, target_idx)
                        {
                            // Handle `Function.prototype.call.call(fn, thisArg, ...)` and
                            // `Function.prototype.apply.call(fn, thisArg, argsArray)`.
                            if let Some(&(fn_s, fn_e)) = call_args.first() {
                                if fn_s < fn_e && !is_punct(&tokens[fn_s], source, "...") {
                                    if let Some(target) =
                                        classify_prop_lookup_key_arg_at(tokens, source, fn_e - 1)
                                    {
                                        if inner_name == "call" {
                                            protect_seq_for_target(
                                                tokens,
                                                source,
                                                &call_args,
                                                shift_prop_key_target(target, 2),
                                                &mut protected,
                                            );
                                        } else if inner_name == "apply" {
                                            protect_apply_for_target(
                                                tokens,
                                                source,
                                                &call_args,
                                                2,
                                                target,
                                                &mut protected,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                "apply" => {
                    if let Some(target_idx) = step_before_member_op(tokens, source, before_name) {
                        if is_ident_at_unwrapped(tokens, source, target_idx, "Reflect") {
                            // `Reflect.apply(fn, thisArg, argsArray)`
                            if let Some(&(fn_s, fn_e)) = call_args.first() {
                                if fn_s < fn_e {
                                    if is_punct(&tokens[fn_s], source, "...") {
                                        for &(s, e) in &call_args {
                                            mark_range_protected(&mut protected, s, e);
                                        }
                                    } else if let Some(target) =
                                        classify_prop_lookup_key_arg_at(tokens, source, fn_e - 1)
                                    {
                                        protect_apply_for_target(
                                            tokens,
                                            source,
                                            &call_args,
                                            2,
                                            target,
                                            &mut protected,
                                        );
                                    } else if let Some((fn_m, fn_before)) =
                                        extract_callee_name_at(tokens, source, fn_e - 1)
                                    {
                                        // `Reflect.apply(Object.hasOwn.call, Object.hasOwn, [Object, obj, key])`
                                        if fn_m == "call" {
                                            if let Some(orig) =
                                                step_before_member_op(tokens, source, fn_before)
                                            {
                                                if let Some(target) =
                                                    classify_prop_lookup_key_arg_at(
                                                        tokens, source, orig,
                                                    )
                                                {
                                                    protect_apply_for_target(
                                                        tokens,
                                                        source,
                                                        &call_args,
                                                        2,
                                                        shift_prop_key_target(target, 1),
                                                        &mut protected,
                                                    );
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        } else if let Some(target) =
                            classify_prop_lookup_key_arg_at(tokens, source, target_idx)
                        {
                            protect_apply_for_target(
                                tokens,
                                source,
                                &call_args,
                                1,
                                target,
                                &mut protected,
                            );
                        } else if let Some((inner_m, inner_before)) =
                            extract_callee_name_at(tokens, source, target_idx)
                        {
                            // `fn.call.apply(fn, [thisArg, ...args])`
                            if inner_m == "call" {
                                if let Some(orig) =
                                    step_before_member_op(tokens, source, inner_before)
                                {
                                    if let Some(target) =
                                        classify_prop_lookup_key_arg_at(tokens, source, orig)
                                    {
                                        protect_apply_for_target(
                                            tokens,
                                            source,
                                            &call_args,
                                            1,
                                            shift_prop_key_target(target, 1),
                                            &mut protected,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }

    protected
}

fn should_skip_by_local_context(
    tokens: &[JsTok],
    source: &str,
    idx: usize,
    extra_structural_props: &[&str],
) -> bool {
    let prev = idx.checked_sub(1).and_then(|i| tokens.get(i));
    let prev2 = idx.checked_sub(2).and_then(|i| tokens.get(i));
    let prev3 = idx.checked_sub(3).and_then(|i| tokens.get(i));
    let next = tokens.get(idx + 1);

    // 1. Skip `import "..."`, `from "..."`, `case "..."`, `typeof "..."` (not after `.`/`?.`).
    if let Some(p) = prev {
        if p.kind == JsTokKind::Ident
            && !(idx >= 2 && is_member_dot(&tokens[idx - 2], source))
            && matches!(p.text(source), "from" | "import" | "case" | "typeof")
        {
            return true;
        }
    }

    // 2. Skip `require("...")` and `import("...")`.
    if let (Some(p), Some(p2)) = (prev, prev2) {
        if is_punct(p, source, "(")
            && p2.kind == JsTokKind::Ident
            && matches!(p2.text(source), "require" | "import")
        {
            return true;
        }
    }

    // 3. Skip equality/inequality logic comparisons on EITHER side (`x === "Quit"` or `"Quit" === x`).
    if let Some(p) = prev {
        if p.kind == JsTokKind::Punct && matches!(p.text(source), "===" | "!==" | "==" | "!=") {
            return true;
        }
    }
    if let Some(n) = next {
        if n.kind == JsTokKind::Punct && matches!(n.text(source), "===" | "!==" | "==" | "!=") {
            return true;
        }
    }

    // 4. Skip structural property values (`role: "..."`, `"role": "..."`, `obj.role = "..."`, `obj["role"] = "..."`).
    if let (Some(p), Some(p2)) = (prev, prev2) {
        if p.kind == JsTokKind::Punct && matches!(p.text(source), ":" | "=") {
            if p2.kind == JsTokKind::Ident
                && is_structural_property_name(p2.text(source), extra_structural_props)
            {
                return true;
            }
            if let Some(decoded) = decode_js_string_token(p2, source) {
                if is_structural_property_name(&decoded, extra_structural_props) {
                    return true;
                }
            }
        }
    }
    if let (Some(p), Some(p2), Some(p3)) = (prev, prev2, prev3) {
        if is_punct(p, source, "=") && is_punct(p2, source, "]") {
            if let Some(decoded) = decode_js_string_token(p3, source) {
                if is_structural_property_name(&decoded, extra_structural_props) {
                    return true;
                }
            }
        }
    }

    // 5. Skip object literal property keys `{ "New Thread": value }` while allowing ternaries
    //    `cond ? "New Thread" : "Quit Codex"`.
    if let Some(n) = next {
        if is_punct(n, source, ":") {
            let is_obj_key_pos = prev.is_some_and(|p| {
                p.kind == JsTokKind::Punct && matches!(p.text(source), "{" | "," | ";")
            });
            if is_obj_key_pos {
                return true;
            }
        }
    }

    false
}

/// Lexically and structurally scan JS source and safely replace only non-structural string
/// literals present in `dictionary`.
pub fn patch_js_menu_literals_with_options(
    source: &str,
    dictionary: &BTreeMap<String, String>,
    options: &JsPatchOptions<'_>,
) -> (JsLiteralPatchStats, String) {
    let mut stats = JsLiteralPatchStats::default();
    if dictionary.is_empty() || source.is_empty() {
        return (stats, source.to_string());
    }

    let target_values: HashSet<&str> = dictionary.values().map(String::as_str).collect();
    let tokens = tokenize_js(source);
    let protected = compute_protected_tokens(&tokens, source);

    let mut edits: Vec<(usize, usize, String)> = Vec::new();

    for (idx, tok) in tokens.iter().enumerate() {
        if tok.in_template_expr
            || !tok.closed
            || !matches!(tok.kind, JsTokKind::String | JsTokKind::TemplateNoSub)
        {
            continue;
        }
        let Some(decoded) = decode_js_string_token(tok, source) else {
            continue;
        };

        if let Some(translation) = dictionary.get(&decoded) {
            let ctx_start = source.floor_char_boundary(tok.start.saturating_sub(64));
            let preceding_ctx = &source[ctx_start..tok.start];
            let is_skipped = protected[idx]
                || is_pure_lowercase_identifier(&decoded)
                || PROTECTED_JS_LITERALS.contains(&decoded.trim())
                || options
                    .extra_skip_literal
                    .is_some_and(|pred| pred(&decoded, preceding_ctx))
                || should_skip_by_local_context(
                    &tokens,
                    source,
                    idx,
                    options.extra_structural_props,
                );
            if is_skipped {
                stats.skipped_trap_count += 1;
            } else {
                let quote = source.as_bytes()[tok.start] as char;
                if let Some(encoded) = encode_js_string(translation, quote) {
                    edits.push((tok.start, tok.end, encoded));
                    stats.replaced_count += 1;
                }
            }
        } else if target_values.contains(decoded.as_str()) {
            let is_skipped = protected[idx]
                || should_skip_by_local_context(
                    &tokens,
                    source,
                    idx,
                    options.extra_structural_props,
                );
            if !is_skipped {
                stats.already_localized_count += 1;
            }
        }
    }

    if edits.is_empty() {
        return (stats, source.to_string());
    }

    let mut out = String::with_capacity(source.len() + 64);
    let mut cursor = 0usize;
    for (start, end, replacement) in edits {
        out.push_str(&source[cursor..start]);
        out.push_str(&replacement);
        cursor = end;
    }
    out.push_str(&source[cursor..]);
    (stats, out)
}
