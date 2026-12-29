//! Shared ECMAScript AST-driven JS string literal patcher for Codex & Claude Desktop.
//!
//! Uses a single complete `oxc_parser` (ECMAScript + JSX) AST visitor with a three-state
//! `VisitMode` (`Preserve` | `Translate` | `Protected`) and positive UI-role allowlist:
//! - Unknown/ambiguous string roles (including local variables like `const key = "Quit Claude";
//!   obj[key]`) default to `Preserve` and are never rewritten.
//! - Only confirmed UI text value positions (`label`, `title`, `caption`, `hint`, `children`,
//!   `buttons`, UI getter returns, JSX text/UI attributes, `React.createElement` children,
//!   `.setTitle`/`.setToolTip`/`.setBadgeLabel`/`.setAttribute` UI attrs) enter `Translate`.
//! - Sticky `Protected` marks module specifiers, directives, object/class property & method names
//!   (static and computed, including quoted object methods `{ "Quit Claude"() {} }`), destructuring
//!   keys, computed member accesses (including `(class { ... })["k"]`), comparisons &
//!   `in`/`instanceof`, `switch` case tests, `typeof`, tagged templates, `require`/`RegExp`/
//!   `Function`, structural properties, and reflection key arguments (across all statements
//!   including `try`/`catch`/`finally` and `switch`, plus `.call`/`.apply`/`.bind`/`Reflect.apply`
//!   and array transforms).
//! - Fails closed on unparseable JS.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use compact_str::CompactString;
use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_parser::Parser;
use oxc_span::SourceType;
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};
use serde::{Deserialize, Serialize};
use smallvec::SmallVec;

use crate::js_module_resolver::{
    extract_pkg_name_from_specifier, is_node_builtin_specifier, join_archive_path,
    node_modules_pkg_of_archive_path, normalize_archive_rel_path, package_json_type_is_module,
    resolve_relative_url_to_archive_path, ArchiveModuleIndex, OrderedJson, ResolveOutcome,
};
use crate::PROTECTED_JS_LITERALS;

#[derive(ts_rs::TS, Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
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

pub type SkipLiteral<'a> = dyn Fn(&str, &str) -> bool + 'a;

#[derive(Default)]
pub struct JsPatchOptions<'a> {
    pub extra_structural_props: &'a [&'a str],
    pub extra_skip_literal: Option<&'a SkipLiteral<'a>>,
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

fn is_structural_property_name(lower: &str, extra: &[&str]) -> bool {
    matches!(
        lower,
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
            | "accelerator"
    ) || lower.ends_with("icon")
        || lower.ends_with("iconname")
        || extra.contains(&lower)
}

/// Positive allowlist of confirmed UI-text object/JSX property names.
/// Any property NOT in this allowlist (and any unknown-role expression such as bare local
/// variables `const key = "Quit Claude"; obj[key]`) defaults to `VisitMode::Preserve`.
fn is_ui_text_property_name(lower: &str) -> bool {
    matches!(
        lower,
        "label"
            | "sublabel"
            | "tooltip"
            | "title"
            | "subtitle"
            | "message"
            | "detail"
            | "caption"
            | "hint"
            | "placeholder"
            | "description"
            | "helpertext"
            | "emptytext"
            | "loadingtext"
            | "errortext"
            | "confirmtext"
            | "canceltext"
            | "ctatext"
            | "buttonlabel"
            | "checkboxlabel"
            | "cancellabel"
            | "oklabel"
            | "confirmlabel"
            | "buttons"
            | "children"
            | "text"
            | "textcontent"
            | "innertext"
            | "heading"
            | "header"
            | "footer"
            | "summary"
            | "content"
            | "arialabel"
            | "aria-label"
            | "ariadescription"
            | "aria-description"
            | "defaultmessage"
            | "prompt"
    )
}

fn encode_js_string(value: &str, quote: char) -> Option<String> {
    let mut out = String::with_capacity(value.len() + 2);
    out.push(quote);
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            c if c == quote => {
                out.push('\\');
                out.push(quote);
            }
            '$' if quote == '`' => out.push_str("\\$"),
            other => out.push(other),
        }
    }
    out.push(quote);
    Some(out)
}

mod module_guard;
pub use module_guard::calls_module_export;

/// Validate the emitted bytes under the original loader, never by trying a
/// more permissive fallback after a parse error. Browser module chunks with
/// ambiguous .js names retain the module syntax detected in the stock text.
pub fn validate_archive_script(
    path: &str,
    package_module: Option<bool>,
    original: Option<&str>,
    emitted: &str,
) -> bool {
    let mut allocator = Allocator::default();
    let kind = match path.rsplit('.').next() {
        Some("mjs") => SourceType::mjs(),
        Some("classic") => SourceType::script(),
        Some("cjs") => SourceType::cjs(),
        _ if package_module == Some(true) => SourceType::mjs(),
        _ if package_module == Some(false) => SourceType::cjs(),
        _ => {
            let pre = Parser::new(
                &allocator,
                original.unwrap_or(emitted),
                SourceType::unambiguous(),
            )
            .parse();
            if pre.program.source_type.is_module() {
                SourceType::mjs()
            } else {
                SourceType::cjs()
            }
        }
    };
    allocator.reset();
    let post = Parser::new(&allocator, emitted, kind).parse();
    !post.fatal_error
        && post.diagnostics.is_empty()
        && post.program.source_type.is_module() == kind.is_module()
        && if kind.is_module() {
            module_guard::no_extra_globals(original, &post.program)
        } else {
            !has_esm_syntax(&post.program)
        }
}
fn parse_js<'a>(allocator: &'a Allocator, source: &'a str) -> Option<Program<'a>> {
    for source_type in [
        SourceType::mjs().with_jsx(true),
        SourceType::cjs().with_jsx(true),
        SourceType::script().with_jsx(true),
    ] {
        let ret = Parser::new(allocator, source, source_type).parse();
        if !ret.fatal_error && ret.diagnostics.is_empty() {
            return Some(ret.program);
        }
    }
    None
}

// Keep the common small-file arena warm without retaining a large bundle's
// high-water allocation throughout the rest of the archive.
fn recycle_arena(allocator: &mut Allocator) {
    if allocator.capacity() > 4 * 1024 * 1024 {
        *allocator = Allocator::default();
    } else {
        allocator.reset();
    }
}

fn has_typescript_extension(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".tsx", ".ts", ".mts", ".cts"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

fn parse_js_for_path<'a>(
    allocator: &'a Allocator,
    path: &str,
    source: &'a str,
) -> Option<Program<'a>> {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".tsx") {
        for source_type in [SourceType::tsx(), SourceType::ts()] {
            let ret = Parser::new(allocator, source, source_type).parse();
            if !ret.fatal_error && ret.diagnostics.is_empty() {
                return Some(ret.program);
            }
        }
    } else if lower.ends_with(".ts") || lower.ends_with(".mts") || lower.ends_with(".cts") {
        for source_type in [SourceType::ts(), SourceType::tsx()] {
            let ret = Parser::new(allocator, source, source_type).parse();
            if !ret.fatal_error && ret.diagnostics.is_empty() {
                return Some(ret.program);
            }
        }
    }
    parse_js(allocator, source)
}

fn unwrap_expr<'a, 'b>(mut expr: &'b Expression<'a>) -> &'b Expression<'a> {
    loop {
        match expr {
            Expression::ParenthesizedExpression(p) => expr = &p.expression,
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(_) => return expr,
                ChainElement::TSNonNullExpression(t) => expr = &t.expression,
                ChainElement::ComputedMemberExpression(_)
                | ChainElement::StaticMemberExpression(_)
                | ChainElement::PrivateFieldExpression(_) => return expr,
            },
            Expression::SequenceExpression(seq) => {
                if let Some(last) = seq.expressions.last() {
                    expr = last;
                } else {
                    return expr;
                }
            }
            Expression::TSAsExpression(t) => expr = &t.expression,
            Expression::TSSatisfiesExpression(t) => expr = &t.expression,
            Expression::TSNonNullExpression(t) => expr = &t.expression,
            Expression::TSTypeAssertion(t) => expr = &t.expression,
            _ => return expr,
        }
    }
}

fn static_string_of_expr<'a>(expr: &Expression<'a>) -> Option<&'a str> {
    match unwrap_expr(expr) {
        Expression::StringLiteral(s) => s.value.as_str(),
        Expression::TemplateLiteral(t) if t.expressions.is_empty() && t.quasis.len() == 1 => {
            t.quasis[0].value.cooked.as_ref().and_then(|c| c.as_str())
        }
        _ => None,
    }
}

fn static_prop_key_of_expr(expr: &Expression<'_>) -> Option<String> {
    if let Some(s) = static_string_of_expr(expr) {
        return Some(s.to_owned());
    }
    if let Expression::NumericLiteral(n) = unwrap_expr(expr) {
        if n.value.is_finite() && n.value >= 0.0 && n.value.fract() == 0.0 {
            return Some((n.value as u64).to_string());
        }
    }
    None
}

fn module_export_name_str<'a>(name: &'a ModuleExportName<'a>) -> Option<&'a str> {
    match name {
        ModuleExportName::IdentifierName(id) => Some(id.name.as_str()),
        ModuleExportName::IdentifierReference(id) => Some(id.name.as_str()),
        ModuleExportName::StringLiteral(s) => s.value.as_str(),
    }
}

fn static_member_parts<'a, 'b>(expr: &'b Expression<'a>) -> Option<(&'b Expression<'a>, &'a str)> {
    let expr = unwrap_expr(expr);
    match expr {
        Expression::StaticMemberExpression(m) => Some((&m.object, m.property.name.as_str())),
        Expression::ComputedMemberExpression(m) => {
            let name = static_string_of_expr(&m.expression)?;
            Some((&m.object, name))
        }
        Expression::ChainExpression(c) => match &c.expression {
            ChainElement::StaticMemberExpression(m) => Some((&m.object, m.property.name.as_str())),
            ChainElement::ComputedMemberExpression(m) => {
                let name = static_string_of_expr(&m.expression)?;
                Some((&m.object, name))
            }
            _ => None,
        },
        _ => None,
    }
}

fn unwrap_call_expr<'a, 'b>(expr: &'b Expression<'a>) -> Option<&'b CallExpression<'a>> {
    let expr = unwrap_expr(expr);
    match expr {
        Expression::CallExpression(c) => Some(c),
        Expression::ChainExpression(c) => match &c.expression {
            ChainElement::CallExpression(call) => Some(call),
            _ => None,
        },
        _ => None,
    }
}

fn is_ident_expr(expr: &Expression<'_>, name: &str) -> bool {
    matches!(unwrap_expr(expr), Expression::Identifier(id) if id.name.as_str() == name)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PropKeyTarget {
    Exact(usize),
    All,
    None,
}

impl PropKeyTarget {
    fn shift_forward(self, delta: usize) -> Self {
        match self {
            PropKeyTarget::Exact(i) => PropKeyTarget::Exact(i.saturating_add(delta)),
            PropKeyTarget::All => PropKeyTarget::All,
            PropKeyTarget::None => PropKeyTarget::None,
        }
    }

    fn consume_leading(self, count: usize) -> Self {
        match self {
            PropKeyTarget::Exact(i) => {
                if i < count {
                    PropKeyTarget::None
                } else {
                    PropKeyTarget::Exact(i - count)
                }
            }
            PropKeyTarget::All => PropKeyTarget::All,
            PropKeyTarget::None => PropKeyTarget::None,
        }
    }
}

fn classify_reflection_method_name(name: &str) -> Option<PropKeyTarget> {
    match name {
        "hasOwnProperty" | "propertyIsEnumerable" => Some(PropKeyTarget::Exact(0)),
        "hasOwn"
        | "getOwnPropertyDescriptor"
        | "defineProperty"
        | "has"
        | "get"
        | "set"
        | "deleteProperty" => Some(PropKeyTarget::Exact(1)),
        _ => None,
    }
}

fn is_reflection_receiver_for(obj: &Expression<'_>, method: &str) -> bool {
    match method {
        "hasOwnProperty" | "propertyIsEnumerable" => true,
        "hasOwn" | "getOwnPropertyDescriptor" | "defineProperty" => {
            if is_ident_expr(obj, "Object") {
                return true;
            }
            // `Reflect.defineProperty` / `Reflect.getOwnPropertyDescriptor`
            if method != "hasOwn" && is_ident_expr(obj, "Reflect") {
                return true;
            }
            false
        }
        "has" | "get" | "set" | "deleteProperty" => is_ident_expr(obj, "Reflect"),
        _ => false,
    }
}

/// Resolve the argument index carrying the property key for a reflection function expression,
/// unwrapping arbitrary `.bind(...)` chains (e.g. `Object.hasOwn.bind(null, obj)` -> key at arg 0).
fn classify_reflection_fn<'a>(expr: &Expression<'a>) -> Option<PropKeyTarget> {
    let expr = unwrap_expr(expr);

    // Chained `.bind(...)`: `fn.bind(thisArg, arg0, ...)` shifts the remaining key arg left.
    if let Some(call) = unwrap_call_expr(expr) {
        if let Some((target_obj, "bind")) = static_member_parts(&call.callee) {
            let inner = classify_reflection_fn(target_obj)?;
            let bound_count = exact_call_arg_count(&call.arguments);
            return Some(match bound_count {
                Some(n) => inner.consume_leading(n.saturating_sub(1)),
                None => PropKeyTarget::All,
            });
        }
        return None;
    }

    let (obj, method) = static_member_parts(expr)?;
    if is_reflection_receiver_for(obj, method) {
        return classify_reflection_method_name(method);
    }
    None
}

fn static_usize_of_expr(expr: &Expression<'_>) -> Option<usize> {
    match unwrap_expr(expr) {
        Expression::NumericLiteral(n) => {
            if n.value.is_finite() && n.value >= 0.0 && n.value.fract() == 0.0 {
                Some(n.value as usize)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn static_isize_of_expr(expr: &Expression<'_>) -> Option<isize> {
    match unwrap_expr(expr) {
        Expression::NumericLiteral(n) => {
            if n.value.is_finite() && n.value.fract() == 0.0 {
                Some(n.value as isize)
            } else {
                None
            }
        }
        Expression::UnaryExpression(u) if u.operator == UnaryOperator::UnaryNegation => {
            static_usize_of_expr(&u.argument).map(|v| -(v as isize))
        }
        _ => None,
    }
}

fn resolve_slice_index(idx: isize, len: usize) -> usize {
    if idx < 0 {
        len.saturating_sub(idx.unsigned_abs())
    } else {
        (idx as usize).min(len)
    }
}

enum ResolvedElements<'a, 'b> {
    Exact(Vec<Option<&'b Expression<'a>>>),
    Unknown,
}

fn exact_call_arg_count(args: &[Argument<'_>]) -> Option<usize> {
    let mut total = 0usize;
    for arg in args {
        match arg {
            Argument::SpreadElement(sp) => match resolve_array_like_elements(&sp.argument) {
                ResolvedElements::Exact(elems) => total = total.checked_add(elems.len())?,
                ResolvedElements::Unknown => return None,
            },
            _ => total += 1,
        }
    }
    Some(total)
}

/// Statically resolve array-like expressions passed to `.apply(..., argsArray)` or `...spread`
/// (`[a, b]`, `Array.of(a, b)`, `[a].concat(b)`, `([null, a, b]).slice(1)`, `[b, a].reverse()`,
/// `{ 0: a, 1: b, length: 2 }`). Returns `Unknown` (triggering fail-closed protection) for any
/// dynamic or opaque array-like construct such as `Array.from(iter, mapFn)` or custom builders.
fn resolve_array_like_elements<'a, 'b>(expr: &'b Expression<'a>) -> ResolvedElements<'a, 'b> {
    let expr = unwrap_expr(expr);
    match expr {
        Expression::ArrayExpression(arr) => {
            let mut out = Vec::with_capacity(arr.elements.len());
            for elem in &arr.elements {
                match elem {
                    ArrayExpressionElement::Elision(_) => out.push(None),
                    ArrayExpressionElement::SpreadElement(sp) => {
                        match resolve_array_like_elements(&sp.argument) {
                            ResolvedElements::Exact(inner) => out.extend(inner),
                            ResolvedElements::Unknown => return ResolvedElements::Unknown,
                        }
                    }
                    other => out.push(other.as_expression()),
                }
            }
            ResolvedElements::Exact(out)
        }
        Expression::ObjectExpression(obj) => {
            let mut len_opt: Option<usize> = None;
            let mut indexed: BTreeMap<usize, &'b Expression<'a>> = BTreeMap::new();
            for prop in &obj.properties {
                let ObjectPropertyKind::ObjectProperty(p) = prop else {
                    return ResolvedElements::Unknown;
                };
                if p.method || p.kind != PropertyKind::Init {
                    return ResolvedElements::Unknown;
                }
                let Some(key_name) = p.key.static_name() else {
                    return ResolvedElements::Unknown;
                };
                let Some(key_str) = key_name.as_str() else {
                    return ResolvedElements::Unknown;
                };
                if key_str == "length" {
                    len_opt = static_usize_of_expr(&p.value);
                } else if let Ok(idx) = key_str.parse::<usize>() {
                    indexed.insert(idx, &p.value);
                }
            }
            let Some(len) = len_opt else {
                return ResolvedElements::Unknown;
            };
            if len > 64 {
                return ResolvedElements::Unknown;
            }
            let mut out = vec![None; len];
            for (idx, val) in indexed {
                if idx < len {
                    out[idx] = Some(val);
                }
            }
            ResolvedElements::Exact(out)
        }
        _ => {
            let Some(call) = unwrap_call_expr(expr) else {
                return ResolvedElements::Unknown;
            };
            let Some((recv, method)) = static_member_parts(&call.callee) else {
                return ResolvedElements::Unknown;
            };
            match method {
                "of" if is_ident_expr(recv, "Array") => {
                    let mut out = Vec::new();
                    for arg in &call.arguments {
                        match arg {
                            Argument::SpreadElement(sp) => {
                                match resolve_array_like_elements(&sp.argument) {
                                    ResolvedElements::Exact(inner) => out.extend(inner),
                                    ResolvedElements::Unknown => return ResolvedElements::Unknown,
                                }
                            }
                            other => out.push(other.as_expression()),
                        }
                    }
                    ResolvedElements::Exact(out)
                }
                "concat" => {
                    let ResolvedElements::Exact(mut base) = resolve_array_like_elements(recv)
                    else {
                        return ResolvedElements::Unknown;
                    };
                    for arg in &call.arguments {
                        match arg {
                            Argument::SpreadElement(_) => return ResolvedElements::Unknown,
                            other => {
                                let Some(e) = other.as_expression() else {
                                    return ResolvedElements::Unknown;
                                };
                                match resolve_array_like_elements(e) {
                                    ResolvedElements::Exact(inner) => base.extend(inner),
                                    ResolvedElements::Unknown => base.push(Some(e)),
                                }
                            }
                        }
                    }
                    ResolvedElements::Exact(base)
                }
                "slice" => {
                    let ResolvedElements::Exact(base) = resolve_array_like_elements(recv) else {
                        return ResolvedElements::Unknown;
                    };
                    if call.arguments.iter().any(|a| a.is_spread()) {
                        return ResolvedElements::Unknown;
                    }
                    let start = match call.arguments.first().and_then(|a| a.as_expression()) {
                        None => 0,
                        Some(e) => match static_isize_of_expr(e) {
                            Some(n) => resolve_slice_index(n, base.len()),
                            None => return ResolvedElements::Unknown,
                        },
                    };
                    let end = match call.arguments.get(1).and_then(|a| a.as_expression()) {
                        None => base.len(),
                        Some(e) => match static_isize_of_expr(e) {
                            Some(n) => resolve_slice_index(n, base.len()),
                            None => return ResolvedElements::Unknown,
                        },
                    };
                    if start >= end {
                        ResolvedElements::Exact(Vec::new())
                    } else {
                        ResolvedElements::Exact(base[start..end].to_vec())
                    }
                }
                "reverse" if call.arguments.is_empty() => {
                    let ResolvedElements::Exact(mut base) = resolve_array_like_elements(recv)
                    else {
                        return ResolvedElements::Unknown;
                    };
                    base.reverse();
                    ResolvedElements::Exact(base)
                }
                _ => ResolvedElements::Unknown,
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VisitMode {
    /// Unknown / ambiguous syntax role (bare local vars, bare array items, arbitrary call args,
    /// return values, etc.): preserve string literals untouched while still inspecting nested
    /// confirmed UI object/JSX slots.
    Preserve,
    /// Confirmed UI text value position (`label:`, `title:`, `caption:`, `hint:`, `children:`,
    /// `buttons:`, JSX UI attributes/children, `createElement` children, UI setter calls):
    /// translate dictionary hits (unless protected).
    Translate,
    /// Hard-protected syntactic sink (property keys, computed member subscripts, comparisons,
    /// `in`/`instanceof`, `switch case`, `typeof`, `require`/`RegExp`/`Function`, structural
    /// props, and property-key arguments of reflection APIs): STICKY — never transitions back to
    /// `Translate` even for nested `{ label: "..." }` expressions.
    Protected,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SpanDecision {
    ProtectedTrap,
    ProtectedNonDict,
    PreserveTrap,
    Translate(String),
    AlreadyLocalized,
}

/// Positions of direct string-valued UI properties, for adapters which have
/// independently verified the complete build and reviewed its consumers.
pub struct DisplayLiteral {
    pub start: usize,
    pub end: usize,
    pub source: String,
    pub message_id: Option<String>,
}

fn collect_display_literals(obj: &ObjectExpression<'_>, out: &mut Vec<DisplayLiteral>) {
    let mut message_id = None;
    let mut message = None;
    for prop in &obj.properties {
        let ObjectPropertyKind::ObjectProperty(p) = prop else {
            continue;
        };
        let (PropertyKey::StaticIdentifier(key), Expression::StringLiteral(literal)) =
            (&p.key, &p.value)
        else {
            continue;
        };
        let Some(value) = literal.value.as_str() else {
            continue;
        };
        let display = || DisplayLiteral {
            start: literal.span.start as usize,
            end: literal.span.end as usize,
            source: value.to_owned(),
            message_id: None,
        };
        match key.name.as_str() {
            "label" | "title" | "menuTitle" => out.push(display()),
            "id" | "messageId" => message_id = Some(value),
            "defaultMessage" => message = Some(display()),
            _ => {}
        }
    }
    if let (Some(mut field), Some(id)) = (message, message_id) {
        field.message_id = Some(id.to_owned());
        out.push(field);
    }
}

/// This is a read-only inventory. Unrecognized builds must still use the
/// archive-wide key-taint analysis, as property names alone do not imply safety.
pub fn display_literals(source: &str) -> Vec<DisplayLiteral> {
    let allocator = Allocator::default();
    let Some(program) = parse_js(&allocator, source) else {
        return Vec::new();
    };
    let dictionary = LiteralIndex::default();
    let options = JsPatchOptions::default();
    let mut visitor = AstPatcher::new(source, &dictionary, &options);
    visitor.display_fields = Some(Vec::new());
    visitor.visit_program(&program);
    visitor.display_fields.unwrap_or_default()
}

// One lookup per literal for the whole archive. Source entries take precedence
// over already-localized values if the same string occurs in both roles.
#[derive(Default)]
struct LiteralIndex<'a> {
    by_text: HashMap<&'a str, usize>,
    // Stable numbering follows the ordered dictionary. Cached scans only
    // retain indices. Literal text and translations live in this batch.
    entries: Vec<(&'a str, Option<&'a str>)>,
}

fn index_literals(dictionary: &BTreeMap<String, String>) -> LiteralIndex<'_> {
    let mut by_text = HashMap::with_capacity(dictionary.len() * 2);
    let mut entries = Vec::with_capacity(dictionary.len() * 2);
    for (source, target) in dictionary {
        let slot = *by_text.entry(source.as_str()).or_insert_with(|| {
            entries.push((source.as_str(), None));
            entries.len() - 1
        });
        entries[slot].1 = Some(target.as_str());
        by_text.entry(target.as_str()).or_insert_with(|| {
            entries.push((target.as_str(), None));
            entries.len() - 1
        });
    }
    LiteralIndex { by_text, entries }
}

#[derive(Clone, Copy)]
struct LiteralEvent {
    start: u32,
    end: u32,
    mode: VisitMode,
    // Unknown protected spans also participate in sticky trap resolution.
    slot: u32,
}

struct AstPatcher<'a, 'opt> {
    source: &'a str,
    dictionary: &'opt LiteralIndex<'opt>,
    options: &'opt JsPatchOptions<'opt>,
    decisions: BTreeMap<(u32, u32), SpanDecision>,
    events: Option<Vec<LiteralEvent>>,
    display_fields: Option<Vec<DisplayLiteral>>,
}

impl<'a, 'opt> AstPatcher<'a, 'opt> {
    fn new(
        source: &'a str,
        dictionary: &'opt LiteralIndex<'opt>,
        options: &'opt JsPatchOptions<'opt>,
    ) -> Self {
        Self {
            source,
            dictionary,
            options,
            decisions: BTreeMap::new(),
            events: None,
            display_fields: None,
        }
    }

    fn record_candidate(&mut self, span_start: u32, span_end: u32, decoded: &str, mode: VisitMode) {
        let slot = self.dictionary.by_text.get(decoded).copied();
        if slot.is_none() && mode != VisitMode::Protected {
            return;
        }
        if let Some(events) = &mut self.events {
            // Collection is only enabled for dictionaries with < u32::MAX entries.
            events.push(LiteralEvent {
                start: span_start,
                end: span_end,
                mode,
                slot: slot.map_or(u32::MAX, |i| i as u32),
            });
            return;
        }
        self.apply_candidate(span_start, span_end, slot, mode);
    }

    fn apply_candidate(
        &mut self,
        span_start: u32,
        span_end: u32,
        slot: Option<usize>,
        mode: VisitMode,
    ) {
        let start = span_start as usize;
        let end = span_end as usize;
        if start >= end || end > self.source.len() {
            return;
        }
        let key = (span_start, span_end);
        // `Protected` is strictly absorbing — once any path marks a span `Protected`, it can
        // NEVER be upgraded to `Translate` or `AlreadyLocalized`!
        if matches!(
            self.decisions.get(&key),
            Some(SpanDecision::ProtectedTrap | SpanDecision::ProtectedNonDict)
        ) {
            return;
        }

        let entry = slot.map(|i| self.dictionary.entries[i]);
        if mode == VisitMode::Protected {
            if matches!(entry, Some((_, Some(_)))) {
                self.decisions.insert(key, SpanDecision::ProtectedTrap);
            } else {
                self.decisions.insert(key, SpanDecision::ProtectedNonDict);
            }
            return;
        }

        if let Some((decoded, Some(translation))) = entry {
            if mode == VisitMode::Preserve {
                self.decisions
                    .entry(key)
                    .or_insert(SpanDecision::PreserveTrap);
                return;
            }
            let ctx_start = self.source.floor_char_boundary(start.saturating_sub(64));
            let preceding_ctx = &self.source[ctx_start..start];
            let is_skipped = is_pure_lowercase_identifier(decoded)
                || PROTECTED_JS_LITERALS.contains(&decoded.trim())
                || self
                    .options
                    .extra_skip_literal
                    .is_some_and(|pred| pred(decoded, preceding_ctx));
            if is_skipped {
                self.decisions.insert(key, SpanDecision::ProtectedTrap);
            } else {
                let quote = self.source.as_bytes()[start] as char;
                if matches!(quote, '"' | '\'' | '`') {
                    if let Some(encoded) = encode_js_string(translation, quote) {
                        self.decisions.insert(key, SpanDecision::Translate(encoded));
                    }
                }
            }
        } else if mode == VisitMode::Translate && entry.is_some() {
            self.decisions
                .entry(key)
                .or_insert(SpanDecision::AlreadyLocalized);
        }
    }

    fn finalize(self) -> (JsLiteralPatchStats, Vec<(usize, usize, String)>) {
        let mut stats = JsLiteralPatchStats::default();
        // BTreeMap order survives retain(), so both patch emitters can walk forward.
        let mut edits = Vec::new();
        for ((start, end), decision) in self.decisions {
            match decision {
                SpanDecision::ProtectedTrap | SpanDecision::PreserveTrap => {
                    stats.skipped_trap_count += 1;
                }
                SpanDecision::ProtectedNonDict => {}
                SpanDecision::AlreadyLocalized => {
                    stats.already_localized_count += 1;
                }
                SpanDecision::Translate(encoded) => {
                    stats.replaced_count += 1;
                    edits.push((start as usize, end as usize, encoded));
                }
            }
        }
        (stats, edits)
    }

    fn protect_arg_sequence(&mut self, args: &[Argument<'a>], target: PropKeyTarget) {
        match target {
            PropKeyTarget::None => {}
            PropKeyTarget::All => {
                for arg in args {
                    self.visit_argument(arg, VisitMode::Protected);
                }
            }
            PropKeyTarget::Exact(want) => {
                let mut idx = 0usize;
                for arg in args {
                    match arg {
                        Argument::SpreadElement(sp) => {
                            match resolve_array_like_elements(&sp.argument) {
                                ResolvedElements::Exact(elems) => {
                                    if want >= idx && want < idx + elems.len() {
                                        if let Some(key_expr) = elems[want - idx] {
                                            self.visit_expr(key_expr, VisitMode::Protected);
                                        }
                                        return;
                                    }
                                    idx += elems.len();
                                }
                                ResolvedElements::Unknown => {
                                    // Opaque spread: fail closed using the SAME complete visitor!
                                    self.visit_expr(&sp.argument, VisitMode::Protected);
                                    for rem in
                                        args.iter().skip_while(|a| !std::ptr::eq(*a, arg)).skip(1)
                                    {
                                        self.visit_argument(rem, VisitMode::Protected);
                                    }
                                    return;
                                }
                            }
                        }
                        other => {
                            if idx == want {
                                self.visit_argument(other, VisitMode::Protected);
                                return;
                            }
                            idx += 1;
                        }
                    }
                }
            }
        }
    }

    fn protect_apply_args_array(
        &mut self,
        args: &[Argument<'a>],
        array_arg_index: usize,
        target: PropKeyTarget,
    ) {
        if target == PropKeyTarget::None {
            return;
        }
        if args.iter().take(array_arg_index + 1).any(|a| a.is_spread()) {
            for a in args {
                self.visit_argument(a, VisitMode::Protected);
            }
            return;
        }
        let Some(arr_expr) = args.get(array_arg_index).and_then(|a| a.as_expression()) else {
            return;
        };
        match target {
            PropKeyTarget::None => {}
            PropKeyTarget::All => self.visit_expr(arr_expr, VisitMode::Protected),
            PropKeyTarget::Exact(want) => match resolve_array_like_elements(arr_expr) {
                ResolvedElements::Exact(elems) => {
                    if let Some(Some(key_expr)) = elems.get(want) {
                        self.visit_expr(key_expr, VisitMode::Protected);
                    }
                }
                ResolvedElements::Unknown => {
                    // Fail closed on opaque/computed array-like expressions (including
                    // `Array.from(..., () => { try { ... } switch { ... } })`) via the SAME
                    // complete AST visitor!
                    self.visit_expr(arr_expr, VisitMode::Protected);
                }
            },
        }
    }

    fn apply_call_protections(&mut self, call: &CallExpression<'a>) {
        // 1. `require(...)` / `RegExp(...)` / `Function(...)`
        if is_ident_expr(&call.callee, "require")
            || is_ident_expr(&call.callee, "RegExp")
            || is_ident_expr(&call.callee, "Function")
        {
            for arg in &call.arguments {
                self.visit_argument(arg, VisitMode::Protected);
            }
            return;
        }

        // 2. Direct call to a reflection function (including arbitrarily chained `.bind(...)`).
        if let Some(target) = classify_reflection_fn(&call.callee) {
            self.protect_arg_sequence(&call.arguments, target);
            return;
        }

        // 3. `.bind(...)` / `.call(...)` / `.apply(...)` / `Reflect.apply(...)`
        let Some((recv, method)) = static_member_parts(&call.callee) else {
            return;
        };
        match method {
            "bind" => {
                if let Some(target) = classify_reflection_fn(recv) {
                    self.protect_arg_sequence(&call.arguments, target.shift_forward(1));
                }
            }
            "call" => {
                if let Some(target) = classify_reflection_fn(recv) {
                    self.protect_arg_sequence(&call.arguments, target.shift_forward(1));
                } else if let Some((_, inner_m)) = static_member_parts(recv) {
                    if matches!(inner_m, "call" | "apply") {
                        if let Some(first) = call.arguments.first() {
                            if first.is_spread() {
                                for a in &call.arguments {
                                    self.visit_argument(a, VisitMode::Protected);
                                }
                            } else if let Some(fn_expr) = first.as_expression() {
                                if let Some(target) = classify_reflection_fn(fn_expr) {
                                    if inner_m == "call" {
                                        self.protect_arg_sequence(
                                            &call.arguments,
                                            target.shift_forward(2),
                                        );
                                    } else {
                                        self.protect_apply_args_array(&call.arguments, 2, target);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            "apply" => {
                if is_ident_expr(recv, "Reflect") {
                    if let Some(first) = call.arguments.first() {
                        if first.is_spread() {
                            for a in &call.arguments {
                                self.visit_argument(a, VisitMode::Protected);
                            }
                        } else if let Some(fn_expr) = first.as_expression() {
                            if let Some(target) = classify_reflection_fn(fn_expr) {
                                self.protect_apply_args_array(&call.arguments, 2, target);
                            } else if let Some((orig, "call")) = static_member_parts(fn_expr) {
                                if let Some(target) = classify_reflection_fn(orig) {
                                    self.protect_apply_args_array(
                                        &call.arguments,
                                        2,
                                        target.shift_forward(1),
                                    );
                                }
                            }
                        }
                    }
                } else if let Some(target) = classify_reflection_fn(recv) {
                    self.protect_apply_args_array(&call.arguments, 1, target);
                } else if let Some((orig, "call")) = static_member_parts(recv) {
                    if let Some(target) = classify_reflection_fn(orig) {
                        self.protect_apply_args_array(&call.arguments, 1, target.shift_forward(1));
                    }
                }
            }
            _ => {}
        }
    }

    fn visit_call_expr(&mut self, call: &CallExpression<'a>, mode: VisitMode) {
        if mode == VisitMode::Protected {
            self.visit_expr(&call.callee, VisitMode::Protected);
            for arg in &call.arguments {
                self.visit_argument(arg, VisitMode::Protected);
            }
            return;
        }

        self.apply_call_protections(call);
        self.visit_expr(&call.callee, VisitMode::Preserve);

        // Inside a confirmed UI value (`label: String("Quit Codex")`), `String(arg)` preserves
        // `Translate`; all other calls default args to `Preserve` unless they are confirmed UI
        // element/setter calls!
        if mode == VisitMode::Translate && is_ident_expr(&call.callee, "String") {
            for arg in &call.arguments {
                self.visit_argument(arg, VisitMode::Translate);
            }
            return;
        }

        // `React.createElement(tag, props, ...children)` / `createElement(tag, props, ...children)`
        let is_create_element = is_ident_expr(&call.callee, "createElement")
            || matches!(
                static_member_parts(&call.callee),
                Some((_, "createElement"))
            );
        if is_create_element {
            for (idx, arg) in call.arguments.iter().enumerate() {
                let arg_mode = if idx >= 2 {
                    VisitMode::Translate
                } else {
                    VisitMode::Preserve
                };
                self.visit_argument(arg, arg_mode);
            }
            return;
        }

        // Confirmed Electron/DOM UI setter calls: `.setTitle(...)`, `.setToolTip(...)`,
        // `.setBadgeLabel(...)`, `.setAttribute("title"|"aria-label"|"placeholder", val)`
        if let Some((_, method)) = static_member_parts(&call.callee) {
            if matches!(method, "setTitle" | "setToolTip" | "setBadgeLabel") {
                for (idx, arg) in call.arguments.iter().enumerate() {
                    let arg_mode = if idx == 0 {
                        VisitMode::Translate
                    } else {
                        VisitMode::Preserve
                    };
                    self.visit_argument(arg, arg_mode);
                }
                return;
            }
            if method == "setAttribute" {
                let is_ui_attr = call
                    .arguments
                    .first()
                    .and_then(|a| a.as_expression())
                    .and_then(static_string_of_expr)
                    .is_some_and(|name| {
                        matches!(
                            name.to_ascii_lowercase().as_str(),
                            "title" | "aria-label" | "aria-description" | "placeholder"
                        )
                    });
                for (idx, arg) in call.arguments.iter().enumerate() {
                    let arg_mode = if idx == 0 {
                        VisitMode::Protected
                    } else if idx == 1 && is_ui_attr {
                        VisitMode::Translate
                    } else {
                        VisitMode::Preserve
                    };
                    self.visit_argument(arg, arg_mode);
                }
                return;
            }
        }

        // Default for arbitrary calls (`fn("Quit Claude")`, `Reflect.set(..., { label: "..." })`):
        // reset args to `Preserve` (confirmed nested UI properties like `{ label: "..." }` still
        // translate unless sticky `Protected` already marked the span!).
        for arg in &call.arguments {
            self.visit_argument(arg, VisitMode::Preserve);
        }
    }

    fn child_prop_value_mode(&self, prop_name: Option<&str>, outer_mode: VisitMode) -> VisitMode {
        if outer_mode == VisitMode::Protected {
            return VisitMode::Protected;
        }
        let Some(name) = prop_name else {
            return VisitMode::Preserve;
        };
        // Both rules use ASCII case folding. Borrow the common lowercase key
        // and normalize mixed-case names once, keeping structural rules first.
        let folded;
        let lower = if name.bytes().any(|b| b.is_ascii_uppercase()) {
            folded = name.to_ascii_lowercase();
            folded.as_str()
        } else {
            name
        };
        if is_structural_property_name(lower, self.options.extra_structural_props) {
            VisitMode::Protected
        } else if is_ui_text_property_name(lower) {
            VisitMode::Translate
        } else {
            VisitMode::Preserve
        }
    }

    fn property_value_mode(&self, key: &PropertyKey<'a>, outer_mode: VisitMode) -> VisitMode {
        let name = key.static_name();
        self.child_prop_value_mode(name.as_ref().and_then(|n| n.as_str()), outer_mode)
    }

    fn visit_program(&mut self, program: &Program<'a>) {
        for dir in &program.directives {
            if let Some(val) = dir.expression.value.as_str() {
                self.record_candidate(
                    dir.expression.span.start,
                    dir.expression.span.end,
                    val,
                    VisitMode::Protected,
                );
            }
        }
        for stmt in &program.body {
            self.visit_statement(stmt, VisitMode::Preserve);
        }
    }

    fn visit_statement(&mut self, stmt: &Statement<'a>, mode: VisitMode) {
        // When `mode == VisitMode::Translate` (inside a UI property getter like `get label() { ... }`),
        // ONLY `ReturnStatement` arguments (reached via control-flow blocks/branches) inherit `Translate`.
        // Non-return expressions, conditions, local variables, and nested functions stay `Preserve`
        // (unless sticky `Protected` is active).
        let non_return_mode = if mode == VisitMode::Protected {
            VisitMode::Protected
        } else {
            VisitMode::Preserve
        };
        match stmt {
            Statement::BlockStatement(b) => {
                for s in &b.body {
                    self.visit_statement(s, mode);
                }
            }
            Statement::ExpressionStatement(e) => self.visit_expr(&e.expression, non_return_mode),
            Statement::ReturnStatement(r) => {
                if let Some(arg) = &r.argument {
                    self.visit_expr(arg, mode);
                }
            }
            Statement::ThrowStatement(t) => self.visit_expr(&t.argument, non_return_mode),
            Statement::IfStatement(i) => {
                self.visit_expr(&i.test, non_return_mode);
                self.visit_statement(&i.consequent, mode);
                if let Some(alt) = &i.alternate {
                    self.visit_statement(alt, mode);
                }
            }
            Statement::SwitchStatement(sw) => {
                self.visit_expr(&sw.discriminant, non_return_mode);
                for case in &sw.cases {
                    if let Some(test) = &case.test {
                        self.visit_expr(test, VisitMode::Protected);
                    }
                    for s in &case.consequent {
                        self.visit_statement(s, mode);
                    }
                }
            }
            Statement::WhileStatement(w) => {
                self.visit_expr(&w.test, non_return_mode);
                self.visit_statement(&w.body, mode);
            }
            Statement::DoWhileStatement(dw) => {
                self.visit_statement(&dw.body, mode);
                self.visit_expr(&dw.test, non_return_mode);
            }
            Statement::ForStatement(f) => {
                if let Some(init) = &f.init {
                    match init {
                        ForStatementInit::VariableDeclaration(vd) => {
                            self.visit_var_decl(vd, non_return_mode);
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.visit_expr(e, non_return_mode);
                            }
                        }
                    }
                }
                if let Some(test) = &f.test {
                    self.visit_expr(test, non_return_mode);
                }
                if let Some(update) = &f.update {
                    self.visit_expr(update, non_return_mode);
                }
                self.visit_statement(&f.body, mode);
            }
            Statement::ForInStatement(fi) => {
                self.visit_for_left(&fi.left, non_return_mode);
                self.visit_expr(&fi.right, non_return_mode);
                self.visit_statement(&fi.body, mode);
            }
            Statement::ForOfStatement(fo) => {
                self.visit_for_left(&fo.left, non_return_mode);
                self.visit_expr(&fo.right, non_return_mode);
                self.visit_statement(&fo.body, mode);
            }
            Statement::LabeledStatement(l) => self.visit_statement(&l.body, mode),
            Statement::WithStatement(w) => {
                self.visit_expr(&w.object, non_return_mode);
                self.visit_statement(&w.body, mode);
            }
            Statement::TryStatement(t) => {
                for s in &t.block.body {
                    self.visit_statement(s, mode);
                }
                if let Some(handler) = &t.handler {
                    if let Some(param) = &handler.param {
                        self.visit_binding_pattern(&param.pattern, non_return_mode);
                    }
                    for s in &handler.body.body {
                        self.visit_statement(s, mode);
                    }
                }
                if let Some(fin) = &t.finalizer {
                    for s in &fin.body {
                        self.visit_statement(s, mode);
                    }
                }
            }
            Statement::VariableDeclaration(vd) => self.visit_var_decl(vd, non_return_mode),
            Statement::FunctionDeclaration(f) => self.visit_function(f, non_return_mode),
            Statement::ClassDeclaration(c) => self.visit_class(c, non_return_mode),
            // Import / Export specifiers are always protected; only export default / named declarations can hold UI values.
            Statement::ImportDeclaration(imp) => {
                if let Some(val) = imp.source.value.as_str() {
                    self.record_candidate(
                        imp.source.span.start,
                        imp.source.span.end,
                        val,
                        VisitMode::Protected,
                    );
                }
            }
            Statement::ExportDefaultDeclaration(exp) => match &exp.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    self.visit_function(f, non_return_mode)
                }
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    self.visit_class(c, non_return_mode)
                }
                other => {
                    if let Some(e) = other.as_expression() {
                        self.visit_expr(e, non_return_mode);
                    }
                }
            },
            Statement::ExportDeclaration(exp) => match &exp.declaration {
                Declaration::VariableDeclaration(vd) => self.visit_var_decl(vd, non_return_mode),
                Declaration::FunctionDeclaration(f) => self.visit_function(f, non_return_mode),
                Declaration::ClassDeclaration(c) => self.visit_class(c, non_return_mode),
                _ => {}
            },
            Statement::ExportFromDeclaration(exp) => {
                if let Some(val) = exp.source.value.as_str() {
                    self.record_candidate(
                        exp.source.span.start,
                        exp.source.span.end,
                        val,
                        VisitMode::Protected,
                    );
                }
            }
            Statement::ExportNamedDeclaration(_) => {}
            Statement::ExportAllDeclaration(exp) => {
                if let Some(val) = exp.source.value.as_str() {
                    self.record_candidate(
                        exp.source.span.start,
                        exp.source.span.end,
                        val,
                        VisitMode::Protected,
                    );
                }
            }
            _ => {}
        }
    }

    fn visit_for_left(&mut self, left: &ForStatementLeft<'a>, mode: VisitMode) {
        match left {
            ForStatementLeft::VariableDeclaration(vd) => self.visit_var_decl(vd, mode),
            other => {
                if let Some(target) = other.as_assignment_target() {
                    self.visit_assignment_target(target, mode);
                }
            }
        }
    }

    fn visit_var_decl(&mut self, vd: &VariableDeclaration<'a>, mode: VisitMode) {
        for decl in &vd.declarations {
            self.visit_binding_pattern(&decl.id, mode);
            if let Some(init) = &decl.init {
                self.visit_expr(init, mode);
            }
        }
    }

    fn visit_binding_pattern(&mut self, pat: &BindingPattern<'a>, mode: VisitMode) {
        match pat {
            BindingPattern::ObjectPattern(obj) => {
                for prop in &obj.properties {
                    self.visit_property_key(&prop.key);
                    self.visit_binding_pattern(&prop.value, mode);
                }
                if let Some(rest) = &obj.rest {
                    self.visit_binding_pattern(&rest.argument, mode);
                }
            }
            BindingPattern::ArrayPattern(arr) => {
                for elem in arr.elements.iter().flatten() {
                    self.visit_binding_pattern(elem, mode);
                }
                if let Some(rest) = &arr.rest {
                    self.visit_binding_pattern(&rest.argument, mode);
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                self.visit_binding_pattern(&ap.left, mode);
                self.visit_expr(&ap.right, mode);
            }
            BindingPattern::BindingIdentifier(_) => {}
        }
    }

    fn visit_assignment_target(&mut self, target: &AssignmentTarget<'a>, mode: VisitMode) {
        match target {
            AssignmentTarget::ComputedMemberExpression(m) => {
                self.visit_expr(&m.object, mode);
                self.visit_expr(&m.expression, VisitMode::Protected);
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                self.visit_expr(&m.object, mode);
            }
            AssignmentTarget::PrivateFieldExpression(m) => {
                self.visit_expr(&m.object, mode);
            }
            AssignmentTarget::ObjectAssignmentTarget(obj) => {
                for prop in &obj.properties {
                    match prop {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(id) => {
                            if let Some(init) = &id.init {
                                self.visit_expr(init, mode);
                            }
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                            self.visit_property_key(&p.name);
                            self.visit_assignment_target_maybe_default(&p.binding, mode);
                        }
                    }
                }
                if let Some(rest) = &obj.rest {
                    self.visit_assignment_target(&rest.target, mode);
                }
            }
            AssignmentTarget::ArrayAssignmentTarget(arr) => {
                for elem in arr.elements.iter().flatten() {
                    self.visit_assignment_target_maybe_default(elem, mode);
                }
                if let Some(rest) = &arr.rest {
                    self.visit_assignment_target(&rest.target, mode);
                }
            }
            _ => {}
        }
    }

    fn visit_assignment_target_maybe_default(
        &mut self,
        target: &AssignmentTargetMaybeDefault<'a>,
        mode: VisitMode,
    ) {
        match target {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                self.visit_assignment_target(&d.binding, mode);
                self.visit_expr(&d.init, mode);
            }
            other => {
                if let Some(t) = other.as_assignment_target() {
                    self.visit_assignment_target(t, mode);
                }
            }
        }
    }

    fn visit_function(&mut self, f: &Function<'a>, return_mode: VisitMode) {
        let param_mode = if return_mode == VisitMode::Protected {
            VisitMode::Protected
        } else {
            VisitMode::Preserve
        };
        for param in &f.params.items {
            self.visit_binding_pattern(&param.pattern, param_mode);
            if let Some(init) = &param.initializer {
                self.visit_expr(init, param_mode);
            }
        }
        if let Some(rest) = &f.params.rest {
            self.visit_binding_pattern(&rest.rest.argument, param_mode);
        }
        if let Some(body) = &f.body {
            for dir in &body.directives {
                if let Some(val) = dir.expression.value.as_str() {
                    self.record_candidate(
                        dir.expression.span.start,
                        dir.expression.span.end,
                        val,
                        VisitMode::Protected,
                    );
                }
            }
            for stmt in &body.statements {
                self.visit_statement(stmt, return_mode);
            }
        }
    }

    fn visit_class(&mut self, c: &Class<'a>, mode: VisitMode) {
        let member_outer = if mode == VisitMode::Protected {
            VisitMode::Protected
        } else {
            VisitMode::Preserve
        };
        if let Some(heritage) = &c.heritage {
            self.visit_expr(&heritage.expression, member_outer);
        }
        for elem in &c.body.body {
            match elem {
                ClassElement::MethodDefinition(m) => {
                    self.visit_property_key(&m.key);
                    let ret_mode = if m.kind == MethodDefinitionKind::Get {
                        self.property_value_mode(&m.key, member_outer)
                    } else {
                        member_outer
                    };
                    self.visit_function(&m.value, ret_mode);
                }
                ClassElement::PropertyDefinition(p) => {
                    self.visit_property_key(&p.key);
                    if let Some(val) = &p.value {
                        let val_mode = self.property_value_mode(&p.key, member_outer);
                        self.visit_expr(val, val_mode);
                    }
                }
                ClassElement::AccessorProperty(a) => {
                    self.visit_property_key(&a.key);
                    if let Some(val) = &a.value {
                        let val_mode = self.property_value_mode(&a.key, member_outer);
                        self.visit_expr(val, val_mode);
                    }
                }
                ClassElement::StaticBlock(sb) => {
                    for s in &sb.body {
                        self.visit_statement(s, member_outer);
                    }
                }
                ClassElement::TSIndexSignature(_) => {}
            }
        }
    }

    fn visit_property_key(&mut self, key: &PropertyKey<'a>) {
        match key {
            PropertyKey::StaticStringLiteral(s) => {
                if let Some(val) = s.value.as_str() {
                    self.record_candidate(s.span.start, s.span.end, val, VisitMode::Protected);
                }
            }
            other => {
                if let Some(e) = other.as_expression() {
                    self.visit_expr(e, VisitMode::Protected);
                }
            }
        }
    }

    fn visit_jsx_element(&mut self, el: &JSXElement<'a>, mode: VisitMode) {
        let outer = if mode == VisitMode::Protected {
            VisitMode::Protected
        } else {
            VisitMode::Preserve
        };
        for attr_item in &el.opening_element.attributes {
            match attr_item {
                JSXAttributeItem::Attribute(attr) => {
                    let attr_name = match &attr.name {
                        JSXAttributeName::Identifier(id) => id.name.as_str(),
                        JSXAttributeName::NamespacedName(ns) => ns.name.name.as_str(),
                    };
                    let val_mode = self.child_prop_value_mode(Some(attr_name), outer);
                    if let Some(val) = &attr.value {
                        match val {
                            JSXAttributeValue::StringLiteral(s) => {
                                if let Some(text) = s.value.as_str() {
                                    self.record_candidate(s.span.start, s.span.end, text, val_mode);
                                }
                            }
                            JSXAttributeValue::ExpressionContainer(ec) => {
                                if let Some(e) = ec.expression.as_expression() {
                                    self.visit_expr(e, val_mode);
                                }
                            }
                            JSXAttributeValue::Element(child) => {
                                self.visit_jsx_element(child, outer);
                            }
                            JSXAttributeValue::Fragment(frag) => {
                                self.visit_jsx_fragment(frag, outer);
                            }
                        }
                    }
                }
                JSXAttributeItem::SpreadAttribute(sp) => {
                    self.visit_expr(&sp.argument, outer);
                }
            }
        }
        let child_mode = if mode == VisitMode::Protected {
            VisitMode::Protected
        } else {
            VisitMode::Translate
        };
        for child in &el.children {
            self.visit_jsx_child(child, child_mode);
        }
    }

    fn visit_jsx_fragment(&mut self, frag: &JSXFragment<'a>, mode: VisitMode) {
        let child_mode = if mode == VisitMode::Protected {
            VisitMode::Protected
        } else {
            VisitMode::Translate
        };
        for child in &frag.children {
            self.visit_jsx_child(child, child_mode);
        }
    }

    fn visit_jsx_child(&mut self, child: &JSXChild<'a>, mode: VisitMode) {
        match child {
            JSXChild::Element(el) => self.visit_jsx_element(el, mode),
            JSXChild::Fragment(frag) => self.visit_jsx_fragment(frag, mode),
            JSXChild::ExpressionContainer(ec) => {
                if let Some(e) = ec.expression.as_expression() {
                    self.visit_expr(e, mode);
                }
            }
            JSXChild::Spread(sp) => self.visit_expr(&sp.expression, mode),
            JSXChild::Text(_) => {}
        }
    }

    fn visit_expr(&mut self, expr: &Expression<'a>, mode: VisitMode) {
        let non_value_mode = if mode == VisitMode::Protected {
            VisitMode::Protected
        } else {
            VisitMode::Preserve
        };
        match expr {
            Expression::StringLiteral(s) => {
                if let Some(val) = s.value.as_str() {
                    self.record_candidate(s.span.start, s.span.end, val, mode);
                }
            }
            Expression::TemplateLiteral(t) => {
                if t.expressions.is_empty() && t.quasis.len() == 1 {
                    if let Some(cooked) = t.quasis[0].value.cooked.as_ref().and_then(|c| c.as_str())
                    {
                        self.record_candidate(t.span.start, t.span.end, cooked, mode);
                    }
                } else {
                    for e in &t.expressions {
                        self.visit_expr(e, VisitMode::Protected);
                    }
                }
            }
            Expression::TaggedTemplateExpression(t) => {
                self.visit_expr(&t.tag, non_value_mode);
                for e in &t.quasi.expressions {
                    self.visit_expr(e, VisitMode::Protected);
                }
            }
            Expression::ImportExpression(imp) => {
                self.visit_expr(&imp.source, VisitMode::Protected);
                if let Some(opts) = &imp.options {
                    self.visit_expr(opts, VisitMode::Protected);
                }
            }
            Expression::ComputedMemberExpression(m) => {
                self.visit_expr(&m.object, non_value_mode);
                self.visit_expr(&m.expression, VisitMode::Protected);
            }
            Expression::StaticMemberExpression(m) => {
                self.visit_expr(&m.object, non_value_mode);
            }
            Expression::PrivateFieldExpression(m) => {
                self.visit_expr(&m.object, non_value_mode);
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(call) => {
                    self.visit_call_expr(call, mode);
                }
                ChainElement::ComputedMemberExpression(m) => {
                    self.visit_expr(&m.object, non_value_mode);
                    self.visit_expr(&m.expression, VisitMode::Protected);
                }
                ChainElement::StaticMemberExpression(m) => {
                    self.visit_expr(&m.object, non_value_mode);
                }
                ChainElement::PrivateFieldExpression(m) => {
                    self.visit_expr(&m.object, non_value_mode);
                }
                ChainElement::TSNonNullExpression(t) => {
                    self.visit_expr(&t.expression, mode);
                }
            },
            Expression::CallExpression(call) => {
                self.visit_call_expr(call, mode);
            }
            Expression::NewExpression(n) => {
                let arg_mode = if mode == VisitMode::Protected
                    || is_ident_expr(&n.callee, "RegExp")
                    || is_ident_expr(&n.callee, "Function")
                {
                    VisitMode::Protected
                } else {
                    VisitMode::Preserve
                };
                self.visit_expr(&n.callee, non_value_mode);
                for arg in &n.arguments {
                    self.visit_argument(arg, arg_mode);
                }
            }
            Expression::ObjectExpression(obj) => {
                if let Some(fields) = &mut self.display_fields {
                    collect_display_literals(obj, fields);
                }
                for prop_kind in &obj.properties {
                    match prop_kind {
                        ObjectPropertyKind::ObjectProperty(prop) => {
                            // ALL property keys (static, quoted, computed, method/getter/setter names) are protected!
                            self.visit_property_key(&prop.key);
                            if prop.kind == PropertyKind::Get {
                                let getter_return_mode =
                                    self.property_value_mode(&prop.key, non_value_mode);
                                if let Expression::FunctionExpression(f) = &prop.value {
                                    self.visit_function(f, getter_return_mode);
                                } else {
                                    self.visit_expr(&prop.value, non_value_mode);
                                }
                            } else {
                                let val_mode = if prop.method || prop.kind != PropertyKind::Init {
                                    non_value_mode
                                } else {
                                    self.property_value_mode(&prop.key, non_value_mode)
                                };
                                self.visit_expr(&prop.value, val_mode);
                            }
                        }
                        ObjectPropertyKind::SpreadProperty(sp) => {
                            self.visit_expr(&sp.argument, non_value_mode);
                        }
                    }
                }
            }
            Expression::ArrayExpression(arr) => {
                for elem in &arr.elements {
                    match elem {
                        ArrayExpressionElement::SpreadElement(sp) => {
                            self.visit_expr(&sp.argument, mode);
                        }
                        ArrayExpressionElement::Elision(_) => {}
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.visit_expr(e, mode);
                            }
                        }
                    }
                }
            }
            Expression::BinaryExpression(b) => {
                let sub_mode = match b.operator {
                    BinaryOperator::Equality
                    | BinaryOperator::Inequality
                    | BinaryOperator::StrictEquality
                    | BinaryOperator::StrictInequality
                    | BinaryOperator::In
                    | BinaryOperator::Instanceof
                    | BinaryOperator::LessThan
                    | BinaryOperator::LessEqualThan
                    | BinaryOperator::GreaterThan
                    | BinaryOperator::GreaterEqualThan => VisitMode::Protected,
                    _ => non_value_mode,
                };
                self.visit_expr(&b.left, sub_mode);
                self.visit_expr(&b.right, sub_mode);
            }
            Expression::PrivateInExpression(p) => {
                self.visit_expr(&p.right, VisitMode::Protected);
            }
            Expression::UnaryExpression(u) => {
                let sub_mode = if u.operator == UnaryOperator::Typeof {
                    VisitMode::Protected
                } else {
                    non_value_mode
                };
                self.visit_expr(&u.argument, sub_mode);
            }
            Expression::ConditionalExpression(c) => {
                self.visit_expr(&c.test, non_value_mode);
                self.visit_expr(&c.consequent, mode);
                self.visit_expr(&c.alternate, mode);
            }
            Expression::LogicalExpression(l) => {
                let left_mode = match l.operator {
                    LogicalOperator::And => non_value_mode,
                    LogicalOperator::Or | LogicalOperator::Coalesce => mode,
                };
                self.visit_expr(&l.left, left_mode);
                self.visit_expr(&l.right, mode);
            }
            Expression::SequenceExpression(s) => {
                let last_idx = s.expressions.len().saturating_sub(1);
                for (i, e) in s.expressions.iter().enumerate() {
                    self.visit_expr(e, if i == last_idx { mode } else { non_value_mode });
                }
            }
            Expression::ParenthesizedExpression(p) => {
                self.visit_expr(&p.expression, mode);
            }
            Expression::AssignmentExpression(a) => {
                self.visit_assignment_target(&a.left, non_value_mode);
                let target_prop = match &a.left {
                    AssignmentTarget::StaticMemberExpression(m) => {
                        Some(m.property.name.as_str().to_owned())
                    }
                    AssignmentTarget::ComputedMemberExpression(m) => {
                        static_string_of_expr(&m.expression).map(str::to_owned)
                    }
                    _ => None,
                };
                let rhs_mode = match target_prop.as_deref() {
                    Some(prop_name) => self.child_prop_value_mode(Some(prop_name), non_value_mode),
                    None => non_value_mode,
                };
                self.visit_expr(&a.right, rhs_mode);
            }
            Expression::UpdateExpression(u) => {
                if let Some(m) = u.argument.as_member_expression() {
                    match m {
                        MemberExpression::ComputedMemberExpression(cm) => {
                            self.visit_expr(&cm.object, non_value_mode);
                            self.visit_expr(&cm.expression, VisitMode::Protected);
                        }
                        MemberExpression::StaticMemberExpression(sm) => {
                            self.visit_expr(&sm.object, non_value_mode);
                        }
                        MemberExpression::PrivateFieldExpression(pm) => {
                            self.visit_expr(&pm.object, non_value_mode);
                        }
                    }
                }
            }
            Expression::AwaitExpression(a) => self.visit_expr(&a.argument, non_value_mode),
            Expression::YieldExpression(y) => {
                if let Some(arg) = &y.argument {
                    self.visit_expr(arg, non_value_mode);
                }
            }
            Expression::ArrowFunctionExpression(f) => {
                for param in &f.params.items {
                    self.visit_binding_pattern(&param.pattern, non_value_mode);
                    if let Some(init) = &param.initializer {
                        self.visit_expr(init, non_value_mode);
                    }
                }
                if let Some(rest) = &f.params.rest {
                    self.visit_binding_pattern(&rest.rest.argument, non_value_mode);
                }
                match &f.body {
                    ArrowFunctionBody::FunctionBody(body) => {
                        for dir in &body.directives {
                            if let Some(val) = dir.expression.value.as_str() {
                                self.record_candidate(
                                    dir.expression.span.start,
                                    dir.expression.span.end,
                                    val,
                                    VisitMode::Protected,
                                );
                            }
                        }
                        for stmt in &body.statements {
                            self.visit_statement(stmt, non_value_mode);
                        }
                    }
                    other => {
                        if let Some(e) = other.as_expression() {
                            self.visit_expr(e, non_value_mode);
                        }
                    }
                }
            }
            Expression::FunctionExpression(f) => self.visit_function(f, non_value_mode),
            Expression::ClassExpression(c) => self.visit_class(c, non_value_mode),
            Expression::JSXElement(el) => self.visit_jsx_element(el, mode),
            Expression::JSXFragment(frag) => self.visit_jsx_fragment(frag, mode),
            Expression::TSAsExpression(t) => self.visit_expr(&t.expression, mode),
            Expression::TSSatisfiesExpression(t) => self.visit_expr(&t.expression, mode),
            Expression::TSNonNullExpression(t) => self.visit_expr(&t.expression, mode),
            Expression::TSTypeAssertion(t) => self.visit_expr(&t.expression, mode),
            Expression::TSInstantiationExpression(t) => self.visit_expr(&t.expression, mode),
            _ => {}
        }
    }

    fn visit_argument(&mut self, arg: &Argument<'a>, mode: VisitMode) {
        match arg {
            Argument::SpreadElement(sp) => self.visit_expr(&sp.argument, mode),
            other => {
                if let Some(e) = other.as_expression() {
                    self.visit_expr(e, mode);
                }
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum TaintPropKey {
    Named(Arc<str>),
    Any,
}

// A lookup through nested scopes often misses several small scopes before
// reaching its binding. Reject absent leading bytes in one test. A possible
// match still compares the entire identifier, including non-ASCII names.
#[derive(Default)]
struct ScopeBindings {
    initials: u64,
    bindings: Bindings,
}

enum Bindings {
    Local(SmallVec<[(CompactString, usize); 3]>),
    Large(HashMap<CompactString, usize>),
}

impl Default for Bindings {
    fn default() -> Self {
        Self::Local(SmallVec::new())
    }
}

impl ScopeBindings {
    #[inline]
    fn initial(name: &str) -> u64 {
        1u64 << (name.as_bytes().first().copied().unwrap_or(0) & 63)
    }

    #[inline]
    fn get(&self, name: &str) -> Option<&usize> {
        if self.initials & Self::initial(name) == 0 {
            return None;
        }
        match &self.bindings {
            Bindings::Local(vars) => vars
                .iter()
                .find(|(key, _)| key.as_str() == name)
                .map(|(_, n)| n),
            Bindings::Large(vars) => vars.get(name),
        }
    }

    fn insert(&mut self, name: &str, node: usize) {
        debug_assert!(self.get(name).is_none());
        self.initials |= Self::initial(name);
        let name = CompactString::new(name);
        match &mut self.bindings {
            Bindings::Local(vars) if vars.len() < vars.inline_size() => vars.push((name, node)),
            Bindings::Local(vars) => {
                let mut map = HashMap::with_capacity(vars.len() + 1);
                map.extend(vars.drain(..));
                map.insert(name, node);
                self.bindings = Bindings::Large(map);
            }
            Bindings::Large(vars) => {
                vars.insert(name, node);
            }
        }
    }
}

struct TaintScopeEnv {
    parent: Option<usize>,
    vars: ScopeBindings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ContainerKind {
    Array,
    Map,
    Set,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum StaticGlobalObj {
    Object,
    Reflect,
    Json,
    Function,
    Array,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum StaticBuiltinFn {
    StringOrClone,
    JsonPassThrough,
    FunctionProtoCall,
    FunctionProtoApply,
    FunctionProtoBind,
    ArrayFrom,
    ArrayOf,
    ArrayProtoSlice,
    ArrayProtoConcat,
    ArrayProtoFlat,
    ReflectGet,
    ReflectSet,
    ReflectGetOwnPropertyDescriptor,
    ReflectDefineProperty,
    ReflectSetPrototypeOf,
    ReflectGetPrototypeOf,
    ReflectHasOrDelete,
    ReflectApply,
    ObjectAssign,
    ObjectCreate,
    ObjectValues,
    ObjectEntries,
    ObjectFromEntries,
    ObjectGetOwnPropertyDescriptor,
    ObjectGetOwnPropertyDescriptors,
    ObjectGetPrototypeOf,
    ObjectDefineProperty,
    ObjectDefineProperties,
    ObjectSetPrototypeOf,
    ObjectIdentity,
    ObjectHasOwn,
    ObjectIs,
    ObjectKeys,
    ModuleCreateRequire,
    UrlFileUrlToPath,
}

fn static_global_members(global: StaticGlobalObj) -> &'static [(&'static str, StaticBuiltinFn)] {
    match global {
        StaticGlobalObj::Json => &[
            ("stringify", StaticBuiltinFn::JsonPassThrough),
            ("parse", StaticBuiltinFn::JsonPassThrough),
        ],
        StaticGlobalObj::Function => &[],
        StaticGlobalObj::Array => &[
            ("from", StaticBuiltinFn::ArrayFrom),
            ("of", StaticBuiltinFn::ArrayOf),
        ],
        StaticGlobalObj::Reflect => &[
            ("get", StaticBuiltinFn::ReflectGet),
            ("set", StaticBuiltinFn::ReflectSet),
            (
                "getOwnPropertyDescriptor",
                StaticBuiltinFn::ReflectGetOwnPropertyDescriptor,
            ),
            ("defineProperty", StaticBuiltinFn::ReflectDefineProperty),
            ("setPrototypeOf", StaticBuiltinFn::ReflectSetPrototypeOf),
            ("getPrototypeOf", StaticBuiltinFn::ReflectGetPrototypeOf),
            ("has", StaticBuiltinFn::ReflectHasOrDelete),
            ("deleteProperty", StaticBuiltinFn::ReflectHasOrDelete),
            ("apply", StaticBuiltinFn::ReflectApply),
        ],
        StaticGlobalObj::Object => &[
            ("assign", StaticBuiltinFn::ObjectAssign),
            ("create", StaticBuiltinFn::ObjectCreate),
            ("values", StaticBuiltinFn::ObjectValues),
            ("entries", StaticBuiltinFn::ObjectEntries),
            ("fromEntries", StaticBuiltinFn::ObjectFromEntries),
            (
                "getOwnPropertyDescriptor",
                StaticBuiltinFn::ObjectGetOwnPropertyDescriptor,
            ),
            (
                "getOwnPropertyDescriptors",
                StaticBuiltinFn::ObjectGetOwnPropertyDescriptors,
            ),
            ("getPrototypeOf", StaticBuiltinFn::ObjectGetPrototypeOf),
            ("defineProperty", StaticBuiltinFn::ObjectDefineProperty),
            ("defineProperties", StaticBuiltinFn::ObjectDefineProperties),
            ("setPrototypeOf", StaticBuiltinFn::ObjectSetPrototypeOf),
            ("freeze", StaticBuiltinFn::ObjectIdentity),
            ("seal", StaticBuiltinFn::ObjectIdentity),
            ("preventExtensions", StaticBuiltinFn::ObjectIdentity),
            ("hasOwn", StaticBuiltinFn::ObjectHasOwn),
            ("is", StaticBuiltinFn::ObjectIs),
            ("keys", StaticBuiltinFn::ObjectKeys),
            ("getOwnPropertyNames", StaticBuiltinFn::ObjectKeys),
        ],
    }
}

// Ordinary calls omit the static key list when all arguments are dynamic.
// Restore its full positional shape when a .call or .bind shifts arguments.
fn shift_call_args(
    args: &[(usize, bool)],
    keys: &[Option<String>],
) -> (Vec<(usize, bool)>, Vec<Option<String>>) {
    let (shifted, mut shifted_keys) = shift_args_past_this(args, keys);
    shifted_keys.resize_with(shifted.len(), || None);
    (shifted, shifted_keys)
}

fn shift_args_past_this(
    raw_args: &[(usize, bool)],
    static_keys: &[Option<String>],
) -> (Vec<(usize, bool)>, Vec<Option<String>>) {
    if raw_args.first().is_some_and(|(_, sp)| *sp) {
        (raw_args.to_vec(), vec![None; raw_args.len()])
    } else {
        (
            raw_args.get(1..).unwrap_or(&[]).to_vec(),
            static_keys.get(1..).unwrap_or(&[]).to_vec(),
        )
    }
}

// After the first spread even an ordinary argument has no fixed position.
fn first_spread(args: &[(usize, bool)]) -> usize {
    args.iter()
        .position(|&(_, spread)| spread)
        .unwrap_or(args.len())
}

fn split_positional_and_spread(arg_nodes: &[(usize, bool)]) -> (Vec<usize>, Vec<usize>) {
    let (plain, spread) = arg_nodes.split_at(first_spread(arg_nodes));
    (
        plain.iter().map(|&(node, _)| node).collect(),
        spread.iter().map(|&(node, _)| node).collect(),
    )
}

const GETTER_ANY_SLOT: &str = "\0__getter__:*";

fn getter_named_slot(prop: &str) -> String {
    format!("\0__getter__:{prop}")
}

struct TaintFnSig<'a> {
    this_param: Option<usize>,
    params: &'a [usize],
    rest_param: Option<usize>,
    arguments_node: Option<usize>,
    ret: usize,
}

#[derive(Clone, Debug)]
struct BoundUserFn {
    target_fn: usize,
    bound_this: Option<usize>,
    bound_args: Vec<usize>,
    bound_spread_args: Vec<usize>,
}

#[derive(Clone, Debug)]
struct ModuleTaintInfo {
    path: String,
    env: usize,
    cjs_exports_node: usize,
    cjs_esm_ns_alloc: usize,
    esm_ns_alloc: usize,
    esm_module_exports_override: Option<usize>,
    is_esm: bool,
    read_only: bool,
    parse_failed: bool,
}

mod storage;
use storage::{Containers, FunctionTable};

#[derive(Clone, Debug, PartialEq, Eq)]
enum ConstPathKind {
    File(String),
    Dir(String),
}

impl ConstPathKind {
    fn base_dir(&self) -> String {
        match self {
            Self::File(path) => path
                .rsplit_once('/')
                .map(|(d, _)| d.to_owned())
                .unwrap_or_default(),
            Self::Dir(dir) => dir.clone(),
        }
    }
}

#[derive(Clone, Debug)]
struct TaintClassSig {
    instance_node: usize,
    parent_cls: Option<usize>,
    ctor_params: Vec<usize>,
    ctor_rest: Option<usize>,
    ctor_arguments: Option<usize>,
}

mod calls;
use calls::{ArrayLiterals, CallRef, PendingCalls, RawArgs, TaintPendingCall};

mod builtin_storage;
use builtin_storage::{BuiltinOps, PendingBuiltinOp};

type BoundBuiltinFn = (
    StaticBuiltinFn,
    Option<usize>,
    Vec<(usize, bool)>,
    Vec<Option<String>>,
);

mod collection;
mod exposure;
mod graph;
mod literal_spans;
use literal_spans::LiteralSpans;
mod properties;
use graph::{
    module_components, Adjacency, Frontier, NodeConstants, NodeModules, NodeSet, PointsTo,
    ValueEdges,
};
use properties::{PropertyEdges, WriteIndex};

/// Whole-module forward points-to + backward key-taint analyzer.
///
/// Tracks string values flowing through object properties (e.g. `const cfg = { label: "Quit Codex" };
/// const key = cfg.label; items[key]`), destructuring, spreads, arrays, loops, closures/functions,
/// classes, `Object.assign`/`Object.values`/`Object.create`, first-class static built-in aliases
/// (including separate assignment, closure rebinding, `.call(...args)`, `.apply`, `.bind`),
/// type-verified built-in containers (`Array`/`Map`/`Set`), and custom user methods into protected
/// lookup/comparison/reflection sinks. Any UI candidate span reachable backwards from a protected
/// sink (or from an incomplete/truncated/opaque property base) is upgraded to `ProtectedTrap`,
/// while disjoint genuine UI menu objects in the same file continue to translate normally.
struct KeyTaintAnalyzer {
    envs: Vec<TaintScopeEnv>,
    globals: HashMap<String, usize>,
    span_nodes: Vec<LiteralSpans>,
    current_module_idx: usize,
    modules: Vec<ModuleTaintInfo>,
    module_path_index: HashMap<String, usize>,
    resolver: ArchiveModuleIndex,
    node_modules: NodeModules,
    module_edges: Vec<(usize, usize)>,
    module_dynamic_imports: HashSet<usize>,
    cjs_ns_bridges: Vec<(usize, usize)>,
    export_star_bridges: Vec<(usize, usize)>,
    export_star_module_edges: Vec<(usize, usize)>,
    require_fn_bases: HashMap<usize, (usize, String)>,
    module_obj_bases: HashMap<usize, (usize, String)>,
    unbound_module_require_allocs: HashSet<usize>,
    resolved_archive_paths: std::cell::RefCell<HashSet<String>>,
    require_cache_alloc: Option<usize>,
    const_strings: NodeConstants<String>,
    const_paths: NodeConstants<ConstPathKind>,
    omitted_readonly_pkgs: HashSet<String>,
    omitted_readonly_paths: HashSet<String>,
    bounded_omitted_imports: HashMap<String, Vec<(String, bool)>>,
    bounded_omitted_reached_files: HashSet<String>,
    has_unloaded_nm_for_dynamic: bool,
    omitted_nm_reachable: bool,
    omitted_nm_unbounded: bool,
    omitted_nm_nodes: Vec<usize>,
    node_module_ns_alloc: Option<usize>,
    node_url_ns_alloc: Option<usize>,
    strict_depth: usize,
    pts: PointsTo,
    container_kinds: Containers,
    array_literal_elems: ArrayLiterals,
    value_edges: ValueEdges,
    edge_limit: usize,
    empty_member_callee: Option<usize>,
    prop_writes: PropertyEdges,
    // Object.assign copies named values onto the existing target allocation, including aliases.
    property_copies: Vec<(usize, usize)>,
    prop_reads: PropertyEdges,
    saturated_reads: Option<ValueEdges>,
    next_read_check: usize,
    protected_sinks: NodeSet,
    fn_sigs: FunctionTable,
    bound_user_fns: HashMap<usize, BoundUserFn>,
    class_sigs: HashMap<usize, TaintClassSig>,
    pending_calls: PendingCalls,
    pending_builtin_ops: BuiltinOps,
    opaque_seeds: Vec<usize>,
    static_global_allocs: HashMap<StaticGlobalObj, usize>,
    builtin_fn_allocs: HashMap<StaticBuiltinFn, usize>,
    static_builtin_fns: HashMap<usize, StaticBuiltinFn>,
    bound_builtin_fns: HashMap<usize, BoundBuiltinFn>,
    fn_proto_call_alloc: usize,
    fn_proto_apply_alloc: usize,
    fn_proto_bind_alloc: usize,
    array_proto_slice_alloc: usize,
    array_proto_concat_alloc: usize,
    array_proto_flat_alloc: usize,
    unresolved_global_allocs: HashSet<usize>,
}

impl KeyTaintAnalyzer {
    const MAX_PTS_PER_NODE: usize = 128;
    const MAX_SOLVE_ROUNDS: usize = 24;
    const MAX_WRITES_PER_KEY: usize = 128;
    const MAX_TOTAL_WRITES_PER_ALLOC: usize = 2048;
    const MAX_SOLVE_EDGES: usize = 4_000_000;
    const MAX_SOLVE_DYNAMIC_WRITES: usize = 1_000_000;

    fn new() -> Self {
        let mut analyzer = Self {
            envs: vec![TaintScopeEnv {
                parent: None,
                vars: ScopeBindings::default(),
            }],
            globals: HashMap::new(),
            span_nodes: vec![LiteralSpans::default()],
            current_module_idx: 0,
            modules: Vec::new(),
            module_path_index: HashMap::new(),
            resolver: ArchiveModuleIndex::new(false),
            node_modules: NodeModules::default(),
            module_edges: Vec::new(),
            module_dynamic_imports: HashSet::new(),
            cjs_ns_bridges: Vec::new(),
            export_star_bridges: Vec::new(),
            export_star_module_edges: Vec::new(),
            require_fn_bases: HashMap::new(),
            module_obj_bases: HashMap::new(),
            unbound_module_require_allocs: HashSet::new(),
            resolved_archive_paths: std::cell::RefCell::new(HashSet::new()),
            require_cache_alloc: None,
            const_strings: NodeConstants::default(),
            const_paths: NodeConstants::default(),
            omitted_readonly_pkgs: HashSet::new(),
            omitted_readonly_paths: HashSet::new(),
            bounded_omitted_imports: HashMap::new(),
            bounded_omitted_reached_files: HashSet::new(),
            has_unloaded_nm_for_dynamic: false,
            omitted_nm_reachable: false,
            omitted_nm_unbounded: false,
            omitted_nm_nodes: Vec::new(),
            node_module_ns_alloc: None,
            node_url_ns_alloc: None,
            strict_depth: 0,
            pts: PointsTo::default(),
            container_kinds: Containers::default(),
            array_literal_elems: ArrayLiterals::default(),
            value_edges: ValueEdges::default(),
            edge_limit: Self::MAX_SOLVE_EDGES,
            empty_member_callee: None,
            prop_writes: PropertyEdges::default(),
            property_copies: Vec::new(),
            prop_reads: PropertyEdges::default(),
            saturated_reads: None,
            next_read_check: 0,
            protected_sinks: NodeSet::new(0),
            fn_sigs: FunctionTable::default(),
            bound_user_fns: HashMap::new(),
            class_sigs: HashMap::new(),
            pending_calls: PendingCalls::default(),
            pending_builtin_ops: BuiltinOps::default(),
            opaque_seeds: Vec::new(),
            static_global_allocs: HashMap::new(),
            builtin_fn_allocs: HashMap::new(),
            static_builtin_fns: HashMap::new(),
            bound_builtin_fns: HashMap::new(),
            fn_proto_call_alloc: 0,
            fn_proto_apply_alloc: 0,
            fn_proto_bind_alloc: 0,
            array_proto_slice_alloc: 0,
            array_proto_concat_alloc: 0,
            array_proto_flat_alloc: 0,
            unresolved_global_allocs: HashSet::new(),
        };
        analyzer.fn_proto_call_alloc =
            analyzer.get_or_init_builtin_fn_alloc(StaticBuiltinFn::FunctionProtoCall);
        analyzer.fn_proto_apply_alloc =
            analyzer.get_or_init_builtin_fn_alloc(StaticBuiltinFn::FunctionProtoApply);
        analyzer.fn_proto_bind_alloc =
            analyzer.get_or_init_builtin_fn_alloc(StaticBuiltinFn::FunctionProtoBind);
        analyzer.array_proto_slice_alloc =
            analyzer.get_or_init_builtin_fn_alloc(StaticBuiltinFn::ArrayProtoSlice);
        analyzer.array_proto_concat_alloc =
            analyzer.get_or_init_builtin_fn_alloc(StaticBuiltinFn::ArrayProtoConcat);
        analyzer.array_proto_flat_alloc =
            analyzer.get_or_init_builtin_fn_alloc(StaticBuiltinFn::ArrayProtoFlat);
        // Node supplies an actual argv array. A lookup such as process.argv[2] must not
        // turn the same numeric index of every unrelated array literal into a key sink.
        let realm = analyzer.global_object();
        let process = analyzer.new_alloc_node();
        let argv = analyzer.new_container_alloc(ContainerKind::Array);
        analyzer.add_prop_write(process, realm, TaintPropKey::Named("process".into()));
        analyzer.add_prop_write(argv, process, TaintPropKey::Named("argv".into()));
        analyzer
    }

    fn get_or_init_node_module_ns_alloc(&mut self) -> usize {
        if let Some(ns) = self.node_module_ns_alloc {
            return ns;
        }
        let cr_fn = self.get_or_init_builtin_fn_alloc(StaticBuiltinFn::ModuleCreateRequire);
        let ns = self.new_alloc_node();
        self.add_prop_write(cr_fn, ns, TaintPropKey::Named("createRequire".into()));
        if let Some(cache_alloc) = self.require_cache_alloc {
            self.add_prop_write(cache_alloc, ns, TaintPropKey::Named("_cache".into()));
        }
        self.node_module_ns_alloc = Some(ns);
        ns
    }

    fn get_or_init_node_url_ns_alloc(&mut self) -> usize {
        if let Some(ns) = self.node_url_ns_alloc {
            return ns;
        }
        let f_fn = self.get_or_init_builtin_fn_alloc(StaticBuiltinFn::UrlFileUrlToPath);
        let ns = self.new_alloc_node();
        self.add_prop_write(f_fn, ns, TaintPropKey::Named("fileURLToPath".into()));
        self.node_url_ns_alloc = Some(ns);
        ns
    }

    fn lookup_bounded_omitted_key(&self, target: &str) -> Option<String> {
        let norm = normalize_archive_rel_path(target);
        if self.bounded_omitted_imports.contains_key(&norm) {
            return Some(norm);
        }
        let lower = norm.to_ascii_lowercase();
        self.bounded_omitted_imports
            .keys()
            .find(|k| k.to_ascii_lowercase() == lower)
            .cloned()
    }

    fn has_unbounded_omitted_consumers(&self) -> bool {
        if !self.omitted_readonly_pkgs.is_empty()
            || !self.resolver.omitted_package_jsons.is_empty()
            || self.has_unloaded_nm_for_dynamic
        {
            return true;
        }
        self.omitted_readonly_paths
            .iter()
            .any(|p| self.lookup_bounded_omitted_key(p).is_none())
    }

    fn record_omitted_spec(
        &mut self,
        from_dir: &str,
        raw_spec: &str,
        is_esm: bool,
        result_node: Option<usize>,
    ) {
        let primary = self.resolver.resolve_specifier(from_dir, raw_spec, is_esm);
        let alt = self.resolver.resolve_specifier(from_dir, raw_spec, !is_esm);
        let omitted_target = match (&primary, &alt) {
            (ResolveOutcome::Omitted { target, .. }, _) => Some(target.as_str()),
            (_, ResolveOutcome::Omitted { target, .. }) => Some(target.as_str()),
            _ => None,
        };
        if let Some(target) = omitted_target {
            self.omitted_nm_reachable = true;
            if let Some(rn) = result_node {
                self.omitted_nm_nodes.push(rn);
            }
            if let Some(bounded_key) = self.lookup_bounded_omitted_key(target) {
                self.bounded_omitted_reached_files.insert(bounded_key);
            } else {
                self.omitted_nm_unbounded = true;
            }
            return;
        }
        if self.spec_touches_omitted_nm(from_dir, raw_spec) {
            self.omitted_nm_reachable = true;
            self.omitted_nm_unbounded = true;
            if let Some(rn) = result_node {
                self.omitted_nm_nodes.push(rn);
            }
        }
    }

    fn record_dynamic_omitted(&mut self, result_node: Option<usize>) {
        if self.omitted_readonly_pkgs.is_empty()
            && self.omitted_readonly_paths.is_empty()
            && self.resolver.omitted_package_jsons.is_empty()
            && !self.has_unloaded_nm_for_dynamic
        {
            return;
        }
        self.omitted_nm_reachable = true;
        if let Some(rn) = result_node {
            self.omitted_nm_nodes.push(rn);
        }
        for k in self
            .bounded_omitted_imports
            .keys()
            .cloned()
            .collect::<Vec<_>>()
        {
            self.bounded_omitted_reached_files.insert(k);
        }
        if self.has_unbounded_omitted_consumers() {
            self.omitted_nm_unbounded = true;
        }
    }

    fn spec_touches_omitted_nm(&self, from_dir: &str, raw_spec: &str) -> bool {
        if self.omitted_readonly_pkgs.is_empty()
            && self.omitted_readonly_paths.is_empty()
            && self.resolver.omitted_package_jsons.is_empty()
        {
            return false;
        }
        if matches!(
            self.resolver.resolve_specifier(from_dir, raw_spec, false),
            ResolveOutcome::Omitted { .. }
        ) || matches!(
            self.resolver.resolve_specifier(from_dir, raw_spec, true),
            ResolveOutcome::Omitted { .. }
        ) {
            return true;
        }
        if let Some(pkg) = extract_pkg_name_from_specifier(raw_spec) {
            if self.omitted_readonly_pkgs.contains(&pkg) {
                return true;
            }
        }
        let clean = raw_spec.split(['?', '#']).next().unwrap_or(raw_spec);
        if clean.starts_with('.') {
            if let Some(norm) = join_archive_path(from_dir, clean) {
                let lower = norm.to_ascii_lowercase();
                if let Some(pkg) = node_modules_pkg_of_archive_path(&lower) {
                    if self.omitted_readonly_pkgs.contains(&pkg) {
                        return true;
                    }
                }
                if self.omitted_readonly_paths.iter().any(|p| {
                    let pl = p.to_ascii_lowercase();
                    pl == lower
                        || pl.starts_with(&format!("{lower}/"))
                        || pl.starts_with(&format!("{lower}."))
                }) {
                    return true;
                }
            }
        }
        false
    }

    fn target_touches_omitted_nm(&self, target_idx: usize) -> bool {
        if let Some(m) = self.modules.get(target_idx) {
            if m.parse_failed {
                return true;
            }
            if !self.omitted_readonly_pkgs.is_empty() {
                if let Some(pkg) = node_modules_pkg_of_archive_path(&m.path.to_ascii_lowercase()) {
                    return self.omitted_readonly_pkgs.contains(&pkg);
                }
            }
        }
        false
    }

    fn add_module_edge(&mut self, from_idx: usize, to_idx: usize) {
        if from_idx != to_idx {
            self.module_edges.push((from_idx, to_idx));
        }
    }

    fn target_esm_namespace_alloc(&self, target_idx: usize) -> usize {
        let m = &self.modules[target_idx];
        if m.is_esm {
            m.esm_ns_alloc
        } else {
            m.cjs_esm_ns_alloc
        }
    }

    fn lookup_exact_module(&self, norm: &str) -> Option<usize> {
        let clean = norm.trim_start_matches("./");
        if let Some(&idx) = self.module_path_index.get(clean) {
            return Some(idx);
        }
        self.module_path_index
            .get(&clean.to_ascii_lowercase())
            .copied()
    }

    fn resolve_module_specifier_from_dir(
        &self,
        from_dir: &str,
        raw_specifier: &str,
        is_esm: bool,
    ) -> Option<usize> {
        if self.modules.is_empty() || raw_specifier.is_empty() {
            return None;
        }
        match self
            .resolver
            .resolve_specifier(from_dir, raw_specifier, is_esm)
        {
            ResolveOutcome::Found(path) => self.lookup_exact_module(&path),
            ResolveOutcome::NotFound
                if self.resolved_archive_paths.borrow().contains(raw_specifier) =>
            {
                self.lookup_exact_module(raw_specifier)
            }
            _ => None,
        }
    }

    fn resolve_module_specifier_from(
        &self,
        from_idx: usize,
        raw_specifier: &str,
        is_esm: bool,
    ) -> Option<usize> {
        let from_path = &self.modules.get(from_idx)?.path;
        let from_dir = from_path.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        self.resolve_module_specifier_from_dir(from_dir, raw_specifier, is_esm)
    }

    fn resolve_module_specifier(&self, specifier: &str, is_esm: bool) -> Option<usize> {
        self.resolve_module_specifier_from(self.current_module_idx, specifier, is_esm)
    }

    fn eval_const_string(&self, expr: &Expression<'_>, env: usize) -> Option<String> {
        match unwrap_expr(expr) {
            Expression::StringLiteral(s) => s.value.as_str().map(str::to_owned),
            Expression::TemplateLiteral(t) => {
                let mut out = String::new();
                for (i, q) in t.quasis.iter().enumerate() {
                    let cooked = q.value.cooked.as_ref().and_then(|c| c.as_str())?;
                    out.push_str(cooked);
                    if let Some(e) = t.expressions.get(i) {
                        out.push_str(&self.eval_const_string(e, env)?);
                    }
                }
                Some(out)
            }
            Expression::BinaryExpression(b) if b.operator == BinaryOperator::Addition => {
                let l = self.eval_const_string(&b.left, env)?;
                let r = self.eval_const_string(&b.right, env)?;
                Some(format!("{l}{r}"))
            }
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                let mut cur = env;
                loop {
                    if let Some(&node) = self.envs[cur].vars.get(name) {
                        return self.const_strings.get(node).flatten().cloned();
                    }
                    {
                        let p = self.envs[cur].parent?;
                        cur = p
                    }
                }
            }
            Expression::CallExpression(call) => {
                if let Some((recv, method)) = static_member_parts(&call.callee) {
                    // Fold `require.resolve("./other.cjs")` and `require.resolve("pkg", { paths: [...] })`
                    // to the canonical normalized archive path so both `require.cache[require.resolve(...)]`
                    // and `require(require.resolve(...))` hit the exact target module!
                    if method == "resolve"
                        && (call.arguments.len() == 1 || call.arguments.len() == 2)
                        && matches!(unwrap_expr(recv), Expression::Identifier(id) if id.name.as_str() == "require")
                    {
                        if let Some(spec) = call.arguments[0]
                            .as_expression()
                            .and_then(|e| self.eval_const_string(e, env))
                        {
                            let resolved_opt = if call.arguments.len() == 1 {
                                self.resolve_module_specifier(&spec, false)
                                    .map(|idx| self.modules[idx].path.clone())
                            } else {
                                let cur_dir = self
                                    .modules
                                    .get(self.current_module_idx)
                                    .and_then(|m| m.path.rsplit_once('/').map(|(d, _)| d))
                                    .unwrap_or("");
                                let mut search_dirs: Option<Vec<String>> = None;
                                if let Some(Expression::ObjectExpression(opts)) =
                                    call.arguments[1].as_expression().map(unwrap_expr)
                                {
                                    for prop in &opts.properties {
                                        if let ObjectPropertyKind::ObjectProperty(p) = prop {
                                            let pname = match &p.key {
                                                PropertyKey::StaticIdentifier(id) => {
                                                    Some(id.name.as_str())
                                                }
                                                PropertyKey::StringLiteral(s) => s.value.as_str(),
                                                _ => None,
                                            };
                                            if pname == Some("paths") {
                                                if let Expression::ArrayExpression(arr) =
                                                    unwrap_expr(&p.value)
                                                {
                                                    let mut dirs = Vec::new();
                                                    let mut all_ok = true;
                                                    for el in &arr.elements {
                                                        let Some(e) = el.as_expression() else {
                                                            all_ok = false;
                                                            break;
                                                        };
                                                        if matches!(
                                                            unwrap_expr(e),
                                                            Expression::Identifier(id)
                                                                if id.name.as_str() == "__dirname"
                                                        ) {
                                                            dirs.push(cur_dir.to_owned());
                                                        } else if let Some(rel) =
                                                            self.eval_const_string(e, env)
                                                        {
                                                            if let Some(joined) =
                                                                join_archive_path(cur_dir, &rel)
                                                            {
                                                                dirs.push(joined);
                                                            } else {
                                                                all_ok = false;
                                                                break;
                                                            }
                                                        } else {
                                                            all_ok = false;
                                                            break;
                                                        }
                                                    }
                                                    if all_ok {
                                                        search_dirs = Some(dirs);
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                search_dirs.and_then(|dirs| {
                                    match self.resolver.resolve_specifier_with_paths(&dirs, &spec) {
                                        ResolveOutcome::Found(p) => Some(p),
                                        _ => None,
                                    }
                                })
                            };
                            if let Some(target_path) = resolved_opt {
                                self.resolved_archive_paths
                                    .borrow_mut()
                                    .insert(target_path.clone());
                                return Some(target_path);
                            }
                        }
                    }
                    // Fold `path.join(__dirname, 'a', 'b')` and `require('node:path').join(__dirname, ...)`
                    // into a `./...` relative specifier from the current module directory.
                    if matches!(method, "join" | "resolve") && call.arguments.len() >= 2 {
                        let is_path_mod = match unwrap_expr(recv) {
                            Expression::Identifier(id) => id.name.as_str() == "path",
                            Expression::CallExpression(rc)
                                if rc.arguments.len() == 1
                                    && matches!(
                                        unwrap_expr(&rc.callee),
                                        Expression::Identifier(id) if id.name.as_str() == "require"
                                    ) =>
                            {
                                rc.arguments[0]
                                    .as_expression()
                                    .and_then(|e| self.eval_const_string(e, env))
                                    .is_some_and(|s| matches!(s.as_str(), "path" | "node:path"))
                            }
                            _ => false,
                        };
                        let arg0_is_dirname = call.arguments[0]
                            .as_expression()
                            .is_some_and(|e| matches!(unwrap_expr(e), Expression::Identifier(id) if id.name.as_str() == "__dirname"));
                        if is_path_mod && arg0_is_dirname {
                            let mut segs: Vec<String> = Vec::new();
                            for arg in &call.arguments[1..] {
                                let part = arg
                                    .as_expression()
                                    .and_then(|e| self.eval_const_string(e, env))?;
                                segs.push(part);
                            }
                            let joined = segs.join("/");
                            if !joined.is_empty() {
                                return Some(if joined.starts_with('.') {
                                    joined
                                } else {
                                    format!("./{joined}")
                                });
                            }
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn export_pattern_bindings(&mut self, pat: &BindingPattern<'_>, env: usize, esm_ns: usize) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                let name = id.name.as_str();
                let var = self.lookup_var(env, name);
                self.add_prop_write(var, esm_ns, TaintPropKey::Named(name.into()));
            }
            BindingPattern::ObjectPattern(obj) => {
                for p in &obj.properties {
                    self.export_pattern_bindings(&p.value, env, esm_ns);
                }
                if let Some(rest) = &obj.rest {
                    self.export_pattern_bindings(&rest.argument, env, esm_ns);
                }
            }
            BindingPattern::ArrayPattern(arr) => {
                for el in arr.elements.iter().flatten() {
                    self.export_pattern_bindings(el, env, esm_ns);
                }
                if let Some(rest) = &arr.rest {
                    self.export_pattern_bindings(&rest.argument, env, esm_ns);
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                self.export_pattern_bindings(&ap.left, env, esm_ns);
            }
        }
    }

    fn get_or_init_builtin_fn_alloc(&mut self, kind: StaticBuiltinFn) -> usize {
        if let Some(&alloc) = self.builtin_fn_allocs.get(&kind) {
            return alloc;
        }
        let alloc = self.new_alloc_node();
        self.builtin_fn_allocs.insert(kind, alloc);
        self.static_builtin_fns.insert(alloc, kind);
        alloc
    }

    fn get_or_init_global_alloc(&mut self, global: StaticGlobalObj) -> usize {
        if let Some(&alloc) = self.static_global_allocs.get(&global) {
            return alloc;
        }
        let alloc = self.new_alloc_node();
        self.static_global_allocs.insert(global, alloc);
        if global == StaticGlobalObj::Object {
            self.static_builtin_fns
                .insert(alloc, StaticBuiltinFn::ObjectIdentity);
        }
        if global == StaticGlobalObj::Function {
            let proto_alloc = self.new_alloc_node();
            self.add_prop_write(
                self.fn_proto_call_alloc,
                proto_alloc,
                TaintPropKey::Named("call".into()),
            );
            self.add_prop_write(
                self.fn_proto_apply_alloc,
                proto_alloc,
                TaintPropKey::Named("apply".into()),
            );
            self.add_prop_write(
                self.fn_proto_bind_alloc,
                proto_alloc,
                TaintPropKey::Named("bind".into()),
            );
            self.add_prop_write(proto_alloc, alloc, TaintPropKey::Named("prototype".into()));
        }
        if global == StaticGlobalObj::Array {
            let proto_alloc = self.new_alloc_node();
            self.add_prop_write(
                self.array_proto_slice_alloc,
                proto_alloc,
                TaintPropKey::Named("slice".into()),
            );
            self.add_prop_write(
                self.array_proto_concat_alloc,
                proto_alloc,
                TaintPropKey::Named("concat".into()),
            );
            self.add_prop_write(
                self.array_proto_flat_alloc,
                proto_alloc,
                TaintPropKey::Named("flat".into()),
            );
            self.add_prop_write(proto_alloc, alloc, TaintPropKey::Named("prototype".into()));
        }
        for &(method, kind) in static_global_members(global) {
            let fn_alloc = self.get_or_init_builtin_fn_alloc(kind);
            self.add_prop_write(fn_alloc, alloc, TaintPropKey::Named(method.into()));
        }
        alloc
    }

    fn next_node(&mut self) -> usize {
        self.pts.add_node()
    }

    fn select_module(&mut self, module: usize) {
        self.node_modules
            .finish(self.pts.len(), self.current_module_idx);
        self.current_module_idx = module;
    }

    fn new_alloc_node(&mut self) -> usize {
        let id = self.next_node();
        self.pts.append(id, id);
        id
    }

    fn new_container_alloc(&mut self, kind: ContainerKind) -> usize {
        let id = self.new_alloc_node();
        self.container_kinds.insert(id, kind);
        id
    }

    fn is_locally_bound(&self, mut env: usize, name: &str) -> bool {
        loop {
            if self.envs[env].vars.get(name).is_some() {
                return true;
            }
            match self.envs[env].parent {
                Some(p) => env = p,
                None => return false,
            }
        }
    }

    fn is_global_ident(&self, env: usize, expr: &Expression<'_>, name: &str) -> bool {
        is_ident_expr(expr, name) && !self.is_locally_bound(env, name)
    }

    fn ensure_self_alloc(&mut self, node: usize) {
        let p = &self.pts.values(node);
        if p.len() < Self::MAX_PTS_PER_NODE && !p.contains(&node) {
            self.pts.append(node, node);
        }
    }

    fn new_child_env(&mut self, parent: usize) -> usize {
        let id = self.envs.len();
        self.envs.push(TaintScopeEnv {
            parent: Some(parent),
            vars: ScopeBindings::default(),
        });
        id
    }

    fn declare_var(&mut self, env: usize, name: &str) -> usize {
        if let Some(&existing) = self.envs[env].vars.get(name) {
            return existing;
        }
        let n = self.next_node();
        self.envs[env].vars.insert(name, n);
        n
    }

    fn global_object(&mut self) -> usize {
        if let Some(&object) = self.globals.get("globalThis") {
            return object;
        }
        let object = self.new_alloc_node();
        self.globals.insert("globalThis".to_owned(), object);
        object
    }

    fn lookup_var(&mut self, env: usize, name: &str) -> usize {
        self.resolve_binding(env, name).0
    }

    // Report whether lookup reached a lexical binding. Checking for a global
    // after lookup would otherwise traverse the same scope chain twice.
    fn resolve_binding(&mut self, mut env: usize, name: &str) -> (usize, bool) {
        loop {
            if let Some(&n) = self.envs[env].vars.get(name) {
                return (n, true);
            }
            match self.envs[env].parent {
                Some(p) => env = p,
                None => {
                    if matches!(name, "globalThis" | "global" | "self" | "window") {
                        return (self.global_object(), false);
                    }
                    if let Some(&g) = self.globals.get(name) {
                        return (g, false);
                    }
                    let object = self.global_object();
                    let g = self.new_alloc_node();
                    self.unresolved_global_allocs.insert(g);
                    self.globals.insert(name.to_owned(), g);
                    // Only unresolved lexical references can observe a realm property. Keep
                    // ordinary block, parameter and module bindings separate from that property.
                    self.add_prop_read(object, TaintPropKey::Named(name.into()), g);
                    return (g, false);
                }
            }
        }
    }

    fn write_identifier(&mut self, env: usize, name: &str, value: usize) {
        let (var, local) = self.resolve_binding(env, name);
        self.const_strings.insert(var, None);
        self.const_paths.insert(var, None);
        self.add_edge(value, var);
        if !local {
            let object = self.global_object();
            self.add_prop_write(value, object, TaintPropKey::Named(name.into()));
        }
    }

    fn add_edge(&mut self, src: usize, dst: usize) {
        if src != dst {
            self.value_edges.push((src, dst));
        }
    }

    fn add_prop_write(&mut self, val_src: usize, obj: usize, key: TaintPropKey) {
        self.ensure_self_alloc(obj);
        self.prop_writes.push((val_src, obj, key));
    }

    fn add_prop_read(&mut self, obj: usize, key: TaintPropKey, val_dst: usize) {
        if let Some(edges) = &mut self.saturated_reads {
            edges.push((obj, val_dst));
        } else {
            self.prop_reads.push((obj, val_dst, key));
        }
    }

    fn add_named_read(&mut self, obj: usize, dst: usize, name: &str) {
        if let Some(edges) = &mut self.saturated_reads {
            edges.push((obj, dst));
        } else {
            self.prop_reads.push_named(obj, dst, name);
        }
    }

    fn add_index_read(&mut self, obj: usize, dst: usize, index: usize) {
        if let Some(edges) = &mut self.saturated_reads {
            edges.push((obj, dst));
        } else {
            self.prop_reads.push_index(obj, dst, index);
        }
    }

    // Initial edges, module connectivity and sinks only grow. After all
    // modules have been registered, a direct wildcard in a single saturated
    // component already guarantees the all-writes guard. Reads still feed
    // both traversals, but no dispatch or guard can observe their names.
    fn compact_saturated_reads(&mut self) {
        if self.saturated_reads.is_some() || self.value_edges.len() < self.edge_limit {
            return;
        }
        let count = self.modules.len().max(1);
        if count > 1 && !self.module_dynamic_imports.iter().any(|&id| id < count) {
            return;
        }
        // Limit unsuccessful checks to a geometric series, even for an
        // archive containing thousands of modules without wildcard sinks.
        if self.prop_reads.len() < self.next_read_check {
            return;
        }
        self.next_read_check = self.prop_reads.len().max(1).saturating_mul(2);
        self.protected_sinks.resize(self.pts.len());
        if self
            .prop_reads
            .iter()
            .any(|(_, dst, k)| matches!(k, TaintPropKey::Any) && self.protected_sinks.contains(dst))
        {
            self.saturated_reads = Some(std::mem::take(&mut self.prop_reads).into_pairs());
        }
    }

    fn add_sink(&mut self, node: usize) {
        self.protected_sinks.insert_growing(node);
    }

    fn predeclare_pattern(&mut self, pat: &BindingPattern<'_>, env: usize) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                self.declare_var(env, id.name.as_str());
            }
            BindingPattern::ObjectPattern(obj) => {
                for p in &obj.properties {
                    self.predeclare_pattern(&p.value, env);
                }
                if let Some(rest) = &obj.rest {
                    self.predeclare_pattern(&rest.argument, env);
                }
            }
            BindingPattern::ArrayPattern(arr) => {
                for el in arr.elements.iter().flatten() {
                    self.predeclare_pattern(el, env);
                }
                if let Some(rest) = &arr.rest {
                    self.predeclare_pattern(&rest.argument, env);
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                self.predeclare_pattern(&ap.left, env);
            }
        }
    }

    fn predeclare_stmts(&mut self, stmts: &[Statement<'_>], env: usize) {
        for s in stmts {
            match s {
                Statement::VariableDeclaration(vd) => {
                    for d in &vd.declarations {
                        self.predeclare_pattern(&d.id, env);
                    }
                }
                Statement::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        self.declare_var(env, id.name.as_str());
                    }
                }
                Statement::ClassDeclaration(c) => {
                    if let Some(id) = &c.id {
                        self.declare_var(env, id.name.as_str());
                    }
                }
                Statement::ExportDeclaration(exp) => match &exp.declaration {
                    Declaration::VariableDeclaration(vd) => {
                        for d in &vd.declarations {
                            self.predeclare_pattern(&d.id, env);
                        }
                    }
                    Declaration::FunctionDeclaration(f) => {
                        if let Some(id) = &f.id {
                            self.declare_var(env, id.name.as_str());
                        }
                    }
                    Declaration::ClassDeclaration(c) => {
                        if let Some(id) = &c.id {
                            self.declare_var(env, id.name.as_str());
                        }
                    }
                    _ => {}
                },
                _ => {}
            }
        }
    }

    fn bind_pattern(
        &mut self,
        pat: &BindingPattern<'_>,
        val: usize,
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                let var = self.declare_var(env, id.name.as_str());
                self.add_edge(val, var);
            }
            BindingPattern::AssignmentPattern(ap) => {
                let def = self.eval_expr(&ap.right, env, this_node, fn_ret);
                let merged = self.next_node();
                self.add_edge(val, merged);
                self.add_edge(def, merged);
                self.bind_pattern(&ap.left, merged, env, this_node, fn_ret);
            }
            BindingPattern::ObjectPattern(obj) => {
                for p in &obj.properties {
                    if let Some(ke) = p.key.as_expression() {
                        self.eval_effects(ke, env, this_node, fn_ret, true);
                    }
                    let pv = self.next_node();
                    let key = p.key.static_name();
                    if let Some(name) = key.as_ref().and_then(|k| k.as_str()) {
                        self.add_named_read(val, pv, name);
                    } else {
                        self.add_prop_read(val, TaintPropKey::Any, pv);
                    }
                    self.bind_pattern(&p.value, pv, env, this_node, fn_ret);
                }
                if let Some(rest) = &obj.rest {
                    self.bind_pattern(&rest.argument, val, env, this_node, fn_ret);
                }
            }
            BindingPattern::ArrayPattern(arr) => {
                for (i, el_opt) in arr.elements.iter().enumerate() {
                    if let Some(el) = el_opt {
                        let ev = self.next_node();
                        self.add_index_read(val, ev, i);
                        self.add_edge(val, ev);
                        self.bind_pattern(el, ev, env, this_node, fn_ret);
                    }
                }
                if let Some(rest) = &arr.rest {
                    let rest_arr = self.new_container_alloc(ContainerKind::Array);
                    let re = self.next_node();
                    self.add_prop_read(val, TaintPropKey::Any, re);
                    self.add_prop_write(re, rest_arr, TaintPropKey::Any);
                    self.bind_pattern(&rest.argument, rest_arr, env, this_node, fn_ret);
                }
            }
        }
    }

    fn bind_param_pattern(
        &mut self,
        pat: &BindingPattern<'_>,
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) -> usize {
        // With no solve edges left, the private parameter node would stay
        // empty. Its sole edge is to this binding. Supplied inputs can start
        // at the binding directly, including mapped arguments and aliases.
        if self.value_edges.len() >= self.edge_limit {
            if let BindingPattern::BindingIdentifier(id) = pat {
                return self.declare_var(env, id.name.as_str());
            }
        }
        let p_node = self.next_node();
        self.bind_pattern(pat, p_node, env, this_node, fn_ret);
        p_node
    }

    fn write_assignment_target(
        &mut self,
        target: &AssignmentTarget<'_>,
        rhs: usize,
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                self.write_identifier(env, id.name.as_str(), rhs);
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                let obj = self.eval_expr(&m.object, env, this_node, fn_ret);
                self.ensure_self_alloc(obj);
                self.prop_writes
                    .push_named(rhs, obj, m.property.name.as_str());
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                let obj = self.eval_expr(&m.object, env, this_node, fn_ret);
                self.eval_effects(&m.expression, env, this_node, fn_ret, true);
                let key = static_prop_key_of_expr(&m.expression)
                    .or_else(|| self.eval_const_string(&m.expression, env))
                    .map(|s| TaintPropKey::Named(s.into()))
                    .unwrap_or(TaintPropKey::Any);
                self.add_prop_write(rhs, obj, key);
            }
            AssignmentTarget::PrivateFieldExpression(m) => {
                let obj = self.eval_expr(&m.object, env, this_node, fn_ret);
                self.add_prop_write(rhs, obj, TaintPropKey::Any);
            }
            AssignmentTarget::ObjectAssignmentTarget(obj) => {
                for p in &obj.properties {
                    match p {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(id) => {
                            let pv = self.next_node();
                            self.add_prop_read(
                                rhs,
                                TaintPropKey::Named(id.binding.name.as_str().into()),
                                pv,
                            );
                            if let Some(init) = &id.init {
                                let d = self.eval_expr(init, env, this_node, fn_ret);
                                self.add_edge(d, pv);
                            }
                            self.write_identifier(env, id.binding.name.as_str(), pv);
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(prop) => {
                            if let Some(ke) = prop.name.as_expression() {
                                self.eval_effects(ke, env, this_node, fn_ret, true);
                            }
                            let key = prop
                                .name
                                .static_name()
                                .and_then(|s| s.as_str().map(|n| TaintPropKey::Named(n.into())))
                                .unwrap_or(TaintPropKey::Any);
                            let pv = self.next_node();
                            self.add_prop_read(rhs, key, pv);
                            self.write_assignment_target_maybe_default(
                                &prop.binding,
                                pv,
                                env,
                                this_node,
                                fn_ret,
                            );
                        }
                    }
                }
                if let Some(rest) = &obj.rest {
                    self.write_assignment_target(&rest.target, rhs, env, this_node, fn_ret);
                }
            }
            AssignmentTarget::ArrayAssignmentTarget(arr) => {
                for (i, el_opt) in arr.elements.iter().enumerate() {
                    if let Some(el) = el_opt {
                        let ev = self.next_node();
                        self.add_index_read(rhs, ev, i);
                        self.add_edge(rhs, ev);
                        self.write_assignment_target_maybe_default(el, ev, env, this_node, fn_ret);
                    }
                }
                if let Some(rest) = &arr.rest {
                    let rest_arr = self.new_container_alloc(ContainerKind::Array);
                    let re = self.next_node();
                    self.add_prop_read(rhs, TaintPropKey::Any, re);
                    self.add_prop_write(re, rest_arr, TaintPropKey::Any);
                    self.write_assignment_target(&rest.target, rest_arr, env, this_node, fn_ret);
                }
            }
            _ => {}
        }
    }

    fn write_assignment_target_maybe_default(
        &mut self,
        target: &AssignmentTargetMaybeDefault<'_>,
        rhs: usize,
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) {
        match target {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                let def = self.eval_expr(&d.init, env, this_node, fn_ret);
                let merged = self.next_node();
                self.add_edge(rhs, merged);
                self.add_edge(def, merged);
                self.write_assignment_target(&d.binding, merged, env, this_node, fn_ret);
            }
            other => {
                if let Some(t) = other.as_assignment_target() {
                    self.write_assignment_target(t, rhs, env, this_node, fn_ret);
                }
            }
        }
    }

    fn bind_formal_param(
        &mut self,
        param: &FormalParameter<'_>,
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) -> usize {
        let Some(init) = &param.initializer else {
            return self.bind_param_pattern(&param.pattern, env, this_node, fn_ret);
        };
        let p_node = self.next_node();
        let def = self.eval_expr(init, env, this_node, fn_ret);
        self.add_edge(def, p_node);
        self.bind_pattern(&param.pattern, p_node, env, this_node, fn_ret);
        p_node
    }

    fn eval_function(
        &mut self,
        f: &Function<'_>,
        parent_env: usize,
        this_node: Option<usize>,
    ) -> usize {
        let fn_alloc = self.new_alloc_node();
        let fn_env = self.new_child_env(parent_env);
        let fn_this = self.next_node();
        if let Some(tn) = this_node {
            self.add_edge(tn, fn_this);
        }
        let ret = self.next_node();
        let fn_args = self.new_container_alloc(ContainerKind::Array);

        let body_has_use_strict = f.body.as_ref().is_some_and(|b| {
            b.directives
                .iter()
                .any(|d| d.directive.as_str() == "use strict")
        });
        let is_strict = self.strict_depth > 0 || body_has_use_strict;
        let has_simple_params = f.params.rest.is_none()
            && f.params.items.iter().all(|p| {
                p.initializer.is_none() && matches!(p.pattern, BindingPattern::BindingIdentifier(_))
            });
        let param_shadows_arguments = f.params.items.iter().any(|p| {
            matches!(&p.pattern, BindingPattern::BindingIdentifier(id) if id.name.as_str() == "arguments")
        });
        // Bind ECMAScript implicit `arguments` BEFORE evaluating default parameter initializers
        // (e.g. `function f(x, copy = arguments[0])`) unless shadowed by an explicit `arguments`
        // parameter. Nested arrows inherit it lexically.
        if !param_shadows_arguments {
            self.envs[fn_env].vars.insert("arguments", fn_args);
        }

        if body_has_use_strict {
            self.strict_depth += 1;
        }
        let mut params = SmallVec::<[usize; 3]>::with_capacity(f.params.items.len());
        for (idx, p) in f.params.items.iter().enumerate() {
            let p_node = self.bind_formal_param(p, fn_env, Some(fn_this), Some(ret));
            params.push(p_node);
            // Non-strict functions with a simple parameter list maintain a live bidirectional
            // alias between parameter `i` and `arguments[i]` (ES2024 §10.2.11).
            if !is_strict && has_simple_params && !param_shadows_arguments {
                if let BindingPattern::BindingIdentifier(id) = &p.pattern {
                    let var = self.declare_var(fn_env, id.name.as_str());
                    // fn_args is a fresh allocation with its own points-to entry.
                    self.prop_writes.push_index(var, fn_args, idx);
                    self.add_index_read(fn_args, var, idx);
                }
            }
        }
        let rest_param =
            f.params.rest.as_ref().map(|r| {
                self.bind_param_pattern(&r.rest.argument, fn_env, Some(fn_this), Some(ret))
            });
        if let Some(body) = &f.body {
            self.eval_stmts(&body.statements, fn_env, Some(fn_this), Some(ret));
        }
        if body_has_use_strict {
            self.strict_depth -= 1;
        }
        // Captures already refer to node IDs. Nothing in the graph retains
        // references to the function's lexical scope or any nested blocks.
        self.envs.truncate(fn_env);
        self.fn_sigs.insert(
            fn_alloc,
            TaintFnSig {
                this_param: Some(fn_this),
                params: &params,
                rest_param,
                arguments_node: Some(fn_args),
                ret,
            },
        );
        fn_alloc
    }

    fn eval_arrow(
        &mut self,
        arrow: &ArrowFunctionExpression<'_>,
        parent_env: usize,
        this_node: Option<usize>,
    ) -> usize {
        let fn_alloc = self.new_alloc_node();
        let fn_env = self.new_child_env(parent_env);
        let ret = self.next_node();
        let body_has_use_strict = match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => body
                .directives
                .iter()
                .any(|d| d.directive.as_str() == "use strict"),
            _ => false,
        };
        if body_has_use_strict {
            self.strict_depth += 1;
        }
        let mut params = SmallVec::<[usize; 3]>::with_capacity(arrow.params.items.len());
        for p in &arrow.params.items {
            params.push(self.bind_formal_param(p, fn_env, this_node, Some(ret)));
        }
        let rest_param = arrow
            .params
            .rest
            .as_ref()
            .map(|r| self.bind_param_pattern(&r.rest.argument, fn_env, this_node, Some(ret)));
        match &arrow.body {
            ArrowFunctionBody::FunctionBody(body) => {
                self.eval_stmts(&body.statements, fn_env, this_node, Some(ret));
            }
            other => {
                if let Some(e) = other.as_expression() {
                    let v = self.eval_expr(e, fn_env, this_node, Some(ret));
                    self.add_edge(v, ret);
                }
            }
        }
        if body_has_use_strict {
            self.strict_depth -= 1;
        }
        self.envs.truncate(fn_env);
        self.fn_sigs.insert(
            fn_alloc,
            TaintFnSig {
                this_param: None,
                params: &params,
                rest_param,
                arguments_node: None,
                ret,
            },
        );
        fn_alloc
    }

    fn eval_class(&mut self, c: &Class<'_>, env: usize, fn_ret: Option<usize>) -> usize {
        let cls_alloc = self.new_alloc_node();
        let inst_alloc = self.new_alloc_node();
        let mut parent_cls_node = None;
        if let Some(h) = &c.heritage {
            if self.is_global_ident(env, &h.expression, "Map")
                || self.is_global_ident(env, &h.expression, "WeakMap")
            {
                self.container_kinds.insert(inst_alloc, ContainerKind::Map);
            } else if self.is_global_ident(env, &h.expression, "Set")
                || self.is_global_ident(env, &h.expression, "WeakSet")
            {
                self.container_kinds.insert(inst_alloc, ContainerKind::Set);
            } else if self.is_global_ident(env, &h.expression, "Array") {
                self.container_kinds
                    .insert(inst_alloc, ContainerKind::Array);
            }
            let parent_cls = self.eval_expr(&h.expression, env, None, fn_ret);
            self.add_edge(parent_cls, cls_alloc);
            parent_cls_node = Some(parent_cls);
        }
        let mut ctor_params = Vec::new();
        let mut ctor_rest = None;
        let mut ctor_arguments = None;
        // ECMAScript class bodies are always strict mode.
        self.strict_depth += 1;
        for elem in &c.body.body {
            match elem {
                ClassElement::MethodDefinition(m) => {
                    if let Some(ke) = m.key.as_expression() {
                        self.eval_effects(ke, env, Some(cls_alloc), fn_ret, true);
                    }
                    let target_obj = if m.r#static { cls_alloc } else { inst_alloc };
                    let fn_node = self.eval_function(&m.value, env, Some(target_obj));
                    if m.kind == MethodDefinitionKind::Constructor {
                        if let Some(sig) = self.fn_sigs.get(&fn_node) {
                            ctor_params = sig.params.to_vec();
                            ctor_rest = sig.rest_param;
                            ctor_arguments = sig.arguments_node;
                        }
                    } else {
                        let key = m
                            .key
                            .static_name()
                            .and_then(|s| s.as_str().map(|n| TaintPropKey::Named(n.into())))
                            .unwrap_or(TaintPropKey::Any);
                        if m.kind == MethodDefinitionKind::Get {
                            if let Some(sig) = self.fn_sigs.get(&fn_node) {
                                self.add_prop_write(sig.ret, target_obj, key);
                            }
                        } else {
                            self.add_prop_write(fn_node, target_obj, key);
                        }
                    }
                }
                ClassElement::PropertyDefinition(p) => {
                    if let Some(ke) = p.key.as_expression() {
                        self.eval_effects(ke, env, Some(cls_alloc), fn_ret, true);
                    }
                    let target_obj = if p.r#static { cls_alloc } else { inst_alloc };
                    if let Some(val) = &p.value {
                        let vn = self.eval_expr(val, env, Some(target_obj), fn_ret);
                        let key = p
                            .key
                            .static_name()
                            .and_then(|s| s.as_str().map(|n| TaintPropKey::Named(n.into())))
                            .unwrap_or(TaintPropKey::Any);
                        self.add_prop_write(vn, target_obj, key);
                    }
                }
                ClassElement::AccessorProperty(a) => {
                    if let Some(ke) = a.key.as_expression() {
                        self.eval_effects(ke, env, Some(cls_alloc), fn_ret, true);
                    }
                    let target_obj = if a.r#static { cls_alloc } else { inst_alloc };
                    if let Some(val) = &a.value {
                        let vn = self.eval_expr(val, env, Some(target_obj), fn_ret);
                        let key = a
                            .key
                            .static_name()
                            .and_then(|s| s.as_str().map(|n| TaintPropKey::Named(n.into())))
                            .unwrap_or(TaintPropKey::Any);
                        self.add_prop_write(vn, target_obj, key);
                    }
                }
                ClassElement::StaticBlock(sb) => {
                    let child = self.new_child_env(env);
                    self.eval_stmts(&sb.body, child, Some(cls_alloc), None);
                }
                ClassElement::TSIndexSignature(_) => {}
            }
        }
        self.strict_depth -= 1;
        self.class_sigs.insert(
            cls_alloc,
            TaintClassSig {
                instance_node: inst_alloc,
                parent_cls: parent_cls_node,
                ctor_params,
                ctor_rest,
                ctor_arguments,
            },
        );
        cls_alloc
    }

    fn eval_stmts(
        &mut self,
        stmts: &[Statement<'_>],
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) {
        self.predeclare_stmts(stmts, env);
        for s in stmts {
            self.eval_stmt(s, env, this_node, fn_ret);
        }
    }

    fn eval_stmt(
        &mut self,
        stmt: &Statement<'_>,
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) {
        match stmt {
            Statement::BlockStatement(b) => {
                let child = self.new_child_env(env);
                self.eval_stmts(&b.body, child, this_node, fn_ret);
            }
            Statement::ExpressionStatement(e) => {
                self.eval_effects(&e.expression, env, this_node, fn_ret, false);
            }
            Statement::ReturnStatement(r) => {
                if let Some(arg) = &r.argument {
                    let v = self.eval_expr(arg, env, this_node, fn_ret);
                    if let Some(ret) = fn_ret {
                        self.add_edge(v, ret);
                    }
                }
            }
            Statement::ThrowStatement(t) => {
                self.eval_effects(&t.argument, env, this_node, fn_ret, false);
            }
            Statement::IfStatement(i) => {
                self.eval_effects(&i.test, env, this_node, fn_ret, false);
                self.eval_stmt(&i.consequent, env, this_node, fn_ret);
                if let Some(alt) = &i.alternate {
                    self.eval_stmt(alt, env, this_node, fn_ret);
                }
            }
            Statement::SwitchStatement(sw) => {
                let disc = self.eval_expr(&sw.discriminant, env, this_node, fn_ret);
                self.add_sink(disc);
                let child = self.new_child_env(env);
                for case in &sw.cases {
                    if let Some(t) = &case.test {
                        let tn = self.eval_expr(t, child, this_node, fn_ret);
                        self.add_sink(tn);
                    }
                    self.eval_stmts(&case.consequent, child, this_node, fn_ret);
                }
            }
            Statement::WhileStatement(w) => {
                self.eval_effects(&w.test, env, this_node, fn_ret, false);
                self.eval_stmt(&w.body, env, this_node, fn_ret);
            }
            Statement::DoWhileStatement(dw) => {
                self.eval_stmt(&dw.body, env, this_node, fn_ret);
                self.eval_effects(&dw.test, env, this_node, fn_ret, false);
            }
            Statement::ForStatement(f) => {
                let child = self.new_child_env(env);
                if let Some(init) = &f.init {
                    match init {
                        ForStatementInit::VariableDeclaration(vd) => {
                            self.eval_var_decl(vd, child, this_node, fn_ret);
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.eval_effects(e, child, this_node, fn_ret, false);
                            }
                        }
                    }
                }
                if let Some(t) = &f.test {
                    self.eval_effects(t, child, this_node, fn_ret, false);
                }
                if let Some(u) = &f.update {
                    self.eval_effects(u, child, this_node, fn_ret, false);
                }
                self.eval_stmt(&f.body, child, this_node, fn_ret);
            }
            Statement::ForInStatement(fi) => {
                let child = self.new_child_env(env);
                let rhs = self.eval_expr(&fi.right, child, this_node, fn_ret);
                self.bind_for_left(&fi.left, rhs, child, this_node, fn_ret);
                self.eval_stmt(&fi.body, child, this_node, fn_ret);
            }
            Statement::ForOfStatement(fo) => {
                let child = self.new_child_env(env);
                let rhs = self.eval_expr(&fo.right, child, this_node, fn_ret);
                let elem = self.next_node();
                self.add_prop_read(rhs, TaintPropKey::Any, elem);
                self.add_edge(rhs, elem);
                self.bind_for_left(&fo.left, elem, child, this_node, fn_ret);
                self.eval_stmt(&fo.body, child, this_node, fn_ret);
            }
            Statement::LabeledStatement(l) => self.eval_stmt(&l.body, env, this_node, fn_ret),
            Statement::WithStatement(w) => {
                self.eval_effects(&w.object, env, this_node, fn_ret, false);
                self.eval_stmt(&w.body, env, this_node, fn_ret);
            }
            Statement::TryStatement(t) => {
                let te = self.new_child_env(env);
                self.eval_stmts(&t.block.body, te, this_node, fn_ret);
                if let Some(h) = &t.handler {
                    let ce = self.new_child_env(env);
                    if let Some(p) = &h.param {
                        let err_node = self.next_node();
                        self.bind_pattern(&p.pattern, err_node, ce, this_node, fn_ret);
                    }
                    self.eval_stmts(&h.body.body, ce, this_node, fn_ret);
                }
                if let Some(fin) = &t.finalizer {
                    let fe = self.new_child_env(env);
                    self.eval_stmts(&fin.body, fe, this_node, fn_ret);
                }
            }
            Statement::VariableDeclaration(vd) => self.eval_var_decl(vd, env, this_node, fn_ret),
            Statement::FunctionDeclaration(f) => {
                let fn_node = self.eval_function(f, env, this_node);
                if let Some(id) = &f.id {
                    let var = self.declare_var(env, id.name.as_str());
                    self.add_edge(fn_node, var);
                }
            }
            Statement::ClassDeclaration(c) => {
                let cls_node = self.eval_class(c, env, fn_ret);
                if let Some(id) = &c.id {
                    let var = self.declare_var(env, id.name.as_str());
                    self.add_edge(cls_node, var);
                }
            }
            Statement::ImportDeclaration(imp) => {
                if let Some(spec) = imp.source.value.as_str() {
                    let from_dir = self
                        .modules
                        .get(self.current_module_idx)
                        .and_then(|m| m.path.rsplit_once('/').map(|(d, _)| d.to_owned()))
                        .unwrap_or_default();
                    if let Some(target_idx) = self.resolve_module_specifier(spec, true) {
                        self.add_module_edge(self.current_module_idx, target_idx);
                        if self.target_touches_omitted_nm(target_idx) {
                            self.omitted_nm_reachable = true;
                            self.omitted_nm_unbounded = true;
                        }
                        let target_ns = self.target_esm_namespace_alloc(target_idx);
                        if let Some(specifiers) = &imp.specifiers {
                            for sp in specifiers {
                                match sp {
                                    ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                        let local = self.declare_var(env, s.local.name.as_str());
                                        if let Some(imp_name) = module_export_name_str(&s.imported)
                                        {
                                            self.add_prop_read(
                                                target_ns,
                                                TaintPropKey::Named(imp_name.into()),
                                                local,
                                            );
                                        }
                                    }
                                    ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                                        let local = self.declare_var(env, s.local.name.as_str());
                                        self.add_prop_read(
                                            target_ns,
                                            TaintPropKey::Named("default".into()),
                                            local,
                                        );
                                    }
                                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                                        let local = self.declare_var(env, s.local.name.as_str());
                                        self.add_edge(target_ns, local);
                                    }
                                }
                            }
                        }
                    } else {
                        let hits_omitted = self.spec_touches_omitted_nm(&from_dir, spec);
                        if hits_omitted {
                            self.record_omitted_spec(&from_dir, spec, true, None);
                        }
                        if let Some(specifiers) = &imp.specifiers {
                            let is_node_module_pkg = matches!(spec, "module" | "node:module")
                                && !self.modules.is_empty();
                            let is_node_url_pkg =
                                matches!(spec, "url" | "node:url") && !self.modules.is_empty();
                            let (create_req_fn, node_mod_ns) = if is_node_module_pkg {
                                let cr_fn = self.get_or_init_builtin_fn_alloc(
                                    StaticBuiltinFn::ModuleCreateRequire,
                                );
                                let ns = self.get_or_init_node_module_ns_alloc();
                                (Some(cr_fn), Some(ns))
                            } else {
                                (None, None)
                            };
                            let (file_url_fn, node_url_ns) = if is_node_url_pkg {
                                let fu_fn = self.get_or_init_builtin_fn_alloc(
                                    StaticBuiltinFn::UrlFileUrlToPath,
                                );
                                let ns = self.get_or_init_node_url_ns_alloc();
                                (Some(fu_fn), Some(ns))
                            } else {
                                (None, None)
                            };
                            let mark_opaque = !is_node_builtin_specifier(spec);
                            for sp in specifiers {
                                match sp {
                                    ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                        let local = self.declare_var(env, s.local.name.as_str());
                                        if let Some(cr_fn) = create_req_fn {
                                            if module_export_name_str(&s.imported)
                                                == Some("createRequire")
                                            {
                                                self.add_edge(cr_fn, local);
                                            }
                                        } else if let Some(fu_fn) = file_url_fn {
                                            if module_export_name_str(&s.imported)
                                                == Some("fileURLToPath")
                                            {
                                                self.add_edge(fu_fn, local);
                                            }
                                        } else if mark_opaque {
                                            self.opaque_seeds.push(local);
                                            if hits_omitted {
                                                self.omitted_nm_nodes.push(local);
                                            }
                                        }
                                    }
                                    ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                                        let local = self.declare_var(env, s.local.name.as_str());
                                        if let Some(ns) = node_mod_ns {
                                            self.add_edge(ns, local);
                                        } else if let Some(ns) = node_url_ns {
                                            self.add_edge(ns, local);
                                        } else if mark_opaque {
                                            self.opaque_seeds.push(local);
                                            if hits_omitted {
                                                self.omitted_nm_nodes.push(local);
                                            }
                                        }
                                    }
                                    ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                                        let local = self.declare_var(env, s.local.name.as_str());
                                        if let Some(ns) = node_mod_ns {
                                            self.add_edge(ns, local);
                                        } else if let Some(ns) = node_url_ns {
                                            self.add_edge(ns, local);
                                        } else if mark_opaque {
                                            self.opaque_seeds.push(local);
                                            if hits_omitted {
                                                self.omitted_nm_nodes.push(local);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Statement::ExportDefaultDeclaration(exp) => {
                let esm_ns = self
                    .modules
                    .get(self.current_module_idx)
                    .map(|m| m.esm_ns_alloc);
                let exported_val = match &exp.declaration {
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                        let fn_node = self.eval_function(f, env, this_node);
                        if let Some(id) = &f.id {
                            let var = self.declare_var(env, id.name.as_str());
                            self.add_edge(fn_node, var);
                        }
                        Some(fn_node)
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                        let cls_node = self.eval_class(c, env, fn_ret);
                        if let Some(id) = &c.id {
                            let var = self.declare_var(env, id.name.as_str());
                            self.add_edge(cls_node, var);
                        }
                        Some(cls_node)
                    }
                    other => other
                        .as_expression()
                        .map(|e| self.eval_expr(e, env, this_node, fn_ret)),
                };
                if let (Some(ns), Some(v)) = (esm_ns, exported_val) {
                    self.add_prop_write(v, ns, TaintPropKey::Named("default".into()));
                }
            }
            Statement::ExportDeclaration(exp) => {
                let esm_ns = self
                    .modules
                    .get(self.current_module_idx)
                    .map(|m| m.esm_ns_alloc);
                match &exp.declaration {
                    Declaration::VariableDeclaration(vd) => {
                        self.eval_var_decl(vd, env, this_node, fn_ret);
                        if let Some(ns) = esm_ns {
                            for d in &vd.declarations {
                                self.export_pattern_bindings(&d.id, env, ns);
                            }
                        }
                    }
                    Declaration::FunctionDeclaration(f) => {
                        let fn_node = self.eval_function(f, env, this_node);
                        if let Some(id) = &f.id {
                            let var = self.declare_var(env, id.name.as_str());
                            self.add_edge(fn_node, var);
                            if let Some(ns) = esm_ns {
                                self.add_prop_write(
                                    var,
                                    ns,
                                    TaintPropKey::Named(id.name.as_str().into()),
                                );
                            }
                        }
                    }
                    Declaration::ClassDeclaration(c) => {
                        let cls_node = self.eval_class(c, env, fn_ret);
                        if let Some(id) = &c.id {
                            let var = self.declare_var(env, id.name.as_str());
                            self.add_edge(cls_node, var);
                            if let Some(ns) = esm_ns {
                                self.add_prop_write(
                                    var,
                                    ns,
                                    TaintPropKey::Named(id.name.as_str().into()),
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }
            Statement::ExportNamedDeclaration(exp) => {
                if let Some(ns) = self
                    .modules
                    .get(self.current_module_idx)
                    .map(|m| m.esm_ns_alloc)
                {
                    for sp in &exp.specifiers {
                        if let (Some(local_name), Some(exp_name)) = (
                            module_export_name_str(&sp.local),
                            module_export_name_str(&sp.exported),
                        ) {
                            let var = self.lookup_var(env, local_name);
                            self.add_prop_write(var, ns, TaintPropKey::Named(exp_name.into()));
                            if exp_name == "module.exports" {
                                if let Some(m) = self.modules.get_mut(self.current_module_idx) {
                                    m.esm_module_exports_override = Some(var);
                                }
                            }
                        }
                    }
                }
            }
            Statement::ExportFromDeclaration(exp) => {
                if let (Some(ns), Some(spec)) = (
                    self.modules
                        .get(self.current_module_idx)
                        .map(|m| m.esm_ns_alloc),
                    exp.source.value.as_str(),
                ) {
                    let from_dir = self.modules[self.current_module_idx]
                        .path
                        .rsplit_once('/')
                        .map(|(d, _)| d.to_owned())
                        .unwrap_or_default();
                    if let Some(target_idx) = self.resolve_module_specifier(spec, true) {
                        self.add_module_edge(self.current_module_idx, target_idx);
                        if self.target_touches_omitted_nm(target_idx) {
                            self.omitted_nm_reachable = true;
                            self.omitted_nm_unbounded = true;
                        }
                        let target_ns = self.target_esm_namespace_alloc(target_idx);
                        for sp in &exp.specifiers {
                            if let (Some(local_name), Some(exp_name)) = (
                                module_export_name_str(&sp.local),
                                module_export_name_str(&sp.exported),
                            ) {
                                let forwarded = self.next_node();
                                self.add_prop_read(
                                    target_ns,
                                    TaintPropKey::Named(local_name.into()),
                                    forwarded,
                                );
                                self.add_prop_write(
                                    forwarded,
                                    ns,
                                    TaintPropKey::Named(exp_name.into()),
                                );
                                if exp_name == "module.exports" {
                                    if let Some(m) = self.modules.get_mut(self.current_module_idx) {
                                        m.esm_module_exports_override = Some(forwarded);
                                    }
                                }
                            }
                        }
                    } else {
                        self.record_omitted_spec(&from_dir, spec, true, None);
                    }
                }
            }
            Statement::ExportAllDeclaration(exp) => {
                if let (Some(ns), Some(spec)) = (
                    self.modules
                        .get(self.current_module_idx)
                        .map(|m| m.esm_ns_alloc),
                    exp.source.value.as_str(),
                ) {
                    let from_dir = self.modules[self.current_module_idx]
                        .path
                        .rsplit_once('/')
                        .map(|(d, _)| d.to_owned())
                        .unwrap_or_default();
                    if let Some(target_idx) = self.resolve_module_specifier(spec, true) {
                        self.add_module_edge(self.current_module_idx, target_idx);
                        if self.target_touches_omitted_nm(target_idx) {
                            self.omitted_nm_reachable = true;
                            self.omitted_nm_unbounded = true;
                        }
                        let target_ns = self.target_esm_namespace_alloc(target_idx);
                        if let Some(alias) = exp.exported.as_ref().and_then(module_export_name_str)
                        {
                            self.add_prop_write(target_ns, ns, TaintPropKey::Named(alias.into()));
                            if alias == "module.exports" {
                                if let Some(m) = self.modules.get_mut(self.current_module_idx) {
                                    m.esm_module_exports_override = Some(target_ns);
                                }
                            }
                        } else {
                            self.export_star_bridges.push((target_ns, ns));
                            self.export_star_module_edges
                                .push((target_idx, self.current_module_idx));
                        }
                    } else {
                        self.record_omitted_spec(&from_dir, spec, true, None);
                    }
                }
            }
            _ => {}
        }
    }

    fn bind_for_left(
        &mut self,
        left: &ForStatementLeft<'_>,
        rhs: usize,
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) {
        match left {
            ForStatementLeft::VariableDeclaration(vd) => {
                for d in &vd.declarations {
                    self.bind_pattern(&d.id, rhs, env, this_node, fn_ret);
                }
            }
            other => {
                if let Some(t) = other.as_assignment_target() {
                    self.write_assignment_target(t, rhs, env, this_node, fn_ret);
                }
            }
        }
    }

    fn eval_var_decl(
        &mut self,
        vd: &VariableDeclaration<'_>,
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) {
        for d in &vd.declarations {
            if let Some(init) = &d.init {
                let const_str = self.eval_const_string(init, env);
                let v = self.eval_expr(init, env, this_node, fn_ret);
                if let BindingPattern::BindingIdentifier(id) = &d.id {
                    let var = self.declare_var(env, id.name.as_str());
                    self.add_edge(v, var);
                    if vd.kind == VariableDeclarationKind::Const {
                        self.const_strings.insert(var, const_str);
                        if let Some(cp) = self.const_paths.get(v) {
                            self.const_paths.insert(var, cp.cloned());
                        }
                    } else if let Some(s) = const_str {
                        match self.const_strings.get(var) {
                            None => {
                                self.const_strings.insert(var, Some(s));
                            }
                            Some(Some(prev)) if prev == &s => {}
                            _ => {
                                self.const_strings.insert(var, None);
                            }
                        }
                    } else {
                        self.const_strings.insert(var, None);
                        self.const_paths.insert(var, None);
                    }
                } else {
                    self.bind_pattern(&d.id, v, env, this_node, fn_ret);
                }
            } else {
                self.predeclare_pattern(&d.id, env);
            }
        }
    }

    fn eval_proxy_alloc(
        &mut self,
        args: &[Argument<'_>],
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) -> usize {
        let proxy_alloc = self.new_alloc_node();
        let proxy_args: Vec<(usize, bool)> = args
            .iter()
            .map(|a| self.eval_arg(a, env, this_node, fn_ret))
            .collect();
        let has_leading_spread = proxy_args.iter().take(2).any(|(_, sp)| *sp);
        let target_node = self.arg_node_at(&proxy_args, 0);
        let handler_is_empty_obj = !has_leading_spread
            && args
                .get(1)
                .and_then(|a| a.as_expression())
                .is_some_and(|e| {
                    matches!(
                        unwrap_expr(e),
                        Expression::ObjectExpression(o) if o.properties.is_empty()
                    )
                });
        let handler_node = self.arg_node_at(&proxy_args, 1);
        if let Some(t) = target_node {
            self.add_edge(t, proxy_alloc);
        }
        if !handler_is_empty_obj {
            self.opaque_seeds.push(proxy_alloc);
            if let Some(h) = handler_node {
                let get_trap = self.next_node();
                self.add_prop_read(h, TaintPropKey::Named("get".into()), get_trap);
                let trap_res = self.next_node();
                self.pending_calls.push(TaintPendingCall {
                    callee: get_trap,
                    receiver: Some(h),
                    raw_args: target_node.into_iter().map(|n| (n, false)).collect(),
                    static_arg_keys: Some(Vec::new()),
                    result: trap_res,
                    is_new: false,
                    builtin_op_idx: None,
                    optional_synthetic: false,
                });
                self.add_prop_write(trap_res, proxy_alloc, TaintPropKey::Any);

                let apply_trap = self.next_node();
                self.add_prop_read(h, TaintPropKey::Named("apply".into()), apply_trap);
                self.add_edge(apply_trap, proxy_alloc);
            }
        }
        proxy_alloc
    }

    fn eval_arg(
        &mut self,
        arg: &Argument<'_>,
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) -> (usize, bool) {
        match arg {
            Argument::SpreadElement(sp) => {
                let arr = self.eval_expr(&sp.argument, env, this_node, fn_ret);
                let elem = self.next_node();
                self.add_prop_read(arr, TaintPropKey::Any, elem);
                self.add_edge(arr, elem);
                (elem, true)
            }
            other => (
                other
                    .as_expression()
                    .map(|e| self.eval_expr(e, env, this_node, fn_ret))
                    .unwrap_or_else(|| self.next_node()),
                false,
            ),
        }
    }

    fn sink_reflection_args(&mut self, arg_nodes: &[(usize, bool)], target: PropKeyTarget) {
        match target {
            PropKeyTarget::None => {}
            PropKeyTarget::All => {
                for &(n, _) in arg_nodes {
                    self.add_sink(n);
                }
            }
            PropKeyTarget::Exact(key_idx) => {
                let mut saw_spread = false;
                for (i, &(n, is_spread)) in arg_nodes.iter().enumerate() {
                    if is_spread && i <= key_idx {
                        saw_spread = true;
                    }
                    if saw_spread || i == key_idx {
                        self.add_sink(n);
                    }
                }
            }
        }
    }

    fn sink_reflection_apply_array(&mut self, arg_nodes: &[(usize, bool)], arr_idx: usize) {
        let mut saw_spread = false;
        for (i, &(n, is_spread)) in arg_nodes.iter().enumerate() {
            if is_spread && i <= arr_idx {
                saw_spread = true;
            }
            if saw_spread || i == arr_idx {
                let elem = self.next_node();
                self.add_prop_read(n, TaintPropKey::Any, elem);
                self.add_sink(elem);
                self.add_sink(n);
            }
        }
    }

    /// Resolve a node representing ALL possible runtime values that can land in parameter slot
    /// `pos` of a built-in call, accounting for arbitrary `...spread` arguments at or before
    /// `pos` (e.g. `Object.getOwnPropertyDescriptors(...[cfg])`, `Object.create(...[null, descs])`,
    /// `Object.create(...[], descs)`). Exact when no spread precedes `pos`.
    fn arg_node_at(&mut self, arg_nodes: &[(usize, bool)], pos: usize) -> Option<usize> {
        let first_spread = arg_nodes.iter().position(|(_, sp)| *sp);
        if first_spread.is_none_or(|s| pos < s) {
            return arg_nodes.get(pos).map(|(n, _)| *n);
        }
        let s = first_spread.unwrap();
        let mut candidates = Vec::new();
        let mut fixed_before = 0usize;
        for (i, &(n, is_sp)) in arg_nodes.iter().enumerate() {
            if i >= s && fixed_before <= pos {
                candidates.push(n);
            }
            if !is_sp {
                fixed_before += 1;
            }
        }
        match candidates.len() {
            0 => None,
            1 => Some(candidates[0]),
            _ => {
                let joined = self.next_node();
                for c in candidates {
                    self.add_edge(c, joined);
                }
                Some(joined)
            }
        }
    }

    /// Resolve all argument nodes that can land at parameter positions `>= start_pos` (used by
    /// variadic built-ins like `Object.assign(dst, ...sources)`).
    fn arg_nodes_from(&self, arg_nodes: &[(usize, bool)], start_pos: usize) -> Vec<usize> {
        let first_spread = arg_nodes.iter().position(|(_, sp)| *sp);
        match first_spread {
            Some(s) if s <= start_pos => arg_nodes[s..].iter().map(|(n, _)| *n).collect(),
            _ => arg_nodes.iter().skip(start_pos).map(|(n, _)| *n).collect(),
        }
    }

    fn record_getter_fn(&mut self, fn_node: usize, target_node: usize, key: &TaintPropKey) {
        self.add_prop_write(
            fn_node,
            target_node,
            TaintPropKey::Named(GETTER_ANY_SLOT.into()),
        );
        if let TaintPropKey::Named(name) = key {
            self.add_prop_write(
                fn_node,
                target_node,
                TaintPropKey::Named(getter_named_slot(name).into()),
            );
        }
    }

    /// Model ECMAScript `ObjectDefineProperties(target, props)` descriptor map semantics for both
    /// `Object.create(proto, props)` and `Object.defineProperties(target, props)`.
    /// Separates `write_target` (own properties written ONLY onto the created object, never
    /// polluting `proto`) from `receiver_this` (which includes `proto` so getters reading
    /// `this.<inheritedProp>` resolve properties on `proto`!).
    fn apply_descriptor_map(
        &mut self,
        props_node: usize,
        write_target: usize,
        receiver_this: usize,
    ) {
        let desc = self.next_node();
        self.add_prop_read(props_node, TaintPropKey::Any, desc);
        let val = self.next_node();
        self.add_prop_read(desc, TaintPropKey::Named("value".into()), val);
        self.add_prop_write(val, write_target, TaintPropKey::Any);
        let getter = self.next_node();
        self.add_prop_read(desc, TaintPropKey::Named("get".into()), getter);
        self.record_getter_fn(getter, write_target, &TaintPropKey::Any);
        let getter_res = self.next_node();
        self.pending_calls.push(TaintPendingCall {
            callee: getter,
            receiver: Some(receiver_this),
            raw_args: RawArgs::new(),
            static_arg_keys: Some(Vec::new()),
            result: getter_res,
            is_new: false,
            builtin_op_idx: None,
            optional_synthetic: true,
        });
        self.add_prop_write(getter_res, write_target, TaintPropKey::Any);
    }

    #[allow(clippy::too_many_arguments)]
    fn materialize_static_builtin(
        &mut self,
        kind: StaticBuiltinFn,
        receiver_this: Option<usize>,
        raw_args: &[(usize, bool)],
        static_keys: &[Option<String>],
        res: usize,
        extra_sinks: &mut Vec<usize>,
        builtin_ops: &mut BuiltinOps,
        builtin_matched: &mut Vec<bool>,
    ) -> Option<usize> {
        let key_at = |pos: usize| -> TaintPropKey {
            if raw_args
                .iter()
                .take(pos + 1)
                .any(|(_, is_spread)| *is_spread)
            {
                return TaintPropKey::Any;
            }
            static_keys
                .get(pos)
                .and_then(|s| s.as_ref())
                .map(|s| TaintPropKey::Named(s.as_str().into()))
                .unwrap_or(TaintPropKey::Any)
        };
        match kind {
            StaticBuiltinFn::StringOrClone
            | StaticBuiltinFn::JsonPassThrough
            | StaticBuiltinFn::ReflectGetPrototypeOf
            | StaticBuiltinFn::ObjectGetPrototypeOf
            | StaticBuiltinFn::ObjectIdentity => {
                if let Some(a0) = self.arg_node_at(raw_args, 0) {
                    self.add_edge(a0, res);
                }
                None
            }
            StaticBuiltinFn::FunctionProtoCall => {
                let target_fn = receiver_this?;
                let this_arg = self.arg_node_at(raw_args, 0);
                let (shifted_raw_args, shifted_static_keys) =
                    shift_args_past_this(raw_args, static_keys);
                let op_idx = builtin_matched.len();
                builtin_ops.push(PendingBuiltinOp::FnCall {
                    recv: target_fn,
                    this_arg,
                    shifted_raw_args,
                    shifted_static_keys,
                    result: res,
                });
                builtin_matched.push(false);
                Some(op_idx)
            }
            StaticBuiltinFn::FunctionProtoApply => {
                let target_fn = receiver_this?;
                let this_arg = self.arg_node_at(raw_args, 0);
                let args_arr = self.arg_node_at(raw_args, 1);
                let args_arr_from_spread = raw_args.iter().take(2).any(|(_, is_sp)| *is_sp);
                let op_idx = builtin_matched.len();
                builtin_ops.push(PendingBuiltinOp::FnApply {
                    recv: target_fn,
                    this_arg,
                    args_arr,
                    args_arr_from_spread,
                    result: res,
                });
                builtin_matched.push(false);
                Some(op_idx)
            }
            StaticBuiltinFn::FunctionProtoBind => {
                let target_fn = receiver_this?;
                let this_arg = self.arg_node_at(raw_args, 0);
                let (shifted_raw_args, shifted_static_keys) =
                    shift_args_past_this(raw_args, static_keys);
                let op_idx = builtin_matched.len();
                builtin_ops.push(PendingBuiltinOp::FnBind {
                    recv: target_fn,
                    this_arg,
                    shifted_raw_args,
                    shifted_static_keys,
                    result: res,
                });
                builtin_matched.push(false);
                Some(op_idx)
            }
            StaticBuiltinFn::ArrayFrom => {
                let arr = self.new_container_alloc(ContainerKind::Array);
                if let Some(iterable) = self.arg_node_at(raw_args, 0) {
                    let elem = self.next_node();
                    self.add_prop_read(iterable, TaintPropKey::Any, elem);
                    self.add_edge(iterable, elem);
                    if let Some(map_fn) = self.arg_node_at(raw_args, 1) {
                        let mapped = self.next_node();
                        self.pending_calls.push(TaintPendingCall {
                            callee: map_fn,
                            receiver: None,
                            raw_args: smallvec::smallvec![(elem, false)],
                            static_arg_keys: Some(Vec::new()),
                            result: mapped,
                            is_new: false,
                            builtin_op_idx: None,
                            optional_synthetic: false,
                        });
                        self.add_prop_write(mapped, arr, TaintPropKey::Any);
                    } else {
                        self.add_prop_write(elem, arr, TaintPropKey::Any);
                    }
                }
                self.add_edge(arr, res);
                None
            }
            StaticBuiltinFn::ArrayOf => {
                let arr = self.new_container_alloc(ContainerKind::Array);
                let mut saw_sp = false;
                for (i, &(a, is_sp)) in raw_args.iter().enumerate() {
                    if is_sp {
                        saw_sp = true;
                    }
                    let key = if saw_sp {
                        TaintPropKey::Any
                    } else {
                        TaintPropKey::Named(i.to_string().into())
                    };
                    self.add_prop_write(a, arr, key);
                }
                self.add_edge(arr, res);
                None
            }
            StaticBuiltinFn::ArrayProtoSlice
            | StaticBuiltinFn::ArrayProtoFlat
            | StaticBuiltinFn::ArrayProtoConcat => {
                let out_arr = self.new_container_alloc(ContainerKind::Array);
                if let Some(recv) = receiver_this {
                    let concat_args = if kind == StaticBuiltinFn::ArrayProtoConcat {
                        raw_args.to_vec()
                    } else {
                        Vec::new()
                    };
                    let op_idx = builtin_matched.len();
                    builtin_ops.push(PendingBuiltinOp::ArrayTransform {
                        recv,
                        concat_args,
                        allow_string: matches!(
                            kind,
                            StaticBuiltinFn::ArrayProtoSlice | StaticBuiltinFn::ArrayProtoConcat
                        ),
                        allow_array_like: kind == StaticBuiltinFn::ArrayProtoSlice,
                        flatten_once: kind == StaticBuiltinFn::ArrayProtoFlat,
                        out_arr,
                        result: res,
                    });
                    builtin_matched.push(false);
                    Some(op_idx)
                } else {
                    self.add_edge(out_arr, res);
                    None
                }
            }
            StaticBuiltinFn::ObjectHasOwn | StaticBuiltinFn::ReflectHasOrDelete => {
                if let Some(k) = self.arg_node_at(raw_args, 1) {
                    extra_sinks.push(k);
                }
                None
            }
            StaticBuiltinFn::ObjectIs => {
                if let Some(a0) = self.arg_node_at(raw_args, 0) {
                    extra_sinks.push(a0);
                }
                if let Some(a1) = self.arg_node_at(raw_args, 1) {
                    extra_sinks.push(a1);
                }
                None
            }
            StaticBuiltinFn::ObjectKeys => {
                let arr = self.new_container_alloc(ContainerKind::Array);
                self.add_edge(arr, res);
                None
            }
            StaticBuiltinFn::ReflectApply => {
                let target_fn = self.arg_node_at(raw_args, 0)?;
                let this_arg = self.arg_node_at(raw_args, 1);
                let args_arr = self.arg_node_at(raw_args, 2);
                let args_arr_from_spread = raw_args.iter().take(3).any(|(_, is_sp)| *is_sp);
                let op_idx = builtin_matched.len();
                builtin_ops.push(PendingBuiltinOp::FnApply {
                    recv: target_fn,
                    this_arg,
                    args_arr,
                    args_arr_from_spread,
                    result: res,
                });
                builtin_matched.push(false);
                Some(op_idx)
            }
            StaticBuiltinFn::ReflectGet => {
                if let Some(k) = self.arg_node_at(raw_args, 1) {
                    extra_sinks.push(k);
                }
                if let Some(target) = self.arg_node_at(raw_args, 0) {
                    let key = key_at(1);
                    self.add_prop_read(target, key, res);
                }
                None
            }
            StaticBuiltinFn::ReflectSet => {
                if let Some(k) = self.arg_node_at(raw_args, 1) {
                    extra_sinks.push(k);
                }
                if let (Some(target), Some(val)) =
                    (self.arg_node_at(raw_args, 0), self.arg_node_at(raw_args, 2))
                {
                    let key = key_at(1);
                    self.add_prop_write(val, target, key);
                }
                None
            }
            StaticBuiltinFn::ReflectGetOwnPropertyDescriptor
            | StaticBuiltinFn::ObjectGetOwnPropertyDescriptor => {
                if let Some(k) = self.arg_node_at(raw_args, 1) {
                    extra_sinks.push(k);
                }
                if let Some(target) = self.arg_node_at(raw_args, 0) {
                    let key = key_at(1);
                    let desc = self.new_alloc_node();
                    let val = self.next_node();
                    self.add_prop_read(target, key.clone(), val);
                    self.add_prop_write(val, desc, TaintPropKey::Named("value".into()));
                    let getter = self.next_node();
                    let getter_key = match &key {
                        TaintPropKey::Named(name) => {
                            TaintPropKey::Named(getter_named_slot(name).into())
                        }
                        TaintPropKey::Any => TaintPropKey::Named(GETTER_ANY_SLOT.into()),
                    };
                    self.add_prop_read(target, getter_key, getter);
                    self.add_prop_write(getter, desc, TaintPropKey::Named("get".into()));
                    self.add_edge(desc, res);
                }
                None
            }
            StaticBuiltinFn::ObjectGetOwnPropertyDescriptors => {
                let descs = self.new_alloc_node();
                if let Some(target) = self.arg_node_at(raw_args, 0) {
                    let val = self.next_node();
                    self.add_prop_read(target, TaintPropKey::Any, val);
                    let desc = self.new_alloc_node();
                    self.add_prop_write(val, desc, TaintPropKey::Named("value".into()));
                    let getter = self.next_node();
                    self.add_prop_read(target, TaintPropKey::Named(GETTER_ANY_SLOT.into()), getter);
                    self.add_prop_write(getter, desc, TaintPropKey::Named("get".into()));
                    self.add_prop_write(desc, descs, TaintPropKey::Any);
                }
                self.add_edge(descs, res);
                None
            }
            StaticBuiltinFn::ReflectDefineProperty | StaticBuiltinFn::ObjectDefineProperty => {
                if let Some(k) = self.arg_node_at(raw_args, 1) {
                    extra_sinks.push(k);
                }
                if let (Some(target), Some(desc)) =
                    (self.arg_node_at(raw_args, 0), self.arg_node_at(raw_args, 2))
                {
                    let key = key_at(1);
                    let val = self.next_node();
                    self.add_prop_read(desc, TaintPropKey::Named("value".into()), val);
                    self.add_prop_write(val, target, key.clone());
                    let getter = self.next_node();
                    self.add_prop_read(desc, TaintPropKey::Named("get".into()), getter);
                    self.record_getter_fn(getter, target, &key);
                    let getter_res = self.next_node();
                    self.pending_calls.push(TaintPendingCall {
                        callee: getter,
                        receiver: Some(target),
                        raw_args: RawArgs::new(),
                        static_arg_keys: Some(Vec::new()),
                        result: getter_res,
                        is_new: false,
                        builtin_op_idx: None,
                        optional_synthetic: true,
                    });
                    self.add_prop_write(getter_res, target, key);
                    if kind == StaticBuiltinFn::ObjectDefineProperty {
                        self.add_edge(target, res);
                    }
                }
                None
            }
            StaticBuiltinFn::ReflectSetPrototypeOf | StaticBuiltinFn::ObjectSetPrototypeOf => {
                if let (Some(target), Some(proto)) =
                    (self.arg_node_at(raw_args, 0), self.arg_node_at(raw_args, 1))
                {
                    self.add_edge(proto, target);
                    if kind == StaticBuiltinFn::ObjectSetPrototypeOf {
                        self.add_edge(target, res);
                    }
                }
                None
            }
            StaticBuiltinFn::ObjectAssign => {
                if let Some(dst) = self.arg_node_at(raw_args, 0) {
                    for src in self.arg_nodes_from(raw_args, 1) {
                        self.property_copies.push((src, dst));
                    }
                    self.add_edge(dst, res);
                }
                None
            }
            StaticBuiltinFn::ObjectCreate => {
                let created = self.new_alloc_node();
                if let Some(proto) = self.arg_node_at(raw_args, 0) {
                    self.add_edge(proto, created);
                }
                if let Some(props) = self.arg_node_at(raw_args, 1) {
                    let created_own = self.new_alloc_node();
                    self.apply_descriptor_map(props, created_own, created);
                    self.add_edge(created_own, created);
                }
                self.add_edge(created, res);
                None
            }
            StaticBuiltinFn::ObjectDefineProperties => {
                if let Some(target) = self.arg_node_at(raw_args, 0) {
                    if let Some(props) = self.arg_node_at(raw_args, 1) {
                        self.apply_descriptor_map(props, target, target);
                    }
                    self.add_edge(target, res);
                }
                None
            }
            StaticBuiltinFn::ObjectValues => {
                let arr = self.new_container_alloc(ContainerKind::Array);
                if let Some(o) = self.arg_node_at(raw_args, 0) {
                    let elem = self.next_node();
                    self.add_prop_read(o, TaintPropKey::Any, elem);
                    self.add_prop_write(elem, arr, TaintPropKey::Any);
                }
                self.add_edge(arr, res);
                None
            }
            StaticBuiltinFn::ObjectEntries => {
                let arr = self.new_container_alloc(ContainerKind::Array);
                if let Some(o) = self.arg_node_at(raw_args, 0) {
                    let elem = self.next_node();
                    self.add_prop_read(o, TaintPropKey::Any, elem);
                    let pair = self.new_container_alloc(ContainerKind::Array);
                    self.add_prop_write(elem, pair, TaintPropKey::Named("1".into()));
                    self.add_prop_write(elem, pair, TaintPropKey::Any);
                    self.add_prop_write(pair, arr, TaintPropKey::Any);
                }
                self.add_edge(arr, res);
                None
            }
            StaticBuiltinFn::ObjectFromEntries => {
                let obj = self.new_alloc_node();
                if let Some(entries) = self.arg_node_at(raw_args, 0) {
                    let pair = self.next_node();
                    self.add_prop_read(entries, TaintPropKey::Any, pair);
                    let val = self.next_node();
                    self.add_prop_read(pair, TaintPropKey::Named("1".into()), val);
                    self.add_prop_read(pair, TaintPropKey::Any, val);
                    self.add_prop_write(val, obj, TaintPropKey::Any);
                }
                self.add_edge(obj, res);
                None
            }
            StaticBuiltinFn::ModuleCreateRequire => {
                let arg0 = self.arg_node_at(raw_args, 0);
                let caller_mod = self
                    .node_modules
                    .get(res)
                    .copied()
                    .unwrap_or(self.current_module_idx);
                let op_idx = builtin_matched.len();
                builtin_ops.push(PendingBuiltinOp::ModuleCreateRequire {
                    arg0,
                    caller_mod,
                    result: res,
                });
                builtin_matched.push(false);
                Some(op_idx)
            }
            StaticBuiltinFn::UrlFileUrlToPath => {
                if let Some(a0) = self.arg_node_at(raw_args, 0) {
                    self.add_edge(a0, res);
                }
                None
            }
        }
    }

    fn eval_identifier(&mut self, env: usize, name: &str) -> (usize, bool) {
        let (node, local) = self.resolve_binding(env, name);
        if !local {
            match name {
                "Object" => {
                    self.unresolved_global_allocs.remove(&node);
                    let ga = self.get_or_init_global_alloc(StaticGlobalObj::Object);
                    self.add_edge(ga, node);
                }
                "Reflect" => {
                    self.unresolved_global_allocs.remove(&node);
                    let ga = self.get_or_init_global_alloc(StaticGlobalObj::Reflect);
                    self.add_edge(ga, node);
                }
                "JSON" => {
                    self.unresolved_global_allocs.remove(&node);
                    let ga = self.get_or_init_global_alloc(StaticGlobalObj::Json);
                    self.add_edge(ga, node);
                }
                "Function" => {
                    self.unresolved_global_allocs.remove(&node);
                    let ga = self.get_or_init_global_alloc(StaticGlobalObj::Function);
                    self.add_edge(ga, node);
                }
                "Array" => {
                    self.unresolved_global_allocs.remove(&node);
                    let ga = self.get_or_init_global_alloc(StaticGlobalObj::Array);
                    self.add_edge(ga, node);
                }
                "String" | "structuredClone" => {
                    self.unresolved_global_allocs.remove(&node);
                    let fa = self.get_or_init_builtin_fn_alloc(StaticBuiltinFn::StringOrClone);
                    self.add_edge(fa, node);
                }
                _ => {}
            }
        }
        (node, local)
    }

    // A direct member call has a private read result, used only as its
    // callee. Once the initial edges fill the budget, no property read can
    // gain an allocation. Share an empty dispatch slot, never its provenance:
    // the receiver still flows to the result and to supplied-input exposures.
    fn member_callee(&mut self, receiver: usize, method: Option<&str>) -> usize {
        if self.value_edges.len() >= self.edge_limit {
            if let Some(empty) = self.empty_member_callee {
                return empty;
            }
            let empty = self.next_node();
            self.empty_member_callee = Some(empty);
            return empty;
        }
        let callee = self.next_node();
        if let Some(name) = method {
            self.add_named_read(receiver, callee, name);
        } else {
            self.add_prop_read(receiver, TaintPropKey::Any, callee);
        }
        callee
    }

    fn eval_call(
        &mut self,
        call: &CallExpression<'_>,
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) -> usize {
        let res = self.next_node();
        let member = static_member_parts(&call.callee);
        let recv_node = member.map(|(r, m)| (self.eval_expr(r, env, this_node, fn_ret), m));
        let (callee_node, call_receiver) = if let Some((rn, method)) = recv_node {
            (self.member_callee(rn, Some(method)), Some(rn))
        } else if let Expression::ComputedMemberExpression(cm) = unwrap_expr(&call.callee) {
            let rn = self.eval_expr(&cm.object, env, this_node, fn_ret);
            self.eval_effects(&cm.expression, env, this_node, fn_ret, true);
            (self.member_callee(rn, None), Some(rn))
        } else {
            (self.eval_expr(&call.callee, env, this_node, fn_ret), None)
        };

        let mut arg_nodes = RawArgs::with_capacity(call.arguments.len());
        let mut static_arg_keys = Vec::new();
        // Empty member dispatch cannot consume keys via a resolved callee.
        // Built-in Map operations and call/bind still consult them directly.
        let dispatch_keys = self.empty_member_callee != Some(callee_node)
            || matches!(recv_node, Some((_, "call" | "bind")));
        let map_key = matches!(recv_node, Some((_, "get" | "set")));
        for (idx, a) in call.arguments.iter().enumerate() {
            // Only skip pure constant lookups. Complex expressions may record
            // require.resolve paths even if their string value isn't retained.
            if !(dispatch_keys || (idx == 0 && map_key))
                && matches!(
                    a.as_expression(),
                    Some(Expression::Identifier(_) | Expression::StringLiteral(_))
                )
            {
                arg_nodes.push(self.eval_arg(a, env, this_node, fn_ret));
                continue;
            }
            let (arg, key) = match a.as_expression() {
                Some(Expression::Identifier(id)) => {
                    // eval_const_string would resolve the same binding again.
                    let (node, local) = self.eval_identifier(env, id.name.as_str());
                    let key = if local {
                        self.const_strings.get(node).flatten().cloned()
                    } else {
                        None
                    };
                    ((node, false), key)
                }
                other => (
                    self.eval_arg(a, env, this_node, fn_ret),
                    other.and_then(|e| self.eval_const_string(e, env)),
                ),
            };
            arg_nodes.push(arg);
            if let Some(value) = key {
                if static_arg_keys.is_empty() {
                    static_arg_keys.resize_with(call.arguments.len(), || None);
                }
                static_arg_keys[idx] = Some(value);
            }
        }
        // 1. Reflection & sensitive built-in sinks (identical call shapes to `AstPatcher`).
        //    In multi-module archive mode, CommonJS `require` / `module.require` and `createRequire`
        //    are modeled as first-class points-to allocations dispatched inside `solve()`, so local
        //    shadowing (`const require = ...` in ESM), rebinding (`require = ...` in CJS), and
        //    `createRequire(new URL(..., import.meta.url))` all preserve exact runtime semantics!
        if self.modules.is_empty() && self.is_global_ident(env, &call.callee, "require") {
            self.opaque_seeds.push(res);
            for &(n, _) in &arg_nodes {
                self.add_sink(n);
            }
            return res;
        }
        if self.is_global_ident(env, &call.callee, "RegExp")
            || self.is_global_ident(env, &call.callee, "Function")
        {
            for &(n, _) in &arg_nodes {
                self.add_sink(n);
            }
            return res;
        }
        if let Some(target) = classify_reflection_fn(&call.callee) {
            self.sink_reflection_args(&arg_nodes, target);
        } else if let Some((recv, method)) = member {
            match method {
                "bind" => {
                    if let Some(target) = classify_reflection_fn(recv) {
                        self.sink_reflection_args(&arg_nodes, target.shift_forward(1));
                    }
                }
                "call" => {
                    if let Some(target) = classify_reflection_fn(recv) {
                        self.sink_reflection_args(&arg_nodes, target.shift_forward(1));
                    } else if let Some((_, inner_m)) = static_member_parts(recv) {
                        if matches!(inner_m, "call" | "apply") {
                            if let Some(first) = call.arguments.first() {
                                if first.is_spread() {
                                    for &(n, _) in &arg_nodes {
                                        self.add_sink(n);
                                    }
                                } else if let Some(fe) = first.as_expression() {
                                    if let Some(target) = classify_reflection_fn(fe) {
                                        if inner_m == "call" {
                                            self.sink_reflection_args(
                                                &arg_nodes,
                                                target.shift_forward(2),
                                            );
                                        } else {
                                            self.sink_reflection_apply_array(&arg_nodes, 2);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                "apply" => {
                    if self.is_global_ident(env, recv, "Reflect") {
                        if let Some(first) = call.arguments.first() {
                            if first.is_spread() {
                                for &(n, _) in &arg_nodes {
                                    self.add_sink(n);
                                }
                            } else if let Some(fe) = first.as_expression() {
                                if classify_reflection_fn(fe).is_some()
                                    || matches!(
                                        static_member_parts(fe),
                                        Some((orig, "call")) if classify_reflection_fn(orig).is_some()
                                    )
                                {
                                    self.sink_reflection_apply_array(&arg_nodes, 2);
                                }
                            }
                        }
                    } else if classify_reflection_fn(recv).is_some()
                        || matches!(
                            static_member_parts(recv),
                            Some((orig, "call")) if classify_reflection_fn(orig).is_some()
                        )
                    {
                        self.sink_reflection_apply_array(&arg_nodes, 1);
                    }
                }
                _ => {}
            }
            // Indirect prototype mutators (`Array.prototype.push.call(rows, cfg)`,
            // `Map.prototype.set.apply(m, [...])`) mutate arg 0 outside normal receiver dispatch:
            // conservatively mark arg 0 opaque so subsequent reads fail closed.
            if matches!(method, "call" | "apply") {
                if let Some((proto_obj, mutator)) = static_member_parts(recv) {
                    if matches!(mutator, "push" | "unshift" | "splice" | "set" | "add")
                        && matches!(static_member_parts(proto_obj), Some((_, "prototype")))
                    {
                        if let Some(&(target_arg, _)) = arg_nodes.first() {
                            self.opaque_seeds.push(target_arg);
                        }
                    }
                }
            }
        }

        // 2. Global built-in constructors (`Array`, `Proxy.revocable`, `Array.of`/`from`).
        //    Static helpers on `Object`/`Reflect`/`JSON` and `String`/`structuredClone` are
        //    modeled as first-class points-to allocations solved inside `solve()` (never early-
        //    returned here!), so separate declaration+assignment, closure rebinding, indirect
        //    passing, and `.call(...args)` / `.apply` / `.bind` all work uniformly.
        if self.is_global_ident(env, &call.callee, "Array") {
            let arr = self.new_container_alloc(ContainerKind::Array);
            let mut saw_sp = false;
            for (i, &(a, is_sp)) in arg_nodes.iter().enumerate() {
                if is_sp {
                    saw_sp = true;
                }
                let key = if saw_sp {
                    TaintPropKey::Any
                } else {
                    TaintPropKey::Named(i.to_string().into())
                };
                self.add_prop_write(a, arr, key);
            }
            self.add_edge(arr, res);
            return res;
        }
        if let Some((recv, method)) = member {
            if self.is_global_ident(env, recv, "Proxy") && method == "revocable" {
                let proxy_alloc = self.eval_proxy_alloc(&call.arguments, env, this_node, fn_ret);
                let wrapper = self.new_alloc_node();
                self.add_prop_write(proxy_alloc, wrapper, TaintPropKey::Named("proxy".into()));
                self.add_edge(wrapper, res);
                return res;
            }
            if self.is_global_ident(env, recv, "Array") && matches!(method, "of" | "from") {
                let arr = self.new_container_alloc(ContainerKind::Array);
                if method == "of" {
                    let mut saw_sp = false;
                    for (i, &(a, is_sp)) in arg_nodes.iter().enumerate() {
                        if is_sp {
                            saw_sp = true;
                        }
                        let key = if saw_sp {
                            TaintPropKey::Any
                        } else {
                            TaintPropKey::Named(i.to_string().into())
                        };
                        self.add_prop_write(a, arr, key);
                    }
                } else if let Some(iterable) = self.arg_node_at(&arg_nodes, 0) {
                    let elem = self.next_node();
                    self.add_prop_read(iterable, TaintPropKey::Any, elem);
                    self.add_edge(iterable, elem);
                    if let Some(map_fn) = self.arg_node_at(&arg_nodes, 1) {
                        let mapped = self.next_node();
                        self.pending_calls.push(TaintPendingCall {
                            callee: map_fn,
                            receiver: None,
                            raw_args: smallvec::smallvec![(elem, false)],
                            static_arg_keys: Some(Vec::new()),
                            result: mapped,
                            is_new: false,
                            builtin_op_idx: None,
                            optional_synthetic: false,
                        });
                        self.add_prop_write(mapped, arr, TaintPropKey::Any);
                    } else {
                        self.add_prop_write(elem, arr, TaintPropKey::Any);
                    }
                }
                self.add_edge(arr, res);
                return res;
            }
        }

        // 3. Receiver method calls: NEVER early-return before pushing `TaintPendingCall`!
        //    Attach a type-verified `PendingBuiltinOp` so built-in `Map`/`Set`/`Array`/string/
        //    function semantics activate inside `solve()` ONLY when the receiver matches that
        //    runtime kind, while plain objects with custom `.get()`/`.slice()`/etc. run their own
        //    user method cleanly.
        let builtin_op_idx = if let Some((rn, method)) = recv_node {
            let leading_spread = arg_nodes.first().is_some_and(|(_, sp)| *sp);
            let op = match method {
                "set" => {
                    let key = if leading_spread {
                        TaintPropKey::Any
                    } else {
                        static_arg_keys
                            .first()
                            .and_then(|s| s.as_ref())
                            .map(|s| TaintPropKey::Named(s.as_str().into()))
                            .unwrap_or(TaintPropKey::Any)
                    };
                    let key_arg = self.arg_node_at(&arg_nodes, 0);
                    let val_arg = self.arg_node_at(&arg_nodes, 1);
                    Some(PendingBuiltinOp::MapSet {
                        recv: rn,
                        key_arg,
                        key,
                        val_arg,
                        result: res,
                    })
                }
                "get" => {
                    let key = if leading_spread {
                        TaintPropKey::Any
                    } else {
                        static_arg_keys
                            .first()
                            .and_then(|s| s.as_ref())
                            .map(|s| TaintPropKey::Named(s.as_str().into()))
                            .unwrap_or(TaintPropKey::Any)
                    };
                    let key_arg = self.arg_node_at(&arg_nodes, 0);
                    Some(PendingBuiltinOp::MapGet {
                        recv: rn,
                        key_arg,
                        key,
                        result: res,
                    })
                }
                "add" => {
                    let elem_arg = self.arg_node_at(&arg_nodes, 0);
                    Some(PendingBuiltinOp::SetAdd {
                        recv: rn,
                        elem_arg,
                        result: res,
                    })
                }
                "has" | "delete" => {
                    let key_arg = self.arg_node_at(&arg_nodes, 0);
                    Some(PendingBuiltinOp::LookupPredicate {
                        recv: rn,
                        key_arg,
                        allow_map: true,
                        allow_set: true,
                        allow_array: false,
                        allow_string: false,
                    })
                }
                "includes" | "indexOf" | "lastIndexOf" => {
                    let key_arg = self.arg_node_at(&arg_nodes, 0);
                    Some(PendingBuiltinOp::LookupPredicate {
                        recv: rn,
                        key_arg,
                        allow_map: false,
                        allow_set: false,
                        allow_array: true,
                        allow_string: true,
                    })
                }
                "push" | "unshift" => Some(PendingBuiltinOp::ArrayPush {
                    recv: rn,
                    args: arg_nodes.to_vec(),
                }),
                "splice" => {
                    let removed_arr = self.new_container_alloc(ContainerKind::Array);
                    let inserted = self
                        .arg_nodes_from(&arg_nodes, 2)
                        .into_iter()
                        .map(|n| (n, false))
                        .collect();
                    Some(PendingBuiltinOp::ArraySplice {
                        recv: rn,
                        inserted,
                        removed_arr,
                        result: res,
                    })
                }
                "pop" | "shift" => Some(PendingBuiltinOp::ArrayElemRead {
                    recv: rn,
                    allow_string: false,
                    result: res,
                }),
                "at" => Some(PendingBuiltinOp::ArrayElemRead {
                    recv: rn,
                    allow_string: true,
                    result: res,
                }),
                "values" => {
                    let iter_arr = self.new_container_alloc(ContainerKind::Array);
                    Some(PendingBuiltinOp::ContainerValues {
                        recv: rn,
                        iter_arr,
                        result: res,
                    })
                }
                "entries" => {
                    let iter_arr = self.new_container_alloc(ContainerKind::Array);
                    let pair = self.new_container_alloc(ContainerKind::Array);
                    Some(PendingBuiltinOp::ContainerEntries {
                        recv: rn,
                        iter_arr,
                        pair,
                        result: res,
                    })
                }
                "trim" | "trimStart" | "trimEnd" | "toLowerCase" | "toUpperCase"
                | "toLocaleLowerCase" | "toLocaleUpperCase" | "substring" | "substr"
                | "normalize" | "toString" | "valueOf" | "replace" | "replaceAll" => {
                    Some(PendingBuiltinOp::StringTransform {
                        recv: rn,
                        result: res,
                    })
                }
                "slice" | "concat" | "reverse" | "flat" | "toReversed" | "toSorted"
                | "toSpliced" => {
                    let out_arr = self.new_container_alloc(ContainerKind::Array);
                    let concat_args = if method == "concat" {
                        arg_nodes.to_vec()
                    } else {
                        Vec::new()
                    };
                    Some(PendingBuiltinOp::ArrayTransform {
                        recv: rn,
                        concat_args,
                        allow_string: matches!(method, "slice" | "concat"),
                        allow_array_like: false,
                        flatten_once: method == "flat",
                        out_arr,
                        result: res,
                    })
                }
                "map" | "flatMap" | "filter" | "forEach" | "find" | "findLast" | "every"
                | "some" | "findIndex" | "findLastIndex" => {
                    let elem = self.next_node();
                    let cb_res = self.next_node();
                    let out_arr = matches!(method, "map" | "flatMap" | "filter")
                        .then(|| self.new_container_alloc(ContainerKind::Array));
                    let cb = self.arg_node_at(&arg_nodes, 0);
                    let this_arg = self.arg_node_at(&arg_nodes, 1);
                    Some(PendingBuiltinOp::ContainerCallback {
                        recv: rn,
                        cb,
                        this_arg,
                        allow_map_set: method == "forEach",
                        elem,
                        cb_res,
                        out_arr,
                        out_arr_copies_elem: method == "filter",
                        returns_elem: matches!(method, "find" | "findLast"),
                        result: res,
                    })
                }
                "reduce" | "reduceRight" => {
                    let elem = self.next_node();
                    let acc = self.next_node();
                    let cb_res = self.next_node();
                    let cb = self.arg_node_at(&arg_nodes, 0);
                    let init = self.arg_node_at(&arg_nodes, 1);
                    Some(PendingBuiltinOp::ArrayReduce {
                        recv: rn,
                        cb,
                        init,
                        elem,
                        acc,
                        cb_res,
                        result: res,
                    })
                }
                "call" => {
                    let this_arg = self.arg_node_at(&arg_nodes, 0);
                    let (shifted_raw_args, shifted_static_keys) =
                        shift_call_args(&arg_nodes, &static_arg_keys);
                    Some(PendingBuiltinOp::FnCall {
                        recv: rn,
                        this_arg,
                        shifted_raw_args,
                        shifted_static_keys,
                        result: res,
                    })
                }
                "apply" => {
                    let this_arg = self.arg_node_at(&arg_nodes, 0);
                    let args_arr = self.arg_node_at(&arg_nodes, 1);
                    let args_arr_from_spread = arg_nodes.iter().take(2).any(|(_, is_sp)| *is_sp);
                    Some(PendingBuiltinOp::FnApply {
                        recv: rn,
                        this_arg,
                        args_arr,
                        args_arr_from_spread,
                        result: res,
                    })
                }
                "bind" => {
                    let this_arg = self.arg_node_at(&arg_nodes, 0);
                    let (shifted_raw_args, shifted_static_keys) =
                        shift_call_args(&arg_nodes, &static_arg_keys);
                    Some(PendingBuiltinOp::FnBind {
                        recv: rn,
                        this_arg,
                        shifted_raw_args,
                        shifted_static_keys,
                        result: res,
                    })
                }
                _ => None,
            };
            op.map(|builtin| {
                let idx = self.pending_builtin_ops.len();
                self.pending_builtin_ops.push(builtin);
                idx
            })
        } else {
            None
        };

        self.pending_calls.push(TaintPendingCall {
            callee: callee_node,
            receiver: call_receiver,
            raw_args: arg_nodes,
            static_arg_keys: (!static_arg_keys.is_empty()
                && self.empty_member_callee != Some(callee_node))
            .then_some(static_arg_keys),
            result: res,
            is_new: false,
            builtin_op_idx,
            optional_synthetic: false,
        });
        res
    }

    fn record_literal(&mut self, start: u32, end: u32, node: usize) {
        // The node and every incident edge must survive, but only writable
        // modules can emit replacements. Single-file analysis has no module row.
        if !self
            .modules
            .get(self.current_module_idx)
            .is_some_and(|m| m.read_only)
        {
            self.span_nodes[self.current_module_idx].push((start, end, node));
        }
    }

    // Unused results and direct sinks still evaluate in source order. Only
    // omit isolated non-text leaves and unary results: they have no recorded
    // span, allocation or incoming edge. A typeof operand is itself a sink.
    fn eval_effects(
        &mut self,
        expr: &Expression<'_>,
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
        as_sink: bool,
    ) {
        match expr {
            Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::BigIntLiteral(_) => {}
            Expression::UnaryExpression(u) => self.eval_effects(
                &u.argument,
                env,
                this_node,
                fn_ret,
                u.operator == UnaryOperator::Typeof,
            ),
            _ => {
                let node = self.eval_expr(expr, env, this_node, fn_ret);
                if as_sink {
                    self.add_sink(node);
                }
            }
        }
    }

    fn eval_expr(
        &mut self,
        expr: &Expression<'_>,
        env: usize,
        this_node: Option<usize>,
        fn_ret: Option<usize>,
    ) -> usize {
        match expr {
            Expression::StringLiteral(s) => {
                let n = self.next_node();
                self.record_literal(s.span.start, s.span.end, n);
                n
            }
            Expression::TemplateLiteral(t) => {
                let n = self.next_node();
                if t.expressions.is_empty() && t.quasis.len() == 1 {
                    self.record_literal(t.span.start, t.span.end, n);
                } else {
                    for e in &t.expressions {
                        let en = self.eval_expr(e, env, this_node, fn_ret);
                        self.add_edge(en, n);
                    }
                }
                n
            }
            Expression::TaggedTemplateExpression(t) => {
                self.eval_effects(&t.tag, env, this_node, fn_ret, false);
                for e in &t.quasi.expressions {
                    let en = self.eval_expr(e, env, this_node, fn_ret);
                    self.add_sink(en);
                }
                self.next_node()
            }
            Expression::ImportExpression(imp) => {
                let sn = self.eval_expr(&imp.source, env, this_node, fn_ret);
                self.add_sink(sn);
                if let Some(o) = &imp.options {
                    self.eval_effects(o, env, this_node, fn_ret, false);
                }
                let res = self.next_node();
                let spec_opt = self.eval_const_string(&imp.source, env);
                let from_dir = self
                    .modules
                    .get(self.current_module_idx)
                    .and_then(|m| m.path.rsplit_once('/').map(|(d, _)| d.to_owned()))
                    .unwrap_or_default();
                let mut resolved = false;
                let mut known_builtin = false;
                if let Some(ref spec) = spec_opt {
                    if let Some(target_idx) = self.resolve_module_specifier(spec, true) {
                        self.add_module_edge(self.current_module_idx, target_idx);
                        if self.target_touches_omitted_nm(target_idx) {
                            self.omitted_nm_reachable = true;
                            self.omitted_nm_unbounded = true;
                        }
                        let target_ns = self.target_esm_namespace_alloc(target_idx);
                        self.add_edge(target_ns, res);
                        resolved = true;
                    } else if is_node_builtin_specifier(spec) {
                        known_builtin = true;
                        if matches!(spec.as_str(), "module" | "node:module")
                            && !self.modules.is_empty()
                        {
                            let ns = self.get_or_init_node_module_ns_alloc();
                            self.add_edge(ns, res);
                        } else if matches!(spec.as_str(), "url" | "node:url")
                            && !self.modules.is_empty()
                        {
                            let ns = self.get_or_init_node_url_ns_alloc();
                            self.add_edge(ns, res);
                        }
                    }
                }
                if !resolved && !known_builtin {
                    self.opaque_seeds.push(res);
                    match spec_opt.as_deref() {
                        None => self.record_dynamic_omitted(Some(res)),
                        Some(s) => self.record_omitted_spec(&from_dir, s, true, Some(res)),
                    }
                    let could_hit_archive = match spec_opt.as_deref() {
                        None => true,
                        Some(s) => s.starts_with('.') || s.starts_with('#'),
                    };
                    if could_hit_archive {
                        self.module_dynamic_imports.insert(self.current_module_idx);
                    }
                }
                res
            }
            Expression::Identifier(id) => self.eval_identifier(env, id.name.as_str()).0,
            Expression::ThisExpression(_) => this_node.unwrap_or_else(|| self.next_node()),
            Expression::ObjectExpression(obj) => {
                let alloc = self.new_alloc_node();
                for pk in &obj.properties {
                    match pk {
                        ObjectPropertyKind::SpreadProperty(sp) => {
                            let sv = self.eval_expr(&sp.argument, env, this_node, fn_ret);
                            self.add_edge(sv, alloc);
                        }
                        ObjectPropertyKind::ObjectProperty(prop) => {
                            if let Some(ke) = prop.key.as_expression() {
                                self.eval_effects(ke, env, this_node, fn_ret, true);
                            }
                            let key = prop.key.static_name();
                            let name = key.as_ref().and_then(|k| k.as_str());
                            if prop.kind == PropertyKind::Get {
                                let key = name
                                    .map(|n| TaintPropKey::Named(n.into()))
                                    .unwrap_or(TaintPropKey::Any);
                                let fn_node = self.eval_expr(&prop.value, env, Some(alloc), fn_ret);
                                self.record_getter_fn(fn_node, alloc, &key);
                                if let Some(sig) = self.fn_sigs.get(&fn_node) {
                                    self.add_prop_write(sig.ret, alloc, key);
                                }
                            } else {
                                let vn = self.eval_expr(&prop.value, env, Some(alloc), fn_ret);
                                if prop.kind == PropertyKind::Init
                                    && !prop.method
                                    && !prop.shorthand
                                    && name == Some("__proto__")
                                {
                                    self.add_edge(vn, alloc);
                                }
                                // Object and array literals already point to themselves.
                                if let Some(name) = name {
                                    self.prop_writes.push_named(vn, alloc, name);
                                } else {
                                    self.prop_writes.push((vn, alloc, TaintPropKey::Any));
                                }
                            }
                        }
                    }
                }
                alloc
            }
            Expression::ArrayExpression(arr) => {
                let alloc = self.new_container_alloc(ContainerKind::Array);
                let start = self.array_literal_elems.start();
                let mut saw_elision = false;
                for (i, el) in arr.elements.iter().enumerate() {
                    match el {
                        ArrayExpressionElement::SpreadElement(sp) => {
                            let sv = self.eval_expr(&sp.argument, env, this_node, fn_ret);
                            let elem = self.next_node();
                            self.add_prop_read(sv, TaintPropKey::Any, elem);
                            self.add_prop_write(elem, alloc, TaintPropKey::Any);
                            self.array_literal_elems.push(elem, true);
                        }
                        ArrayExpressionElement::Elision(_) => {
                            saw_elision = true;
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                let vn = self.eval_expr(e, env, this_node, fn_ret);
                                self.prop_writes.push_index(vn, alloc, i);
                                self.array_literal_elems.push(vn, false);
                            }
                        }
                    }
                }
                self.array_literal_elems.finish(alloc, start, saw_elision);
                alloc
            }
            Expression::StaticMemberExpression(m) => {
                if matches!(unwrap_expr(&m.object), Expression::ImportMeta(_))
                    && m.property.name.as_str() == "url"
                {
                    let alloc = self.new_alloc_node();
                    if let Some(mod_info) = self.modules.get(self.current_module_idx) {
                        self.const_paths
                            .insert(alloc, Some(ConstPathKind::File(mod_info.path.clone())));
                    }
                    return alloc;
                }
                let obj = self.eval_expr(&m.object, env, this_node, fn_ret);
                let prop = m.property.name.as_str();
                if prop == "href" {
                    if let Some(cp) = self.const_paths.get(obj).flatten().cloned() {
                        let res = self.new_alloc_node();
                        self.const_paths.insert(res, Some(cp));
                        return res;
                    }
                }
                let res = self.next_node();
                self.add_named_read(obj, res, prop);
                res
            }
            Expression::ComputedMemberExpression(m) => {
                let obj = self.eval_expr(&m.object, env, this_node, fn_ret);
                self.eval_effects(&m.expression, env, this_node, fn_ret, true);
                let res = self.next_node();
                if let Some(s) = static_prop_key_of_expr(&m.expression)
                    .or_else(|| self.eval_const_string(&m.expression, env))
                {
                    self.add_named_read(obj, res, &s);
                } else {
                    self.add_prop_read(obj, TaintPropKey::Any, res);
                    self.add_edge(obj, res);
                }
                res
            }
            Expression::PrivateFieldExpression(m) => {
                let obj = self.eval_expr(&m.object, env, this_node, fn_ret);
                let res = self.next_node();
                self.add_prop_read(obj, TaintPropKey::Any, res);
                res
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(call) => self.eval_call(call, env, this_node, fn_ret),
                ChainElement::StaticMemberExpression(m) => {
                    let obj = self.eval_expr(&m.object, env, this_node, fn_ret);
                    let prop = m.property.name.as_str();
                    let res = self.next_node();
                    self.add_named_read(obj, res, prop);
                    res
                }
                ChainElement::ComputedMemberExpression(m) => {
                    let obj = self.eval_expr(&m.object, env, this_node, fn_ret);
                    self.eval_effects(&m.expression, env, this_node, fn_ret, true);
                    let res = self.next_node();
                    if let Some(s) = static_prop_key_of_expr(&m.expression)
                        .or_else(|| self.eval_const_string(&m.expression, env))
                    {
                        self.add_named_read(obj, res, &s);
                    } else {
                        self.add_prop_read(obj, TaintPropKey::Any, res);
                        self.add_edge(obj, res);
                    }
                    res
                }
                ChainElement::PrivateFieldExpression(m) => {
                    let obj = self.eval_expr(&m.object, env, this_node, fn_ret);
                    let res = self.next_node();
                    self.add_prop_read(obj, TaintPropKey::Any, res);
                    res
                }
                ChainElement::TSNonNullExpression(t) => {
                    self.eval_expr(&t.expression, env, this_node, fn_ret)
                }
            },
            Expression::CallExpression(call) => self.eval_call(call, env, this_node, fn_ret),
            Expression::NewExpression(n) => {
                let callee = self.eval_expr(&n.callee, env, this_node, fn_ret);
                let res = self.next_node();
                if self.is_global_ident(env, &n.callee, "RegExp")
                    || self.is_global_ident(env, &n.callee, "Function")
                {
                    for a in &n.arguments {
                        let (an, _) = self.eval_arg(a, env, this_node, fn_ret);
                        self.add_sink(an);
                    }
                    return res;
                }
                if self.is_global_ident(env, &n.callee, "URL") && n.arguments.len() == 2 {
                    let a0_str = n.arguments[0]
                        .as_expression()
                        .and_then(|e| self.eval_const_string(e, env));
                    let _ = self.eval_arg(&n.arguments[0], env, this_node, fn_ret);
                    let (base_node, base_sp) =
                        self.eval_arg(&n.arguments[1], env, this_node, fn_ret);
                    if !base_sp {
                        if let (Some(rel), Some(Some(base_path))) =
                            (a0_str, self.const_paths.get(base_node))
                        {
                            let base_dir = base_path.base_dir();
                            if let Some((joined, is_dir)) =
                                resolve_relative_url_to_archive_path(&base_dir, &rel)
                            {
                                let url_alloc = self.new_alloc_node();
                                let kind = if is_dir {
                                    ConstPathKind::Dir(joined)
                                } else {
                                    ConstPathKind::File(joined)
                                };
                                self.const_paths.insert(url_alloc, Some(kind));
                                return url_alloc;
                            }
                        }
                    }
                    return self.new_alloc_node();
                }
                if self.is_global_ident(env, &n.callee, "Proxy") {
                    let proxy_alloc = self.eval_proxy_alloc(&n.arguments, env, this_node, fn_ret);
                    self.add_edge(proxy_alloc, res);
                    return res;
                }
                if self.is_global_ident(env, &n.callee, "Array") {
                    let container = self.new_container_alloc(ContainerKind::Array);
                    for (i, a) in n.arguments.iter().enumerate() {
                        let (an, is_sp) = self.eval_arg(a, env, this_node, fn_ret);
                        let key = if is_sp {
                            TaintPropKey::Any
                        } else {
                            TaintPropKey::Named(i.to_string().into())
                        };
                        self.add_prop_write(an, container, key);
                    }
                    self.add_edge(container, res);
                    return res;
                }
                if self.is_global_ident(env, &n.callee, "Map")
                    || self.is_global_ident(env, &n.callee, "WeakMap")
                {
                    let container = self.new_container_alloc(ContainerKind::Map);
                    self.add_edge(container, res);
                    if let Some(arg0) = n.arguments.first().and_then(|a| a.as_expression()) {
                        if let Expression::ArrayExpression(outer) = unwrap_expr(arg0) {
                            for entry in &outer.elements {
                                if let Some(Expression::ArrayExpression(pair)) =
                                    entry.as_expression().map(unwrap_expr)
                                {
                                    let static_key = pair
                                        .elements
                                        .first()
                                        .and_then(|e| e.as_expression())
                                        .and_then(static_string_of_expr)
                                        .map(|s| TaintPropKey::Named(s.into()))
                                        .unwrap_or(TaintPropKey::Any);
                                    if let Some(k_expr) =
                                        pair.elements.first().and_then(|e| e.as_expression())
                                    {
                                        self.eval_effects(k_expr, env, this_node, fn_ret, true);
                                    }
                                    if let Some(v_expr) =
                                        pair.elements.get(1).and_then(|e| e.as_expression())
                                    {
                                        let vn = self.eval_expr(v_expr, env, this_node, fn_ret);
                                        self.add_prop_write(vn, container, static_key);
                                    }
                                    for extra in pair.elements.iter().skip(2) {
                                        if let Some(e) = extra.as_expression() {
                                            self.eval_effects(e, env, this_node, fn_ret, false);
                                        }
                                    }
                                } else if let Some(e) = entry.as_expression() {
                                    let en = self.eval_expr(e, env, this_node, fn_ret);
                                    let val = self.next_node();
                                    self.add_prop_read(en, TaintPropKey::Named("1".into()), val);
                                    self.add_prop_read(en, TaintPropKey::Any, val);
                                    self.add_prop_write(val, container, TaintPropKey::Any);
                                }
                            }
                        } else {
                            let ev = self.eval_expr(arg0, env, this_node, fn_ret);
                            let pair = self.next_node();
                            self.add_prop_read(ev, TaintPropKey::Any, pair);
                            let val = self.next_node();
                            self.add_prop_read(pair, TaintPropKey::Named("1".into()), val);
                            self.add_prop_read(pair, TaintPropKey::Any, val);
                            self.add_prop_write(val, container, TaintPropKey::Any);
                        }
                    }
                    return res;
                }
                if self.is_global_ident(env, &n.callee, "Set")
                    || self.is_global_ident(env, &n.callee, "WeakSet")
                {
                    let container = self.new_container_alloc(ContainerKind::Set);
                    self.add_edge(container, res);
                    if let Some(arg0) = n.arguments.first().and_then(|a| a.as_expression()) {
                        if let Expression::ArrayExpression(outer) = unwrap_expr(arg0) {
                            for entry in &outer.elements {
                                if let Some(e) = entry.as_expression() {
                                    let kn = self.eval_expr(e, env, this_node, fn_ret);
                                    self.add_sink(kn);
                                    self.add_prop_write(kn, container, TaintPropKey::Any);
                                }
                            }
                        } else {
                            let ev = self.eval_expr(arg0, env, this_node, fn_ret);
                            let elem = self.next_node();
                            self.add_prop_read(ev, TaintPropKey::Any, elem);
                            self.add_edge(ev, elem);
                            self.add_prop_write(elem, container, TaintPropKey::Any);
                        }
                    }
                    return res;
                }
                let mut raw_args = RawArgs::with_capacity(n.arguments.len());
                let mut static_arg_keys = Vec::new();
                for (idx, a) in n.arguments.iter().enumerate() {
                    raw_args.push(self.eval_arg(a, env, this_node, fn_ret));
                    if let Some(value) = a.as_expression().and_then(static_string_of_expr) {
                        if static_arg_keys.is_empty() {
                            static_arg_keys.resize_with(n.arguments.len(), || None);
                        }
                        static_arg_keys[idx] = Some(value.to_owned());
                    }
                }
                self.pending_calls.push(TaintPendingCall {
                    callee,
                    receiver: None,
                    raw_args,
                    static_arg_keys: (!static_arg_keys.is_empty()).then_some(static_arg_keys),
                    result: res,
                    is_new: true,
                    builtin_op_idx: None,
                    optional_synthetic: false,
                });
                res
            }
            Expression::BinaryExpression(b) => {
                if b.operator == BinaryOperator::Addition {
                    let l = self.eval_expr(&b.left, env, this_node, fn_ret);
                    let r = self.eval_expr(&b.right, env, this_node, fn_ret);
                    let res = self.next_node();
                    self.add_edge(l, res);
                    self.add_edge(r, res);
                    return res;
                }
                let comparison = matches!(
                    b.operator,
                    BinaryOperator::Equality
                        | BinaryOperator::Inequality
                        | BinaryOperator::StrictEquality
                        | BinaryOperator::StrictInequality
                        | BinaryOperator::In
                        | BinaryOperator::Instanceof
                        | BinaryOperator::LessThan
                        | BinaryOperator::LessEqualThan
                        | BinaryOperator::GreaterThan
                        | BinaryOperator::GreaterEqualThan
                );
                self.eval_effects(&b.left, env, this_node, fn_ret, comparison);
                self.eval_effects(&b.right, env, this_node, fn_ret, comparison);
                self.next_node()
            }
            Expression::PrivateInExpression(p) => {
                let r = self.eval_expr(&p.right, env, this_node, fn_ret);
                self.add_sink(r);
                self.next_node()
            }
            Expression::UnaryExpression(u) => {
                self.eval_effects(
                    &u.argument,
                    env,
                    this_node,
                    fn_ret,
                    u.operator == UnaryOperator::Typeof,
                );
                self.next_node()
            }
            Expression::ConditionalExpression(c) => {
                self.eval_effects(&c.test, env, this_node, fn_ret, false);
                let a = self.eval_expr(&c.consequent, env, this_node, fn_ret);
                let b = self.eval_expr(&c.alternate, env, this_node, fn_ret);
                let res = self.next_node();
                self.add_edge(a, res);
                self.add_edge(b, res);
                res
            }
            Expression::LogicalExpression(l) => {
                let a = self.eval_expr(&l.left, env, this_node, fn_ret);
                let b = self.eval_expr(&l.right, env, this_node, fn_ret);
                let res = self.next_node();
                if l.operator != LogicalOperator::And {
                    self.add_edge(a, res);
                }
                self.add_edge(b, res);
                res
            }
            Expression::SequenceExpression(s) => {
                let Some((last, prefix)) = s.expressions.split_last() else {
                    return self.next_node();
                };
                for e in prefix {
                    self.eval_effects(e, env, this_node, fn_ret, false);
                }
                self.eval_expr(last, env, this_node, fn_ret)
            }
            Expression::ParenthesizedExpression(p) => {
                self.eval_expr(&p.expression, env, this_node, fn_ret)
            }
            Expression::AssignmentExpression(a) => {
                let rhs = self.eval_expr(&a.right, env, this_node, fn_ret);
                self.write_assignment_target(&a.left, rhs, env, this_node, fn_ret);
                rhs
            }
            Expression::UpdateExpression(u) => {
                if let Some(MemberExpression::ComputedMemberExpression(cm)) =
                    u.argument.as_member_expression()
                {
                    self.eval_effects(&cm.object, env, this_node, fn_ret, false);
                    self.eval_effects(&cm.expression, env, this_node, fn_ret, true);
                }
                self.next_node()
            }
            Expression::AwaitExpression(a) => self.eval_expr(&a.argument, env, this_node, fn_ret),
            Expression::YieldExpression(y) => {
                let v = y
                    .argument
                    .as_ref()
                    .map(|a| self.eval_expr(a, env, this_node, fn_ret))
                    .unwrap_or_else(|| self.next_node());
                if let Some(ret) = fn_ret {
                    self.add_edge(v, ret);
                }
                v
            }
            Expression::ArrowFunctionExpression(arrow) => self.eval_arrow(arrow, env, this_node),
            Expression::FunctionExpression(f) => self.eval_function(f, env, this_node),
            Expression::ClassExpression(c) => self.eval_class(c, env, fn_ret),
            Expression::JSXElement(el) => {
                for attr in &el.opening_element.attributes {
                    match attr {
                        JSXAttributeItem::Attribute(a) => {
                            if let Some(JSXAttributeValue::ExpressionContainer(ec)) = &a.value {
                                if let Some(e) = ec.expression.as_expression() {
                                    self.eval_effects(e, env, this_node, fn_ret, false);
                                }
                            }
                        }
                        JSXAttributeItem::SpreadAttribute(sp) => {
                            self.eval_effects(&sp.argument, env, this_node, fn_ret, false);
                        }
                    }
                }
                for child in &el.children {
                    if let JSXChild::ExpressionContainer(ec) = child {
                        if let Some(e) = ec.expression.as_expression() {
                            self.eval_effects(e, env, this_node, fn_ret, false);
                        }
                    }
                }
                self.next_node()
            }
            Expression::JSXFragment(frag) => {
                for child in &frag.children {
                    if let JSXChild::ExpressionContainer(ec) = child {
                        if let Some(e) = ec.expression.as_expression() {
                            self.eval_effects(e, env, this_node, fn_ret, false);
                        }
                    }
                }
                self.next_node()
            }
            Expression::TSAsExpression(t) => self.eval_expr(&t.expression, env, this_node, fn_ret),
            Expression::TSSatisfiesExpression(t) => {
                self.eval_expr(&t.expression, env, this_node, fn_ret)
            }
            Expression::TSNonNullExpression(t) => {
                self.eval_expr(&t.expression, env, this_node, fn_ret)
            }
            Expression::TSTypeAssertion(t) => self.eval_expr(&t.expression, env, this_node, fn_ret),
            Expression::TSInstantiationExpression(t) => {
                self.eval_expr(&t.expression, env, this_node, fn_ret)
            }
            _ => self.next_node(),
        }
    }

    fn analyze(program: &Program<'_>) -> HashSet<(u32, u32)> {
        let mut this = Self::new();
        let has_use_strict = program
            .directives
            .iter()
            .any(|d| d.directive.as_str() == "use strict");
        let is_esm = has_esm_syntax(program);
        if has_use_strict || is_esm {
            this.strict_depth += 1;
        }
        this.eval_stmts(&program.body, 0, None, None);
        if has_use_strict || is_esm {
            this.strict_depth -= 1;
        }
        this.solve().modules[0].iter().copied().collect()
    }

    fn collect_module_graph(
        &mut self,
        idx: usize,
        module: &ArchiveJsModule,
        allocator: &Allocator,
    ) {
        if self.modules[idx].parse_failed || module.source.is_empty() {
            return;
        }
        let program = parse_js_for_path(allocator, &module.relative_path, &module.source);
        self.collect_program(idx, program.as_ref());
    }

    fn collect_program(&mut self, idx: usize, program: Option<&Program<'_>>) {
        let Some(program) = program else {
            self.modules[idx].parse_failed = true;
            return;
        };
        self.compact_saturated_reads();
        self.select_module(idx);
        let mod_env = self.modules[idx].env;
        let is_esm = self.modules[idx].is_esm;
        let has_use_strict = program
            .directives
            .iter()
            .any(|d| d.directive.as_str() == "use strict");
        if is_esm || has_use_strict {
            self.strict_depth += 1;
        }
        let module_envs = self.envs.len();
        self.eval_stmts(&program.body, mod_env, None, None);
        if is_esm || has_use_strict {
            self.strict_depth -= 1;
        }
        self.envs.truncate(module_envs);
        self.envs[mod_env].vars = ScopeBindings::default();
    }

    fn analyze_modules_with_limits(
        modules: &mut std::borrow::Cow<'_, [ArchiveJsModule]>,
        scans: &[ModuleScan],
        package_jsons: BTreeMap<String, OrderedJson>,
        limits: &ArchiveAnalysisLimits,
    ) -> ProtectedSpans {
        let mut this = Self::new();
        this.span_nodes
            .resize_with(modules.len(), LiteralSpans::default);
        this.resolver.package_jsons = package_jsons;
        this.omitted_readonly_pkgs = limits.omitted_readonly_pkgs.clone();
        this.omitted_readonly_paths = limits.omitted_readonly_paths.clone();
        for (p, specs) in &limits.bounded_omitted_imports {
            this.bounded_omitted_imports
                .insert(normalize_archive_rel_path(p), specs.clone());
        }
        for p in &limits.omitted_package_jsons {
            this.resolver
                .add_omitted_package_json(p, "omitted_package_json");
        }
        for p in &limits.omitted_readonly_paths {
            this.resolver.add_omitted_path(p, "omitted_readonly_path");
        }
        for pkg in &limits.omitted_readonly_pkgs {
            this.resolver
                .add_omitted_package(pkg, "omitted_readonly_pkg");
        }
        this.has_unloaded_nm_for_dynamic = limits.has_unloaded_nm_for_dynamic;
        if this.has_unloaded_nm_for_dynamic {
            this.omitted_nm_reachable = true;
            this.omitted_nm_unbounded = true;
        }
        let require_cache_alloc = this.new_alloc_node();
        this.require_cache_alloc = Some(require_cache_alloc);
        for (idx, module) in modules.iter().enumerate() {
            this.select_module(idx);
            let norm_path = normalize_archive_rel_path(&module.relative_path);
            let lower = norm_path.to_ascii_lowercase();
            // Read-only dependency syntax is only needed on a cache miss.
            let syntax = scans[idx].syntax.unwrap_or_else(|| {
                debug_assert!(module.read_only);
                let allocator = Allocator::default();
                let program = parse_js_for_path(&allocator, &module.relative_path, &module.source);
                ModuleSyntax::from_program(module, program.as_ref())
            });
            let has_esm_syntax = syntax.esm;
            let is_esm = if lower.ends_with(".mjs") {
                true
            } else if lower.ends_with(".cjs") {
                false
            } else {
                has_esm_syntax
                    || package_json_type_is_module(&norm_path, &this.resolver.package_jsons)
            };

            let mod_env = this.new_child_env(0);
            let cjs_module_alloc = this.new_alloc_node();
            let cjs_exports_alloc = this.new_alloc_node();
            this.add_prop_write(
                cjs_exports_alloc,
                cjs_module_alloc,
                TaintPropKey::Named("exports".into()),
            );
            this.add_prop_write(
                cjs_module_alloc,
                require_cache_alloc,
                TaintPropKey::Named(norm_path.as_str().into()),
            );
            let cjs_require_alloc = this.new_alloc_node();
            let cjs_module_require_alloc = this.new_alloc_node();
            let base_dir = norm_path
                .rsplit_once('/')
                .map(|(d, _)| d.to_owned())
                .unwrap_or_default();
            this.require_fn_bases
                .insert(cjs_require_alloc, (idx, base_dir.clone()));
            this.require_fn_bases
                .insert(cjs_module_require_alloc, (idx, base_dir.clone()));
            this.unbound_module_require_allocs
                .insert(cjs_module_require_alloc);
            this.module_obj_bases
                .insert(cjs_module_alloc, (idx, base_dir.clone()));
            this.add_prop_write(
                require_cache_alloc,
                cjs_require_alloc,
                TaintPropKey::Named("cache".into()),
            );
            this.add_prop_write(
                require_cache_alloc,
                cjs_module_require_alloc,
                TaintPropKey::Named("cache".into()),
            );
            this.add_prop_write(
                cjs_module_require_alloc,
                cjs_module_alloc,
                TaintPropKey::Named("require".into()),
            );
            if !is_esm {
                // Use separate variable nodes for `module`, `exports`, `require`, `__filename`,
                // `__dirname`, and Node's CommonJS wrapper `arguments` (`[exports, require, module,
                // __filename, __dirname]`) so rebinding does not mutate `cjs_require_alloc`.
                let mod_var = this.next_node();
                this.add_edge(cjs_module_alloc, mod_var);
                this.envs[mod_env].vars.insert("module", mod_var);
                let exp_var = this.next_node();
                this.add_edge(cjs_exports_alloc, exp_var);
                this.envs[mod_env].vars.insert("exports", exp_var);
                let req_var = this.next_node();
                this.add_edge(cjs_require_alloc, req_var);
                this.envs[mod_env].vars.insert("require", req_var);
                let filename_alloc = this.new_alloc_node();
                this.const_paths
                    .insert(filename_alloc, Some(ConstPathKind::File(norm_path.clone())));
                let filename_var = this.next_node();
                this.add_edge(filename_alloc, filename_var);
                this.const_paths
                    .insert(filename_var, Some(ConstPathKind::File(norm_path.clone())));
                this.envs[mod_env].vars.insert("__filename", filename_var);
                let dirname_alloc = this.new_alloc_node();
                this.const_paths
                    .insert(dirname_alloc, Some(ConstPathKind::Dir(base_dir.clone())));
                let dirname_var = this.next_node();
                this.add_edge(dirname_alloc, dirname_var);
                this.const_paths
                    .insert(dirname_var, Some(ConstPathKind::Dir(base_dir)));
                this.envs[mod_env].vars.insert("__dirname", dirname_var);
                let cjs_args_alloc = this.new_alloc_node();
                this.add_prop_write(
                    cjs_exports_alloc,
                    cjs_args_alloc,
                    TaintPropKey::Named("0".into()),
                );
                this.add_prop_write(
                    cjs_require_alloc,
                    cjs_args_alloc,
                    TaintPropKey::Named("1".into()),
                );
                this.add_prop_write(
                    cjs_module_alloc,
                    cjs_args_alloc,
                    TaintPropKey::Named("2".into()),
                );
                this.add_prop_write(
                    filename_alloc,
                    cjs_args_alloc,
                    TaintPropKey::Named("3".into()),
                );
                this.add_prop_write(
                    dirname_alloc,
                    cjs_args_alloc,
                    TaintPropKey::Named("4".into()),
                );
                this.envs[mod_env].vars.insert("arguments", cjs_args_alloc);
            }
            let cjs_exports_node = this.next_node();
            this.add_prop_read(
                cjs_module_alloc,
                TaintPropKey::Named("exports".into()),
                cjs_exports_node,
            );
            let cjs_cache_slot = this.next_node();
            this.add_prop_read(
                require_cache_alloc,
                TaintPropKey::Named(norm_path.as_str().into()),
                cjs_cache_slot,
            );
            this.add_prop_read(
                cjs_cache_slot,
                TaintPropKey::Named("exports".into()),
                cjs_exports_node,
            );
            let cjs_esm_ns_alloc = this.new_alloc_node();
            this.add_prop_write(
                cjs_exports_node,
                cjs_esm_ns_alloc,
                TaintPropKey::Named("default".into()),
            );
            if !is_esm {
                this.cjs_ns_bridges
                    .push((cjs_exports_node, cjs_esm_ns_alloc));
            }
            let esm_ns_alloc = this.new_alloc_node();
            this.resolver.add_file(&norm_path);
            this.module_path_index.insert(norm_path.clone(), idx);
            this.module_path_index.entry(lower).or_insert(idx);
            this.modules.push(ModuleTaintInfo {
                path: norm_path,
                env: mod_env,
                cjs_exports_node,
                cjs_esm_ns_alloc,
                esm_ns_alloc,
                esm_module_exports_override: None,
                is_esm,
                read_only: module.read_only,
                parse_failed: syntax.parse_failed,
            });
        }
        // Each file needs all import targets registered, but nothing in the
        // resulting graph borrows an AST. Discard local scopes after each file.
        let pipelined = match modules {
            std::borrow::Cow::Owned(owned)
                if owned.len() >= 64
                    && std::thread::available_parallelism().is_ok_and(|n| n.get() > 1)
                    && owned.iter().map(|m| m.source.len()).sum::<usize>()
                        >= cache::MIN_ARCHIVE =>
            {
                this.pipeline(owned, scans)
            }
            _ => false,
        };
        if !pipelined {
            let mut allocator = Allocator::default();
            for idx in 0..modules.len() {
                this.collect_module_graph(idx, &modules[idx], &allocator);
                recycle_arena(&mut allocator);
                if scans[idx].discard_source {
                    if let std::borrow::Cow::Owned(owned) = modules {
                        owned[idx].source = String::new();
                    }
                }
            }
            drop(allocator);
        }
        // Propagate `export { x as 'module.exports' }` transitively through `export * from '...'`
        // (Node.js forwards `'module.exports'` across wildcard re-exports; only `'default'` is excluded).
        let explicit_overrides: HashSet<usize> = this
            .modules
            .iter()
            .enumerate()
            .filter_map(|(i, m)| m.esm_module_exports_override.map(|_| i))
            .collect();
        let star_edges = this.export_star_module_edges.clone();
        let mut star_override_sources: Vec<Vec<usize>> = vec![Vec::new(); this.modules.len()];
        for _ in 0..=this.modules.len().min(64) {
            let mut changed = false;
            for &(src_idx, dst_idx) in &star_edges {
                if explicit_overrides.contains(&dst_idx) {
                    continue;
                }
                if let Some(src_ov) = this.modules[src_idx].esm_module_exports_override {
                    if !star_override_sources[dst_idx].contains(&src_ov) {
                        star_override_sources[dst_idx].push(src_ov);
                        let merged =
                            if let Some(prev) = this.modules[dst_idx].esm_module_exports_override {
                                let m_node = this.next_node();
                                this.add_edge(prev, m_node);
                                this.add_edge(src_ov, m_node);
                                m_node
                            } else {
                                src_ov
                            };
                        this.modules[dst_idx].esm_module_exports_override = Some(merged);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        this.solve()
    }

    // With no capacity for new value edges, only writes copied into other
    // containers or arguments can still affect the result. Include aliases and
    // the inner arrays of flat(). Calls may have just materialized new ops.
    fn builtin_write_sources(&self, ops: &BuiltinOps) -> NodeSet {
        let mut needed = NodeSet::new(self.pts.len());
        let mut mark = |node: usize| {
            for &alloc in &self.pts.values(node) {
                needed.insert(alloc);
            }
        };
        let mut flatten = false;
        for op in ops.iter() {
            match &op {
                PendingBuiltinOp::ArraySplice { recv, .. }
                | PendingBuiltinOp::ContainerValues { recv, .. }
                | PendingBuiltinOp::ContainerEntries { recv, .. } => mark(*recv),
                PendingBuiltinOp::ArrayTransform {
                    recv,
                    concat_args,
                    flatten_once,
                    ..
                } => {
                    mark(*recv);
                    flatten |= *flatten_once;
                    for &(arg, spread) in concat_args.iter() {
                        if !spread {
                            mark(arg);
                        }
                    }
                }
                PendingBuiltinOp::FnApply {
                    args_arr: Some(arr),
                    ..
                } => mark(*arr),
                _ => {}
            }
        }
        if flatten {
            for alloc in self.container_kinds.arrays() {
                needed.insert(alloc);
            }
        }
        needed
    }

    fn solve(mut self) -> ProtectedSpans {
        self.node_modules
            .finish(self.pts.len(), self.current_module_idx);
        let edge_limit = self.edge_limit;
        // Lexical lookup is complete. The solver only uses the graph's node IDs.
        self.envs = Vec::new();
        self.const_strings = NodeConstants::default();
        let mut builtin_ops = std::mem::take(&mut self.pending_builtin_ops);
        let mut builtin_matched = vec![false; builtin_ops.len()];
        let mut truncated = NodeSet::new(self.pts.len());
        let mut extra_sinks: Vec<usize> = Vec::new();
        // Initial edges are never removed. A full graph still needs its entire first
        // round (including call resolution and dynamic writes), but no delta cursors.
        let single_pass = self.value_edges.len() >= edge_limit;
        self.compact_saturated_reads();
        let mut all_writes_proven = self.saturated_reads.is_some();
        let mut read_edges = self.saturated_reads.take().unwrap_or_default();
        let mut added_edges: HashSet<(usize, usize)> = if single_pass {
            HashSet::new()
        } else {
            self.value_edges.iter().collect()
        };
        let mut budget_exceeded = false;
        let mut push_edge = |edges: &mut ValueEdges, src: usize, dst: usize| -> bool {
            if edges.len() >= edge_limit {
                return false;
            }
            if src != dst && added_edges.insert((src, dst)) {
                edges.push((src, dst));
                true
            } else {
                false
            }
        };
        // Dynamic argument writes repeatedly use the same small indices.
        // Reuse those keys without formatting a number for every edge.
        let positions: [_; 32] = std::array::from_fn(|i| TaintPropKey::Named(i.to_string().into()));
        let position_key = |i: usize| {
            positions
                .get(i)
                .cloned()
                .unwrap_or_else(|| TaintPropKey::Named(i.to_string().into()))
        };
        let mut added_writes = WriteIndex::default();
        let mut dynamic_writes = PropertyEdges::default();
        let mut copied_values_by_target = HashSet::new();
        let mut push_write = |writes: &mut PropertyEdges,
                              val_src: usize,
                              target_alloc: usize,
                              key: TaintPropKey|
         -> bool {
            if writes.len() >= Self::MAX_SOLVE_DYNAMIC_WRITES {
                return false;
            }
            if added_writes.insert(val_src, target_alloc, &key) {
                writes.push((val_src, target_alloc, key));
                true
            } else {
                false
            }
        };

        // Most allocations have very few writes. Keep their values once, in
        // insertion order. Build a secondary index only for large objects.
        #[derive(Default)]
        struct AllocWrites {
            all: Vec<(TaintPropKey, usize)>,
            // The outer table contains an entry for *every* allocation. A nullable
            // pointer saves the inline map header for millions of small objects.
            #[expect(clippy::box_collection, reason = "keep small allocations compact")]
            index: Option<Box<HashMap<TaintPropKey, Vec<usize>>>>,
        }
        impl AllocWrites {
            fn values<'a>(&'a self, key: &'a TaintPropKey) -> impl Iterator<Item = usize> + 'a {
                let indexed = self.index.as_ref().and_then(|index| index.get(key));
                let small = if self.index.is_none() {
                    &self.all[..]
                } else {
                    &[]
                };
                indexed.into_iter().flatten().copied().chain(
                    small
                        .iter()
                        .filter_map(move |(k, v)| (k == key).then_some(*v)),
                )
            }

            fn insert(&mut self, key: &TaintPropKey, value: usize) {
                if self.all.len() == 8 {
                    let mut index = HashMap::<TaintPropKey, Vec<usize>>::new();
                    for (k, v) in &self.all {
                        index.entry(k.clone()).or_default().push(*v);
                    }
                    self.index = Some(Box::new(index));
                }
                if let Some(index) = self.index.as_mut() {
                    index.entry(key.clone()).or_default().push(value);
                }
                if self.all.is_empty() {
                    self.all.reserve_exact(1);
                }
                self.all.push((key.clone(), value));
            }
        }
        let mut writes_by_alloc: HashMap<usize, AllocWrites> = HashMap::new();
        let index_alloc_write = |map: &mut HashMap<usize, AllocWrites>,
                                 truncated: &mut NodeSet,
                                 alloc: usize,
                                 key: &TaintPropKey,
                                 val_src: usize|
         -> bool {
            if truncated.contains(alloc) {
                return false;
            }
            let entry = map.entry(alloc).or_default();
            let mut count = 0;
            for existing in entry.values(key) {
                if existing == val_src {
                    return false;
                }
                count += 1;
            }
            if count >= Self::MAX_WRITES_PER_KEY
                || entry.all.len() >= Self::MAX_TOTAL_WRITES_PER_ALLOC
            {
                truncated.insert(alloc);
                return true;
            }
            entry.insert(key, val_src);
            false
        };
        let mut edge_pts_cursor: Vec<u8> = Vec::new();
        let mut edge_trunc_propagated: Vec<bool> = Vec::new();
        let mut prop_write_pts_cursor: Vec<u8> = Vec::new();
        let mut dyn_write_indexed_cursor: usize = 0;
        let mut prop_read_any_cursor: HashMap<(usize, usize), usize> = HashMap::new();
        let mut call_callee_cursor: Vec<u8> = Vec::new();
        let mut materialized_static_calls: HashSet<(u8, usize, usize)> = HashSet::new();
        let mut materialized_apply_calls: HashSet<(usize, usize, Option<usize>)> = HashSet::new();
        let mut bound_allocs: HashMap<(usize, usize), usize> = HashMap::new();
        let mut bound_user_allocs: HashMap<(usize, usize), usize> = HashMap::new();
        let mut delegated_call_ops: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut delegated_builtin_ops: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut resolved_require_calls: HashSet<usize> = HashSet::new();
        let mut created_require_allocs: HashMap<(usize, String), usize> = HashMap::new();

        fn combine_bound_user_args(
            bound: &BoundUserFn,
            call_args: &[usize],
            call_spreads: &[usize],
        ) -> (Vec<usize>, Vec<usize>) {
            let mut combined_args = bound.bound_args.clone();
            let mut combined_spreads = bound.bound_spread_args.clone();
            if combined_spreads.is_empty() {
                combined_args.extend(call_args.iter().copied());
                combined_spreads.extend(call_spreads.iter().copied());
            } else {
                combined_spreads.extend(call_args.iter().copied());
                combined_spreads.extend(call_spreads.iter().copied());
            }
            (combined_args, combined_spreads)
        }

        // Bounded forward points-to + indirect call + property read/write + type-verified built-in
        // container resolution. Any node hitting `MAX_PTS_PER_NODE` sets `truncated[dst] = true`
        // (seeding `opaque`) and non-convergence fails closed so lookups NEVER break at any scale.
        let mut converged = false;
        let mut src_buf = [0usize; Self::MAX_PTS_PER_NODE];
        for _round in 0..Self::MAX_SOLVE_ROUNDS {
            let mut changed = false;

            // 1. Incrementally propagate points-to allocations & truncation markers along value edges
            //    with zero heap allocations and O(delta) work per edge.
            if !single_pass && edge_pts_cursor.len() < self.value_edges.len() {
                edge_pts_cursor.resize(self.value_edges.len(), 0);
                edge_trunc_propagated.resize(self.value_edges.len(), false);
            }
            for (idx, (src, dst)) in self.value_edges.iter().enumerate() {
                if truncated.contains(src) && (single_pass || !edge_trunc_propagated[idx]) {
                    if !single_pass {
                        edge_trunc_propagated[idx] = true;
                    }
                    changed |= truncated.insert(dst);
                }
                let seen = edge_pts_cursor.get(idx).copied().unwrap_or(0) as usize;
                let values = &self.pts.values(src);
                if seen >= values.len() {
                    continue;
                }
                if !single_pass {
                    edge_pts_cursor[idx] = values.len() as u8;
                }
                let delta = &values[seen..];
                let mut overflow = truncated.contains(dst);
                if let &[alloc] = delta {
                    changed |= self.pts.propagate_one(dst, alloc, &mut overflow);
                } else {
                    let count = delta.len();
                    src_buf[..count].copy_from_slice(delta);
                    changed |= self.pts.propagate(dst, &src_buf[..count], &mut overflow);
                }
                if overflow {
                    truncated.insert(dst);
                }
            }

            // 2. Incrementally index property writes (direct + container dynamic writes) by target
            //    allocation with O(1) key lookup for `TaintPropKey::Named`.
            // With no second round, index just the sources consumed by the
            // copies and module bridges below. Per-allocation caps are independent.
            let initial_writes = self.prop_writes.len();
            let bridge_inputs = single_pass.then(|| {
                let mut needed = NodeSet::new(self.pts.len());
                for &(source, _) in self.property_copies.iter().chain(&self.cjs_ns_bridges) {
                    for &alloc in &self.pts.values(source) {
                        needed.insert(alloc);
                    }
                }
                for &(source, _) in &self.export_star_bridges {
                    needed.insert(source);
                }
                needed
            });
            if !single_pass && prop_write_pts_cursor.len() < initial_writes {
                prop_write_pts_cursor.resize(initial_writes, 0);
            }
            for (w_idx, (val_src, obj, key)) in self.prop_writes.iter().enumerate() {
                let seen = prop_write_pts_cursor.get(w_idx).copied().unwrap_or(0) as usize;
                let obj_pts = &self.pts.values(obj);
                if seen < obj_pts.len() {
                    for &alloc in &obj_pts[seen..] {
                        if bridge_inputs
                            .as_ref()
                            .is_some_and(|set| !set.contains(alloc))
                        {
                            continue;
                        }
                        changed |= index_alloc_write(
                            &mut writes_by_alloc,
                            &mut truncated,
                            alloc,
                            key,
                            val_src,
                        );
                    }
                    if !single_pass {
                        prop_write_pts_cursor[w_idx] = obj_pts.len() as u8;
                    }
                }
            }
            if dyn_write_indexed_cursor < dynamic_writes.len() {
                for (val_src, alloc, key) in dynamic_writes.iter_from(dyn_write_indexed_cursor) {
                    changed |= index_alloc_write(
                        &mut writes_by_alloc,
                        &mut truncated,
                        alloc,
                        key,
                        val_src,
                    );
                }
                dyn_write_indexed_cursor = dynamic_writes.len();
            }
            for &(source, target) in &self.property_copies {
                for source_alloc in &self.pts.values(source) {
                    let Some(writes) = writes_by_alloc.get(source_alloc) else {
                        continue;
                    };
                    for (key, value) in &writes.all {
                        // Getter results are recorded under their public key. The synthetic
                        // descriptor slots are metadata and do not survive Object.assign.
                        if matches!(key, TaintPropKey::Named(k) if k.starts_with("\0__getter__:")) {
                            continue;
                        }
                        copied_values_by_target.insert((target, *value));
                        for &target_alloc in &self.pts.values(target) {
                            changed |=
                                push_write(&mut dynamic_writes, *value, target_alloc, key.clone());
                        }
                    }
                }
            }
            // 2a. Node.js CJS-to-ESM namespace interop & `export *` re-export bridges:
            //     forward non-"default" own exports from `module.exports` onto `cjs_esm_ns_alloc`
            //     so `ns.default` ALWAYS stays `module.exports` even when `module.exports` defines
            //     its own `.default` property, while named CJS exports (`ns.cfg`) still propagate!
            for &(cjs_exp_node, cjs_esm_ns) in &self.cjs_ns_bridges {
                for &exp_alloc in &self.pts.values(cjs_exp_node) {
                    if let Some(writes) = writes_by_alloc.get(&exp_alloc) {
                        for (write_key, val_src) in &writes.all {
                            if !matches!(write_key, TaintPropKey::Named(name) if name.as_ref() == "default")
                                && push_write(
                                    &mut dynamic_writes,
                                    *val_src,
                                    cjs_esm_ns,
                                    write_key.clone(),
                                )
                            {
                                changed = true;
                            }
                        }
                    }
                }
            }
            for &(src_ns, dst_ns) in &self.export_star_bridges {
                if let Some(writes) = writes_by_alloc.get(&src_ns) {
                    for (write_key, val_src) in &writes.all {
                        if !matches!(write_key, TaintPropKey::Named(name) if name.as_ref() == "default")
                            && push_write(&mut dynamic_writes, *val_src, dst_ns, write_key.clone())
                        {
                            changed = true;
                        }
                    }
                }
            }
            // Reads, prototype lookups and inheritance only add value edges here.
            // Keep all original reads for reverse provenance and the incomplete-source guard.
            if self.value_edges.len() < edge_limit {
                for (read_idx, (obj, val_dst, read_key)) in self.prop_reads.iter().enumerate() {
                    for &alloc in &self.pts.values(obj) {
                        let mut matched_own = false;
                        if let Some(writes) = writes_by_alloc.get(&alloc) {
                            match read_key {
                                TaintPropKey::Named(_) => {
                                    for val_src in writes
                                        .values(read_key)
                                        .chain(writes.values(&TaintPropKey::Any))
                                    {
                                        matched_own = true;
                                        if push_edge(&mut self.value_edges, val_src, val_dst) {
                                            changed = true;
                                        }
                                    }
                                }
                                TaintPropKey::Any => {
                                    if !writes.all.is_empty() {
                                        matched_own = true;
                                        let entry = prop_read_any_cursor
                                            .entry((read_idx, alloc))
                                            .or_insert(0);
                                        if *entry < writes.all.len() {
                                            for &(_, val_src) in &writes.all[*entry..] {
                                                if push_edge(
                                                    &mut self.value_edges,
                                                    val_src,
                                                    val_dst,
                                                ) {
                                                    changed = true;
                                                }
                                            }
                                            *entry = writes.all.len();
                                        }
                                    }
                                }
                            }
                        }
                        // Function.prototype.{call,apply,bind} inherited on every callable allocation
                        // (`(() => {}).call.bind(describe)`, `describe.call.bind(describe)`, etc.).
                        if !matched_own
                            && (self.fn_sigs.contains_key(&alloc)
                                || self.bound_user_fns.contains_key(&alloc)
                                || self.static_builtin_fns.contains_key(&alloc)
                                || self.bound_builtin_fns.contains_key(&alloc))
                        {
                            if let TaintPropKey::Named(name) = read_key {
                                let proto_fn = match name.as_ref() {
                                    "call" => Some(self.fn_proto_call_alloc),
                                    "apply" => Some(self.fn_proto_apply_alloc),
                                    "bind" => Some(self.fn_proto_bind_alloc),
                                    _ => None,
                                };
                                if let Some(pf) = proto_fn {
                                    if push_edge(&mut self.value_edges, pf, val_dst) {
                                        changed = true;
                                    }
                                }
                            }
                        }
                        // Array.prototype.{slice,concat,flat} inherited on genuine Array allocations
                        // (`[].slice.call(arguments)`, etc.) without hijacking plain user objects.
                        if !matched_own
                            && self.container_kinds.get(&alloc) == Some(&ContainerKind::Array)
                        {
                            if let TaintPropKey::Named(name) = read_key {
                                let proto_fn = match name.as_ref() {
                                    "slice" => Some(self.array_proto_slice_alloc),
                                    "concat" => Some(self.array_proto_concat_alloc),
                                    "flat" => Some(self.array_proto_flat_alloc),
                                    _ => None,
                                };
                                if let Some(pf) = proto_fn {
                                    if push_edge(&mut self.value_edges, pf, val_dst) {
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                }

                // 2b. Propagate class inheritance onto subclass instance allocations.
                for csig in self.class_sigs.values() {
                    let Some(parent_node) = csig.parent_cls else {
                        continue;
                    };
                    let child_inst = csig.instance_node;
                    for &parent_alloc in &self.pts.values(parent_node) {
                        if let Some(parent_csig) = self.class_sigs.get(&parent_alloc) {
                            if push_edge(
                                &mut self.value_edges,
                                parent_csig.instance_node,
                                child_inst,
                            ) {
                                changed = true;
                            }
                        }
                    }
                }
            }

            // 3. Incrementally resolve direct and indirect user calls / `new` / first-class static
            //    built-ins into `this`, param, & return edges (each callee alloc wired once per call).
            let pending_len = self.pending_calls.len();
            if !single_pass && call_callee_cursor.len() < pending_len {
                call_callee_cursor.resize(pending_len, 0);
            }
            for call_idx in 0..pending_len {
                let (callee, receiver, is_new, result) = {
                    let c = self.pending_calls.header(call_idx);
                    (c.callee, c.receiver, c.is_new, c.result)
                };
                let seen = call_callee_cursor.get(call_idx).copied().unwrap_or(0) as usize;
                let callee_len = self.pts.values(callee).len();
                let has_unbound_req = seen != 0
                    && receiver.is_some()
                    && self
                        .pts
                        .values(callee)
                        .iter()
                        .any(|a| self.unbound_module_require_allocs.contains(a));
                let start = if has_unbound_req { 0 } else { seen };
                if start >= callee_len {
                    continue;
                }
                // Snapshot before dispatch, which may append nodes to pts.
                let count = callee_len - start;
                src_buf[..count].copy_from_slice(&self.pts.values(callee)[start..callee_len]);
                if !single_pass && !has_unbound_req {
                    call_callee_cursor[call_idx] = callee_len as u8;
                }
                for &alloc in &src_buf[..count] {
                    if is_new {
                        if let Some(csig) = self.class_sigs.get(&alloc) {
                            if single_pass && csig.ctor_arguments.is_none() {
                                continue;
                            }
                            if push_edge(&mut self.value_edges, csig.instance_node, result) {
                                changed = true;
                            }
                            let raw = self.pending_calls.get_without_keys(call_idx).raw_args;
                            let (args, spread_args) = raw.split();
                            let fixed = args.len();
                            for (i, arg) in args.enumerate() {
                                if let Some(&p) = csig.ctor_params.get(i) {
                                    if push_edge(&mut self.value_edges, arg, p) {
                                        changed = true;
                                    }
                                } else if let Some(rp) = csig.ctor_rest {
                                    if push_edge(&mut self.value_edges, arg, rp) {
                                        changed = true;
                                    }
                                }
                                if let Some(arg_obj) = csig.ctor_arguments {
                                    if push_write(
                                        &mut dynamic_writes,
                                        arg,
                                        arg_obj,
                                        position_key(i),
                                    ) {
                                        changed = true;
                                    }
                                }
                            }
                            for sp in spread_args {
                                for &p in csig.ctor_params.iter().skip(fixed) {
                                    if push_edge(&mut self.value_edges, sp, p) {
                                        changed = true;
                                    }
                                }
                                if let Some(rp) = csig.ctor_rest {
                                    if push_edge(&mut self.value_edges, sp, rp) {
                                        changed = true;
                                    }
                                }
                                if let Some(arg_obj) = csig.ctor_arguments {
                                    if push_write(
                                        &mut dynamic_writes,
                                        sp,
                                        arg_obj,
                                        TaintPropKey::Any,
                                    ) {
                                        changed = true;
                                    }
                                }
                            }
                        }
                    } else if let Some(fsig) = self.fn_sigs.get(&alloc) {
                        if single_pass && fsig.arguments_node.is_none() {
                            continue;
                        }
                        if let (Some(rn), Some(tp)) = (receiver, fsig.this_param) {
                            if push_edge(&mut self.value_edges, rn, tp) {
                                changed = true;
                            }
                        }
                        if push_edge(&mut self.value_edges, fsig.ret, result) {
                            changed = true;
                        }
                        let raw = self.pending_calls.get_without_keys(call_idx).raw_args;
                        let (args, spread_args) = raw.split();
                        let fixed = args.len();
                        for (i, arg) in args.enumerate() {
                            if let Some(&p) = fsig.params.get(i) {
                                if push_edge(&mut self.value_edges, arg, p) {
                                    changed = true;
                                }
                            } else if let Some(rp) = fsig.rest_param {
                                if push_edge(&mut self.value_edges, arg, rp) {
                                    changed = true;
                                }
                            }
                            if let Some(arg_obj) = fsig.arguments_node {
                                if push_write(&mut dynamic_writes, arg, arg_obj, position_key(i)) {
                                    changed = true;
                                }
                            }
                        }
                        for sp in spread_args {
                            for &p in fsig.params.iter().skip(fixed) {
                                if push_edge(&mut self.value_edges, sp, p) {
                                    changed = true;
                                }
                            }
                            if let Some(rp) = fsig.rest_param {
                                if push_edge(&mut self.value_edges, sp, rp) {
                                    changed = true;
                                }
                            }
                            if let Some(arg_obj) = fsig.arguments_node {
                                if push_write(&mut dynamic_writes, sp, arg_obj, TaintPropKey::Any) {
                                    changed = true;
                                }
                            }
                        }
                    } else if let Some(bound) = self.bound_user_fns.get(&alloc).cloned() {
                        if let Some(fsig) = self.fn_sigs.get(&bound.target_fn) {
                            if let (Some(rn), Some(tp)) =
                                (bound.bound_this.or(receiver), fsig.this_param)
                            {
                                if push_edge(&mut self.value_edges, rn, tp) {
                                    changed = true;
                                }
                            }
                            if push_edge(&mut self.value_edges, fsig.ret, result) {
                                changed = true;
                            }
                            let (call_args, call_spreads) = self
                                .pending_calls
                                .get_without_keys(call_idx)
                                .raw_args
                                .split();
                            let (args, spread_args) = combine_bound_user_args(
                                &bound,
                                &call_args.collect::<Vec<_>>(),
                                &call_spreads.collect::<Vec<_>>(),
                            );
                            for (i, &arg) in args.iter().enumerate() {
                                if let Some(&p) = fsig.params.get(i) {
                                    if push_edge(&mut self.value_edges, arg, p) {
                                        changed = true;
                                    }
                                } else if let Some(rp) = fsig.rest_param {
                                    if push_edge(&mut self.value_edges, arg, rp) {
                                        changed = true;
                                    }
                                }
                                if let Some(arg_obj) = fsig.arguments_node {
                                    if push_write(
                                        &mut dynamic_writes,
                                        arg,
                                        arg_obj,
                                        position_key(i),
                                    ) {
                                        changed = true;
                                    }
                                }
                            }
                            for &sp in &spread_args {
                                for &p in fsig.params.iter().skip(args.len()) {
                                    if push_edge(&mut self.value_edges, sp, p) {
                                        changed = true;
                                    }
                                }
                                if let Some(rp) = fsig.rest_param {
                                    if push_edge(&mut self.value_edges, sp, rp) {
                                        changed = true;
                                    }
                                }
                                if let Some(arg_obj) = fsig.arguments_node {
                                    if push_write(
                                        &mut dynamic_writes,
                                        sp,
                                        arg_obj,
                                        TaintPropKey::Any,
                                    ) {
                                        changed = true;
                                    }
                                }
                            }
                        }
                    } else if let Some((default_mod_idx, default_base_dir)) =
                        self.require_fn_bases.get(&alloc).cloned()
                    {
                        // When calling an unbound `module.require` with an explicit receiver
                        // (`other.require('./cfg.cjs')`), resolve relative to `other`'s module dir!
                        let mut effective_bases: Vec<(usize, String)> = Vec::new();
                        if self.unbound_module_require_allocs.contains(&alloc) {
                            if let Some(rn) = receiver {
                                for &r_alloc in &self.pts.values(rn) {
                                    if let Some(mb) = self.module_obj_bases.get(&r_alloc) {
                                        if !effective_bases.contains(mb) {
                                            effective_bases.push(mb.clone());
                                        }
                                    }
                                }
                            }
                        }
                        if effective_bases.is_empty() {
                            effective_bases.push((default_mod_idx, default_base_dir));
                        }
                        for (req_mod_idx, base_dir) in effective_bases {
                            if materialized_static_calls.insert((1, call_idx, req_mod_idx)) {
                                let call = self.pending_calls.get(call_idx);
                                let spec_opt = call.first_static_key().map(str::to_owned);
                                let has_spread = call.raw_args.iter().any(|(_, sp)| sp);
                                extra_sinks.extend(call.raw_args.iter().map(|(node, _)| node));
                                if !has_spread {
                                    if let Some(ref spec) = spec_opt {
                                        if let Some(target_idx) = self
                                            .resolve_module_specifier_from_dir(
                                                &base_dir, spec, false,
                                            )
                                        {
                                            let caller_mod = self
                                                .node_modules
                                                .get(result)
                                                .copied()
                                                .unwrap_or(self.current_module_idx);
                                            self.add_module_edge(req_mod_idx, target_idx);
                                            self.add_module_edge(caller_mod, target_idx);
                                            if self.target_touches_omitted_nm(target_idx) {
                                                self.omitted_nm_reachable = true;
                                                self.omitted_nm_unbounded = true;
                                                self.omitted_nm_nodes.push(result);
                                            }
                                            let target = &self.modules[target_idx];
                                            let target_src = if target.is_esm {
                                                target
                                                    .esm_module_exports_override
                                                    .unwrap_or(target.esm_ns_alloc)
                                            } else {
                                                target.cjs_exports_node
                                            };
                                            if push_edge(&mut self.value_edges, target_src, result)
                                            {
                                                changed = true;
                                            }
                                            resolved_require_calls.insert(call_idx);
                                        } else if is_node_builtin_specifier(spec) {
                                            if matches!(spec.as_str(), "module" | "node:module")
                                                && !self.modules.is_empty()
                                            {
                                                let ns = self.get_or_init_node_module_ns_alloc();
                                                truncated.resize(self.pts.len());
                                                if push_edge(&mut self.value_edges, ns, result) {
                                                    changed = true;
                                                }
                                            } else if matches!(spec.as_str(), "url" | "node:url")
                                                && !self.modules.is_empty()
                                            {
                                                let ns = self.get_or_init_node_url_ns_alloc();
                                                truncated.resize(self.pts.len());
                                                if push_edge(&mut self.value_edges, ns, result) {
                                                    changed = true;
                                                }
                                            }
                                            resolved_require_calls.insert(call_idx);
                                        } else {
                                            self.record_omitted_spec(
                                                &base_dir,
                                                spec,
                                                false,
                                                Some(result),
                                            );
                                            if spec.starts_with('.') || spec.starts_with('#') {
                                                self.module_dynamic_imports.insert(req_mod_idx);
                                            }
                                        }
                                    } else {
                                        self.module_dynamic_imports.insert(req_mod_idx);
                                        self.record_dynamic_omitted(Some(result));
                                    }
                                } else {
                                    self.module_dynamic_imports.insert(req_mod_idx);
                                    self.record_dynamic_omitted(Some(result));
                                }
                            }
                        }
                    } else if let Some(&kind) = self.static_builtin_fns.get(&alloc) {
                        if materialized_static_calls.insert((0, call_idx, alloc)) {
                            let (mut raw_args, mut static_keys) = (Vec::new(), Vec::new());
                            self.pending_calls
                                .get(call_idx)
                                .append_arguments(&mut raw_args, &mut static_keys);
                            let prev_edges = self.value_edges.len();
                            if let Some(del_op) = self.materialize_static_builtin(
                                kind,
                                receiver,
                                &raw_args,
                                &static_keys,
                                result,
                                &mut extra_sinks,
                                &mut builtin_ops,
                                &mut builtin_matched,
                            ) {
                                delegated_call_ops.entry(call_idx).or_default().push(del_op);
                            }
                            let new_edges: Vec<_> = self.value_edges.take_tail(prev_edges);
                            for (s, d) in new_edges {
                                push_edge(&mut self.value_edges, s, d);
                            }
                            truncated.resize(self.pts.len());
                            changed = true;
                        }
                    } else if let Some((kind, bound_this, bound_raw, bound_keys)) =
                        self.bound_builtin_fns.get(&alloc).cloned()
                    {
                        if materialized_static_calls.insert((0, call_idx, alloc)) {
                            let (mut raw_args, mut static_keys) = (bound_raw, bound_keys);
                            self.pending_calls
                                .get(call_idx)
                                .append_arguments(&mut raw_args, &mut static_keys);
                            let prev_edges = self.value_edges.len();
                            if let Some(del_op) = self.materialize_static_builtin(
                                kind,
                                bound_this.or(receiver),
                                &raw_args,
                                &static_keys,
                                result,
                                &mut extra_sinks,
                                &mut builtin_ops,
                                &mut builtin_matched,
                            ) {
                                delegated_call_ops.entry(call_idx).or_default().push(del_op);
                            }
                            let new_edges: Vec<_> = self.value_edges.take_tail(prev_edges);
                            for (s, d) in new_edges {
                                push_edge(&mut self.value_edges, s, d);
                            }
                            truncated.resize(self.pts.len());
                            changed = true;
                        }
                    }
                }
            }

            if single_pass {
                // Only step 3 reads a call's static keys. No second round can run.
                self.pending_calls.release_keys();
            }
            // 4. Resolve type-verified built-in container / string / function method semantics.
            if let Some(indexed) = bridge_inputs {
                if dynamic_writes.len() >= Self::MAX_SOLVE_DYNAMIC_WRITES {
                    // Both budgets are exhausted. Still resolve calls, sinks and imports.
                    writes_by_alloc = HashMap::new();
                } else {
                    // Only writes present at the start of step 2 are visible this round.
                    // Each original write already gave its object a self allocation,
                    // so materializing calls cannot extend that object's points-to set.
                    let needed = self.builtin_write_sources(&builtin_ops);
                    for (val_src, obj, key) in self.prop_writes.iter().take(initial_writes) {
                        for &alloc in &self.pts.values(obj) {
                            if needed.contains(alloc) && !indexed.contains(alloc) {
                                index_alloc_write(
                                    &mut writes_by_alloc,
                                    &mut truncated,
                                    alloc,
                                    key,
                                    val_src,
                                );
                            }
                        }
                    }
                }
            }
            // Only the operations at round entry are executable. Keep their
            // argument buffers borrowed and append newly delegated operations
            // afterwards. builtin_matched assigns indices across both lists.
            let mut staged_ops = BuiltinOps::default();
            for (op_idx, op) in builtin_ops.iter().enumerate() {
                match &op {
                    PendingBuiltinOp::MapSet {
                        recv,
                        key_arg,
                        key,
                        val_arg,
                        result,
                    } => {
                        for &alloc in &self.pts.values(*recv) {
                            if self.container_kinds.get(&alloc) == Some(&ContainerKind::Map) {
                                builtin_matched[op_idx] = true;
                                if let Some(ka) = *key_arg {
                                    extra_sinks.push(ka);
                                }
                                if let Some(va) = *val_arg {
                                    if push_write(&mut dynamic_writes, va, alloc, (*key).clone()) {
                                        changed = true;
                                    }
                                }
                                if push_edge(&mut self.value_edges, *recv, *result) {
                                    changed = true;
                                }
                            }
                        }
                    }
                    PendingBuiltinOp::MapGet {
                        recv,
                        key_arg,
                        key,
                        result,
                    } => {
                        for &alloc in &self.pts.values(*recv) {
                            if self.container_kinds.get(&alloc) == Some(&ContainerKind::Map) {
                                builtin_matched[op_idx] = true;
                                if let Some(ka) = *key_arg {
                                    extra_sinks.push(ka);
                                }
                                if let Some(writes) = writes_by_alloc.get(&alloc) {
                                    match *key {
                                        TaintPropKey::Named(_) => {
                                            for val_src in writes
                                                .values(key)
                                                .chain(writes.values(&TaintPropKey::Any))
                                            {
                                                if push_edge(
                                                    &mut self.value_edges,
                                                    val_src,
                                                    *result,
                                                ) {
                                                    changed = true;
                                                }
                                            }
                                        }
                                        TaintPropKey::Any => {
                                            for &(_, val_src) in &writes.all {
                                                if push_edge(
                                                    &mut self.value_edges,
                                                    val_src,
                                                    *result,
                                                ) {
                                                    changed = true;
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    PendingBuiltinOp::SetAdd {
                        recv,
                        elem_arg,
                        result,
                    } => {
                        for &alloc in &self.pts.values(*recv) {
                            if self.container_kinds.get(&alloc) == Some(&ContainerKind::Set) {
                                builtin_matched[op_idx] = true;
                                if let Some(ea) = *elem_arg {
                                    extra_sinks.push(ea);
                                    if push_write(&mut dynamic_writes, ea, alloc, TaintPropKey::Any)
                                    {
                                        changed = true;
                                    }
                                }
                                if push_edge(&mut self.value_edges, *recv, *result) {
                                    changed = true;
                                }
                            }
                        }
                    }
                    PendingBuiltinOp::LookupPredicate {
                        recv,
                        key_arg,
                        allow_map,
                        allow_set,
                        allow_array,
                        allow_string,
                    } => {
                        let recv_pts = &self.pts.values(*recv);
                        let matches_container =
                            recv_pts
                                .iter()
                                .any(|alloc| match self.container_kinds.get(alloc) {
                                    Some(ContainerKind::Map) => *allow_map,
                                    Some(ContainerKind::Set) => *allow_set,
                                    Some(ContainerKind::Array) => *allow_array,
                                    None => false,
                                });
                        let matches_string = *allow_string && recv_pts.is_empty();
                        if matches_container || matches_string {
                            builtin_matched[op_idx] = true;
                            if let Some(ka) = *key_arg {
                                extra_sinks.push(ka);
                            }
                        }
                    }
                    PendingBuiltinOp::ArrayPush { recv, args } => {
                        for &alloc in &self.pts.values(*recv) {
                            if self.container_kinds.get(&alloc) == Some(&ContainerKind::Array) {
                                builtin_matched[op_idx] = true;
                                for &(a, _) in args.iter() {
                                    if push_write(&mut dynamic_writes, a, alloc, TaintPropKey::Any)
                                    {
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                    PendingBuiltinOp::ArraySplice {
                        recv,
                        inserted,
                        removed_arr,
                        result,
                    } => {
                        for &alloc in &self.pts.values(*recv) {
                            if self.container_kinds.get(&alloc) == Some(&ContainerKind::Array) {
                                builtin_matched[op_idx] = true;
                                for &(a, _) in inserted.iter() {
                                    if push_write(&mut dynamic_writes, a, alloc, TaintPropKey::Any)
                                    {
                                        changed = true;
                                    }
                                }
                                if let Some(writes) = writes_by_alloc.get(&alloc) {
                                    for (_, val_src) in &writes.all {
                                        if push_write(
                                            &mut dynamic_writes,
                                            *val_src,
                                            *removed_arr,
                                            TaintPropKey::Any,
                                        ) {
                                            changed = true;
                                        }
                                    }
                                }
                                if push_edge(&mut self.value_edges, *removed_arr, *result) {
                                    changed = true;
                                }
                            }
                        }
                    }
                    PendingBuiltinOp::ArrayElemRead {
                        recv,
                        allow_string,
                        result,
                    } => {
                        let recv_pts = &self.pts.values(*recv);
                        for &alloc in recv_pts {
                            if self.container_kinds.get(&alloc) == Some(&ContainerKind::Array) {
                                builtin_matched[op_idx] = true;
                                if let Some(writes) = writes_by_alloc.get(&alloc) {
                                    for (_, val_src) in &writes.all {
                                        if push_edge(&mut self.value_edges, *val_src, *result) {
                                            changed = true;
                                        }
                                    }
                                }
                            }
                        }
                        if *allow_string && recv_pts.is_empty() {
                            builtin_matched[op_idx] = true;
                            if push_edge(&mut self.value_edges, *recv, *result) {
                                changed = true;
                            }
                        }
                    }
                    PendingBuiltinOp::ContainerValues {
                        recv,
                        iter_arr,
                        result,
                    } => {
                        for &alloc in &self.pts.values(*recv) {
                            if self.container_kinds.contains_key(&alloc) {
                                builtin_matched[op_idx] = true;
                                if let Some(writes) = writes_by_alloc.get(&alloc) {
                                    for (_, val_src) in &writes.all {
                                        if push_write(
                                            &mut dynamic_writes,
                                            *val_src,
                                            *iter_arr,
                                            TaintPropKey::Any,
                                        ) {
                                            changed = true;
                                        }
                                    }
                                }
                                if push_edge(&mut self.value_edges, *iter_arr, *result) {
                                    changed = true;
                                }
                            }
                        }
                    }
                    PendingBuiltinOp::ContainerEntries {
                        recv,
                        iter_arr,
                        pair,
                        result,
                    } => {
                        for &alloc in &self.pts.values(*recv) {
                            if self.container_kinds.contains_key(&alloc) {
                                builtin_matched[op_idx] = true;
                                if let Some(writes) = writes_by_alloc.get(&alloc) {
                                    for (_, val_src) in &writes.all {
                                        if push_write(
                                            &mut dynamic_writes,
                                            *val_src,
                                            *pair,
                                            position_key(1),
                                        ) {
                                            changed = true;
                                        }
                                        if push_write(
                                            &mut dynamic_writes,
                                            *val_src,
                                            *pair,
                                            TaintPropKey::Any,
                                        ) {
                                            changed = true;
                                        }
                                    }
                                }
                                if push_write(
                                    &mut dynamic_writes,
                                    *pair,
                                    *iter_arr,
                                    TaintPropKey::Any,
                                ) {
                                    changed = true;
                                }
                                if push_edge(&mut self.value_edges, *iter_arr, *result) {
                                    changed = true;
                                }
                            }
                        }
                    }
                    PendingBuiltinOp::StringTransform { recv, result } => {
                        if self.pts.is_empty_at(*recv) {
                            builtin_matched[op_idx] = true;
                            if push_edge(&mut self.value_edges, *recv, *result) {
                                changed = true;
                            }
                        }
                    }
                    PendingBuiltinOp::ArrayTransform {
                        recv,
                        concat_args,
                        allow_string,
                        allow_array_like,
                        flatten_once,
                        out_arr,
                        result,
                    } => {
                        let recv_pts = &self.pts.values(*recv);
                        let mut matched_arr = false;
                        for &alloc in recv_pts {
                            let ok = self.container_kinds.get(&alloc)
                                == Some(&ContainerKind::Array)
                                || (*allow_array_like
                                    && !self.unresolved_global_allocs.contains(&alloc));
                            if ok {
                                matched_arr = true;
                                builtin_matched[op_idx] = true;
                                if let Some(writes) = writes_by_alloc.get(&alloc) {
                                    for (_, val_src) in &writes.all {
                                        if push_write(
                                            &mut dynamic_writes,
                                            *val_src,
                                            *out_arr,
                                            TaintPropKey::Any,
                                        ) {
                                            changed = true;
                                        }
                                        if *flatten_once {
                                            for &inner_alloc in &self.pts.values(*val_src) {
                                                if self.container_kinds.get(&inner_alloc)
                                                    == Some(&ContainerKind::Array)
                                                {
                                                    if let Some(inner_writes) =
                                                        writes_by_alloc.get(&inner_alloc)
                                                    {
                                                        for (_, iv) in &inner_writes.all {
                                                            if push_write(
                                                                &mut dynamic_writes,
                                                                *iv,
                                                                *out_arr,
                                                                TaintPropKey::Any,
                                                            ) {
                                                                changed = true;
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if matched_arr {
                            for &(a, is_sp) in concat_args.iter() {
                                if is_sp {
                                    if push_write(
                                        &mut dynamic_writes,
                                        a,
                                        *out_arr,
                                        TaintPropKey::Any,
                                    ) {
                                        changed = true;
                                    }
                                } else {
                                    let mut copied_arr = false;
                                    for &a_alloc in &self.pts.values(a) {
                                        if self.container_kinds.get(&a_alloc)
                                            == Some(&ContainerKind::Array)
                                        {
                                            copied_arr = true;
                                            if let Some(writes) = writes_by_alloc.get(&a_alloc) {
                                                for (_, val_src) in &writes.all {
                                                    if push_write(
                                                        &mut dynamic_writes,
                                                        *val_src,
                                                        *out_arr,
                                                        TaintPropKey::Any,
                                                    ) {
                                                        changed = true;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                    if !copied_arr
                                        && push_write(
                                            &mut dynamic_writes,
                                            a,
                                            *out_arr,
                                            TaintPropKey::Any,
                                        )
                                    {
                                        changed = true;
                                    }
                                }
                            }
                            if push_edge(&mut self.value_edges, *out_arr, *result) {
                                changed = true;
                            }
                        } else if *allow_string && recv_pts.is_empty() {
                            builtin_matched[op_idx] = true;
                            if push_edge(&mut self.value_edges, *recv, *result) {
                                changed = true;
                            }
                            for &(a, _) in concat_args.iter() {
                                if push_edge(&mut self.value_edges, a, *result) {
                                    changed = true;
                                }
                            }
                        }
                    }
                    PendingBuiltinOp::ContainerCallback {
                        recv,
                        cb,
                        this_arg,
                        allow_map_set,
                        elem,
                        cb_res,
                        out_arr,
                        out_arr_copies_elem,
                        returns_elem,
                        result,
                    } => {
                        let mut matched = false;
                        for &alloc in &self.pts.values(*recv) {
                            let ok = match self.container_kinds.get(&alloc) {
                                Some(ContainerKind::Array) => true,
                                Some(ContainerKind::Map | ContainerKind::Set) => *allow_map_set,
                                None => false,
                            };
                            if ok {
                                matched = true;
                                builtin_matched[op_idx] = true;
                                if let Some(writes) = writes_by_alloc.get(&alloc) {
                                    for (_, val_src) in &writes.all {
                                        if push_edge(&mut self.value_edges, *val_src, *elem) {
                                            changed = true;
                                        }
                                    }
                                }
                            }
                        }
                        if matched {
                            if let Some(cb_node) = *cb {
                                for &cb_alloc in &self.pts.values(cb_node) {
                                    if let Some(fsig) = self.fn_sigs.get(&cb_alloc) {
                                        if let (Some(ta), Some(tp)) = (*this_arg, fsig.this_param) {
                                            if push_edge(&mut self.value_edges, ta, tp) {
                                                changed = true;
                                            }
                                        }
                                        if push_edge(&mut self.value_edges, fsig.ret, *cb_res) {
                                            changed = true;
                                        }
                                        if let Some(&p0) = fsig.params.first() {
                                            if push_edge(&mut self.value_edges, *elem, p0) {
                                                changed = true;
                                            }
                                        } else if let Some(rp) = fsig.rest_param {
                                            if push_edge(&mut self.value_edges, *elem, rp) {
                                                changed = true;
                                            }
                                        }
                                        if let Some(arg_obj) = fsig.arguments_node {
                                            if push_write(
                                                &mut dynamic_writes,
                                                *elem,
                                                arg_obj,
                                                position_key(0),
                                            ) {
                                                changed = true;
                                            }
                                        }
                                    } else if let Some(bound) = self.bound_user_fns.get(&cb_alloc) {
                                        if let Some(fsig) = self.fn_sigs.get(&bound.target_fn) {
                                            if let (Some(ta), Some(tp)) =
                                                (bound.bound_this.or(*this_arg), fsig.this_param)
                                            {
                                                if push_edge(&mut self.value_edges, ta, tp) {
                                                    changed = true;
                                                }
                                            }
                                            if push_edge(&mut self.value_edges, fsig.ret, *cb_res) {
                                                changed = true;
                                            }
                                            let (args, spreads) =
                                                combine_bound_user_args(bound, &[*elem], &[]);
                                            for (i, &arg) in args.iter().enumerate() {
                                                if let Some(&p) = fsig.params.get(i) {
                                                    if push_edge(&mut self.value_edges, arg, p) {
                                                        changed = true;
                                                    }
                                                } else if let Some(rp) = fsig.rest_param {
                                                    if push_edge(&mut self.value_edges, arg, rp) {
                                                        changed = true;
                                                    }
                                                }
                                                if let Some(arg_obj) = fsig.arguments_node {
                                                    if push_write(
                                                        &mut dynamic_writes,
                                                        arg,
                                                        arg_obj,
                                                        position_key(i),
                                                    ) {
                                                        changed = true;
                                                    }
                                                }
                                            }
                                            for &sp in &spreads {
                                                for &p in fsig.params.iter().skip(args.len()) {
                                                    if push_edge(&mut self.value_edges, sp, p) {
                                                        changed = true;
                                                    }
                                                }
                                                if let Some(rp) = fsig.rest_param {
                                                    if push_edge(&mut self.value_edges, sp, rp) {
                                                        changed = true;
                                                    }
                                                }
                                                if let Some(arg_obj) = fsig.arguments_node {
                                                    if push_write(
                                                        &mut dynamic_writes,
                                                        sp,
                                                        arg_obj,
                                                        TaintPropKey::Any,
                                                    ) {
                                                        changed = true;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if let Some(oa) = *out_arr {
                                let out_src = if *out_arr_copies_elem { *elem } else { *cb_res };
                                if push_write(&mut dynamic_writes, out_src, oa, TaintPropKey::Any) {
                                    changed = true;
                                }
                                if push_edge(&mut self.value_edges, oa, *result) {
                                    changed = true;
                                }
                            } else if *returns_elem
                                && push_edge(&mut self.value_edges, *elem, *result)
                            {
                                changed = true;
                            }
                        }
                    }
                    PendingBuiltinOp::ArrayReduce {
                        recv,
                        cb,
                        init,
                        elem,
                        acc,
                        cb_res,
                        result,
                    } => {
                        let mut matched = false;
                        for &alloc in &self.pts.values(*recv) {
                            if self.container_kinds.get(&alloc) == Some(&ContainerKind::Array) {
                                matched = true;
                                builtin_matched[op_idx] = true;
                                if let Some(writes) = writes_by_alloc.get(&alloc) {
                                    for (_, val_src) in &writes.all {
                                        if push_edge(&mut self.value_edges, *val_src, *elem) {
                                            changed = true;
                                        }
                                    }
                                }
                            }
                        }
                        if matched {
                            if let Some(init_node) = *init {
                                if push_edge(&mut self.value_edges, init_node, *acc) {
                                    changed = true;
                                }
                                if push_edge(&mut self.value_edges, init_node, *result) {
                                    changed = true;
                                }
                            } else if push_edge(&mut self.value_edges, *elem, *acc) {
                                changed = true;
                            }
                            if let Some(cb_node) = *cb {
                                for &cb_alloc in &self.pts.values(cb_node) {
                                    if let Some(fsig) = self.fn_sigs.get(&cb_alloc) {
                                        if push_edge(&mut self.value_edges, fsig.ret, *cb_res) {
                                            changed = true;
                                        }
                                        if let Some(&p0) = fsig.params.first() {
                                            if push_edge(&mut self.value_edges, *acc, p0) {
                                                changed = true;
                                            }
                                        }
                                        if let Some(&p1) = fsig.params.get(1) {
                                            if push_edge(&mut self.value_edges, *elem, p1) {
                                                changed = true;
                                            }
                                        }
                                        if let Some(rp) = fsig.rest_param {
                                            if push_edge(&mut self.value_edges, *acc, rp) {
                                                changed = true;
                                            }
                                            if push_edge(&mut self.value_edges, *elem, rp) {
                                                changed = true;
                                            }
                                        }
                                        if let Some(arg_obj) = fsig.arguments_node {
                                            if push_write(
                                                &mut dynamic_writes,
                                                *acc,
                                                arg_obj,
                                                position_key(0),
                                            ) {
                                                changed = true;
                                            }
                                            if push_write(
                                                &mut dynamic_writes,
                                                *elem,
                                                arg_obj,
                                                position_key(1),
                                            ) {
                                                changed = true;
                                            }
                                        }
                                    } else if let Some(bound) = self.bound_user_fns.get(&cb_alloc) {
                                        if let Some(fsig) = self.fn_sigs.get(&bound.target_fn) {
                                            if push_edge(&mut self.value_edges, fsig.ret, *cb_res) {
                                                changed = true;
                                            }
                                            let (args, spreads) =
                                                combine_bound_user_args(bound, &[*acc, *elem], &[]);
                                            for (i, &arg) in args.iter().enumerate() {
                                                if let Some(&p) = fsig.params.get(i) {
                                                    if push_edge(&mut self.value_edges, arg, p) {
                                                        changed = true;
                                                    }
                                                } else if let Some(rp) = fsig.rest_param {
                                                    if push_edge(&mut self.value_edges, arg, rp) {
                                                        changed = true;
                                                    }
                                                }
                                                if let Some(arg_obj) = fsig.arguments_node {
                                                    if push_write(
                                                        &mut dynamic_writes,
                                                        arg,
                                                        arg_obj,
                                                        position_key(i),
                                                    ) {
                                                        changed = true;
                                                    }
                                                }
                                            }
                                            for &sp in &spreads {
                                                for &p in fsig.params.iter().skip(args.len()) {
                                                    if push_edge(&mut self.value_edges, sp, p) {
                                                        changed = true;
                                                    }
                                                }
                                                if let Some(rp) = fsig.rest_param {
                                                    if push_edge(&mut self.value_edges, sp, rp) {
                                                        changed = true;
                                                    }
                                                }
                                                if let Some(arg_obj) = fsig.arguments_node {
                                                    if push_write(
                                                        &mut dynamic_writes,
                                                        sp,
                                                        arg_obj,
                                                        TaintPropKey::Any,
                                                    ) {
                                                        changed = true;
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            if push_edge(&mut self.value_edges, *cb_res, *acc) {
                                changed = true;
                            }
                            if push_edge(&mut self.value_edges, *cb_res, *result) {
                                changed = true;
                            }
                        }
                    }
                    PendingBuiltinOp::FnCall {
                        recv,
                        this_arg,
                        shifted_raw_args,
                        shifted_static_keys,
                        result,
                    } => {
                        if self.pts.is_empty_at(*recv) {
                            continue;
                        }
                        let (ref args, ref spread_args) =
                            split_positional_and_spread(shifted_raw_args);
                        let recv_allocs = self.pts.values(*recv).to_vec();
                        let recv_has_unresolved = recv_allocs
                            .iter()
                            .any(|a| self.unresolved_global_allocs.contains(a));
                        for alloc in recv_allocs {
                            if let Some(fsig) = self.fn_sigs.get(&alloc) {
                                if !recv_has_unresolved {
                                    builtin_matched[op_idx] = true;
                                }
                                if let (Some(ta), Some(tp)) = (*this_arg, fsig.this_param) {
                                    if push_edge(&mut self.value_edges, ta, tp) {
                                        changed = true;
                                    }
                                }
                                if push_edge(&mut self.value_edges, fsig.ret, *result) {
                                    changed = true;
                                }
                                for (i, &arg) in args.iter().enumerate() {
                                    if let Some(&p) = fsig.params.get(i) {
                                        if push_edge(&mut self.value_edges, arg, p) {
                                            changed = true;
                                        }
                                    } else if let Some(rp) = fsig.rest_param {
                                        if push_edge(&mut self.value_edges, arg, rp) {
                                            changed = true;
                                        }
                                    }
                                    if let Some(arg_obj) = fsig.arguments_node {
                                        if push_write(
                                            &mut dynamic_writes,
                                            arg,
                                            arg_obj,
                                            position_key(i),
                                        ) {
                                            changed = true;
                                        }
                                    }
                                }
                                for &sp in spread_args {
                                    for &p in fsig.params.iter().skip(args.len()) {
                                        if push_edge(&mut self.value_edges, sp, p) {
                                            changed = true;
                                        }
                                    }
                                    if let Some(rp) = fsig.rest_param {
                                        if push_edge(&mut self.value_edges, sp, rp) {
                                            changed = true;
                                        }
                                    }
                                    if let Some(arg_obj) = fsig.arguments_node {
                                        if push_write(
                                            &mut dynamic_writes,
                                            sp,
                                            arg_obj,
                                            TaintPropKey::Any,
                                        ) {
                                            changed = true;
                                        }
                                    }
                                }
                            } else if let Some(bound) = self.bound_user_fns.get(&alloc).cloned() {
                                if !recv_has_unresolved {
                                    builtin_matched[op_idx] = true;
                                }
                                if let Some(fsig) = self.fn_sigs.get(&bound.target_fn) {
                                    if let (Some(ta), Some(tp)) =
                                        (bound.bound_this.or(*this_arg), fsig.this_param)
                                    {
                                        if push_edge(&mut self.value_edges, ta, tp) {
                                            changed = true;
                                        }
                                    }
                                    if push_edge(&mut self.value_edges, fsig.ret, *result) {
                                        changed = true;
                                    }
                                    let (comb_args, comb_spreads) =
                                        combine_bound_user_args(&bound, args, spread_args);
                                    for (i, &arg) in comb_args.iter().enumerate() {
                                        if let Some(&p) = fsig.params.get(i) {
                                            if push_edge(&mut self.value_edges, arg, p) {
                                                changed = true;
                                            }
                                        } else if let Some(rp) = fsig.rest_param {
                                            if push_edge(&mut self.value_edges, arg, rp) {
                                                changed = true;
                                            }
                                        }
                                        if let Some(arg_obj) = fsig.arguments_node {
                                            if push_write(
                                                &mut dynamic_writes,
                                                arg,
                                                arg_obj,
                                                position_key(i),
                                            ) {
                                                changed = true;
                                            }
                                        }
                                    }
                                    for &sp in &comb_spreads {
                                        for &p in fsig.params.iter().skip(comb_args.len()) {
                                            if push_edge(&mut self.value_edges, sp, p) {
                                                changed = true;
                                            }
                                        }
                                        if let Some(rp) = fsig.rest_param {
                                            if push_edge(&mut self.value_edges, sp, rp) {
                                                changed = true;
                                            }
                                        }
                                        if let Some(arg_obj) = fsig.arguments_node {
                                            if push_write(
                                                &mut dynamic_writes,
                                                sp,
                                                arg_obj,
                                                TaintPropKey::Any,
                                            ) {
                                                changed = true;
                                            }
                                        }
                                    }
                                }
                            } else if let Some(&kind) = self.static_builtin_fns.get(&alloc) {
                                if !recv_has_unresolved {
                                    builtin_matched[op_idx] = true;
                                }
                                if materialized_static_calls.insert((1, op_idx, alloc)) {
                                    let prev_edges = self.value_edges.len();
                                    if let Some(del_op) = self.materialize_static_builtin(
                                        kind,
                                        *this_arg,
                                        shifted_raw_args,
                                        shifted_static_keys,
                                        *result,
                                        &mut extra_sinks,
                                        &mut staged_ops,
                                        &mut builtin_matched,
                                    ) {
                                        delegated_builtin_ops
                                            .entry(op_idx)
                                            .or_default()
                                            .push(del_op);
                                    }
                                    let new_edges: Vec<_> = self.value_edges.take_tail(prev_edges);
                                    for (s, d) in new_edges {
                                        push_edge(&mut self.value_edges, s, d);
                                    }
                                    truncated.resize(self.pts.len());
                                    changed = true;
                                }
                            } else if let Some((kind, bound_this, bound_raw, bound_keys)) =
                                self.bound_builtin_fns.get(&alloc).cloned()
                            {
                                if !recv_has_unresolved {
                                    builtin_matched[op_idx] = true;
                                }
                                if materialized_static_calls.insert((1, op_idx, alloc)) {
                                    let mut raw_args = bound_raw;
                                    raw_args.extend(shifted_raw_args.iter().copied());
                                    let mut static_keys = bound_keys;
                                    static_keys.extend(shifted_static_keys.iter().cloned());
                                    let prev_edges = self.value_edges.len();
                                    if let Some(del_op) = self.materialize_static_builtin(
                                        kind,
                                        bound_this.or(*this_arg),
                                        &raw_args,
                                        &static_keys,
                                        *result,
                                        &mut extra_sinks,
                                        &mut staged_ops,
                                        &mut builtin_matched,
                                    ) {
                                        delegated_builtin_ops
                                            .entry(op_idx)
                                            .or_default()
                                            .push(del_op);
                                    }
                                    let new_edges: Vec<_> = self.value_edges.take_tail(prev_edges);
                                    for (s, d) in new_edges {
                                        push_edge(&mut self.value_edges, s, d);
                                    }
                                    truncated.resize(self.pts.len());
                                    changed = true;
                                }
                            } else if let Some((default_mod_idx, default_base_dir)) =
                                self.require_fn_bases.get(&alloc).cloned()
                            {
                                let mut effective_bases: Vec<(usize, String)> = Vec::new();
                                if self.unbound_module_require_allocs.contains(&alloc) {
                                    if let Some(ta) = *this_arg {
                                        for &t_alloc in &self.pts.values(ta) {
                                            if let Some(mb) = self.module_obj_bases.get(&t_alloc) {
                                                if !effective_bases.contains(mb) {
                                                    effective_bases.push(mb.clone());
                                                }
                                            }
                                        }
                                    }
                                }
                                if effective_bases.is_empty() {
                                    effective_bases.push((default_mod_idx, default_base_dir));
                                }
                                let spec_opt = shifted_static_keys.first().and_then(|o| o.clone());
                                let has_spread = shifted_raw_args.iter().any(|(_, sp)| *sp);
                                if !has_spread {
                                    if let Some(ref spec) = spec_opt {
                                        let mut all_resolved = true;
                                        for (req_mod_idx, base_dir) in effective_bases {
                                            if materialized_static_calls.insert((
                                                2,
                                                op_idx,
                                                req_mod_idx,
                                            )) {
                                                if let Some(target_idx) = self
                                                    .resolve_module_specifier_from_dir(
                                                        &base_dir, spec, false,
                                                    )
                                                {
                                                    let caller_mod = self
                                                        .node_modules
                                                        .get(*result)
                                                        .copied()
                                                        .unwrap_or(self.current_module_idx);
                                                    self.add_module_edge(req_mod_idx, target_idx);
                                                    self.add_module_edge(caller_mod, target_idx);
                                                    if self.target_touches_omitted_nm(target_idx) {
                                                        self.omitted_nm_reachable = true;
                                                        self.omitted_nm_unbounded = true;
                                                        self.omitted_nm_nodes.push(*result);
                                                    }
                                                    let target = &self.modules[target_idx];
                                                    let target_src = if target.is_esm {
                                                        target
                                                            .esm_module_exports_override
                                                            .unwrap_or(target.esm_ns_alloc)
                                                    } else {
                                                        target.cjs_exports_node
                                                    };
                                                    if push_edge(
                                                        &mut self.value_edges,
                                                        target_src,
                                                        *result,
                                                    ) {
                                                        changed = true;
                                                    }
                                                } else if is_node_builtin_specifier(spec) {
                                                    // Built-in module resolved cleanly.
                                                } else {
                                                    all_resolved = false;
                                                    self.record_omitted_spec(
                                                        &base_dir,
                                                        spec,
                                                        false,
                                                        Some(*result),
                                                    );
                                                }
                                            }
                                        }
                                        if all_resolved && !recv_has_unresolved {
                                            builtin_matched[op_idx] = true;
                                        }
                                    } else {
                                        self.record_dynamic_omitted(Some(*result));
                                    }
                                } else {
                                    self.record_dynamic_omitted(Some(*result));
                                }
                            }
                        }
                    }
                    PendingBuiltinOp::FnApply {
                        recv,
                        this_arg,
                        args_arr,
                        args_arr_from_spread,
                        result,
                    } => {
                        let recv_allocs = self.pts.values(*recv).to_vec();
                        let recv_has_unresolved = recv_allocs
                            .iter()
                            .any(|a| self.unresolved_global_allocs.contains(a));
                        for alloc in recv_allocs {
                            if let Some(fsig) = self.fn_sigs.get(&alloc) {
                                if !recv_has_unresolved {
                                    builtin_matched[op_idx] = true;
                                }
                                if let (Some(ta), Some(tp)) = (*this_arg, fsig.this_param) {
                                    if push_edge(&mut self.value_edges, ta, tp) {
                                        changed = true;
                                    }
                                }
                                if push_edge(&mut self.value_edges, fsig.ret, *result) {
                                    changed = true;
                                }
                                if let Some(arr_node) = *args_arr {
                                    let mut elem_srcs = Vec::new();
                                    for &a_alloc in &self.pts.values(arr_node) {
                                        if let Some(writes) = writes_by_alloc.get(&a_alloc) {
                                            for (_, val_src) in &writes.all {
                                                elem_srcs.push(*val_src);
                                            }
                                        }
                                    }
                                    elem_srcs.push(arr_node);
                                    for src in elem_srcs {
                                        for &p in fsig.params {
                                            if push_edge(&mut self.value_edges, src, p) {
                                                changed = true;
                                            }
                                        }
                                        if let Some(rp) = fsig.rest_param {
                                            if push_edge(&mut self.value_edges, src, rp) {
                                                changed = true;
                                            }
                                        }
                                        if let Some(arg_obj) = fsig.arguments_node {
                                            if push_write(
                                                &mut dynamic_writes,
                                                src,
                                                arg_obj,
                                                TaintPropKey::Any,
                                            ) {
                                                changed = true;
                                            }
                                        }
                                    }
                                }
                            } else if let Some(bound) = self.bound_user_fns.get(&alloc).cloned() {
                                if !recv_has_unresolved {
                                    builtin_matched[op_idx] = true;
                                }
                                if let Some(fsig) = self.fn_sigs.get(&bound.target_fn) {
                                    if let (Some(ta), Some(tp)) =
                                        (bound.bound_this.or(*this_arg), fsig.this_param)
                                    {
                                        if push_edge(&mut self.value_edges, ta, tp) {
                                            changed = true;
                                        }
                                    }
                                    if push_edge(&mut self.value_edges, fsig.ret, *result) {
                                        changed = true;
                                    }
                                    let mut call_spreads = Vec::new();
                                    if let Some(arr_node) = *args_arr {
                                        for &a_alloc in &self.pts.values(arr_node) {
                                            if let Some(writes) = writes_by_alloc.get(&a_alloc) {
                                                for (_, val_src) in &writes.all {
                                                    call_spreads.push(*val_src);
                                                }
                                            }
                                        }
                                        call_spreads.push(arr_node);
                                    }
                                    let (comb_args, comb_spreads) =
                                        combine_bound_user_args(&bound, &[], &call_spreads);
                                    for (i, &arg) in comb_args.iter().enumerate() {
                                        if let Some(&p) = fsig.params.get(i) {
                                            if push_edge(&mut self.value_edges, arg, p) {
                                                changed = true;
                                            }
                                        } else if let Some(rp) = fsig.rest_param {
                                            if push_edge(&mut self.value_edges, arg, rp) {
                                                changed = true;
                                            }
                                        }
                                        if let Some(arg_obj) = fsig.arguments_node {
                                            if push_write(
                                                &mut dynamic_writes,
                                                arg,
                                                arg_obj,
                                                position_key(i),
                                            ) {
                                                changed = true;
                                            }
                                        }
                                    }
                                    for &sp in &comb_spreads {
                                        for &p in fsig.params.iter().skip(comb_args.len()) {
                                            if push_edge(&mut self.value_edges, sp, p) {
                                                changed = true;
                                            }
                                        }
                                        if let Some(rp) = fsig.rest_param {
                                            if push_edge(&mut self.value_edges, sp, rp) {
                                                changed = true;
                                            }
                                        }
                                        if let Some(arg_obj) = fsig.arguments_node {
                                            if push_write(
                                                &mut dynamic_writes,
                                                sp,
                                                arg_obj,
                                                TaintPropKey::Any,
                                            ) {
                                                changed = true;
                                            }
                                        }
                                    }
                                }
                            } else if let Some(&kind) = self.static_builtin_fns.get(&alloc) {
                                if !recv_has_unresolved {
                                    builtin_matched[op_idx] = true;
                                }
                                let arr_targets: Vec<Option<usize>> = match *args_arr {
                                    Some(arr_node) if !*args_arr_from_spread => {
                                        let pts_arr = &self.pts.values(arr_node);
                                        if pts_arr.is_empty() {
                                            vec![None]
                                        } else {
                                            pts_arr.iter().copied().map(Some).collect()
                                        }
                                    }
                                    _ => vec![None],
                                };
                                for arr_opt in arr_targets {
                                    if materialized_apply_calls.insert((op_idx, alloc, arr_opt)) {
                                        let prev_edges = self.value_edges.len();
                                        let (apply_raw, apply_keys): (
                                            Vec<(usize, bool)>,
                                            Vec<Option<String>>,
                                        ) = match (args_arr, arr_opt) {
                                            (Some(_), Some(a_alloc)) => {
                                                if let Some(lit) =
                                                    self.array_literal_elems.arguments(a_alloc)
                                                {
                                                    let k = vec![None; lit.len()];
                                                    (lit, k)
                                                } else {
                                                    let elem = self.next_node();
                                                    self.add_prop_read(
                                                        a_alloc,
                                                        TaintPropKey::Any,
                                                        elem,
                                                    );
                                                    self.add_edge(a_alloc, elem);
                                                    (vec![(elem, true)], vec![None])
                                                }
                                            }
                                            (Some(arr_node), None) => {
                                                let elem = self.next_node();
                                                self.add_prop_read(
                                                    *arr_node,
                                                    TaintPropKey::Any,
                                                    elem,
                                                );
                                                self.add_edge(*arr_node, elem);
                                                (vec![(elem, true)], vec![None])
                                            }
                                            (None, _) => (Vec::new(), Vec::new()),
                                        };
                                        if let Some(del_op) = self.materialize_static_builtin(
                                            kind,
                                            *this_arg,
                                            &apply_raw,
                                            &apply_keys,
                                            *result,
                                            &mut extra_sinks,
                                            &mut staged_ops,
                                            &mut builtin_matched,
                                        ) {
                                            delegated_builtin_ops
                                                .entry(op_idx)
                                                .or_default()
                                                .push(del_op);
                                        }
                                        let new_edges: Vec<_> =
                                            self.value_edges.take_tail(prev_edges);
                                        for (s, d) in new_edges {
                                            push_edge(&mut self.value_edges, s, d);
                                        }
                                        truncated.resize(self.pts.len());
                                        changed = true;
                                    }
                                }
                            } else if let Some((kind, bound_this, bound_raw, bound_keys)) =
                                self.bound_builtin_fns.get(&alloc).cloned()
                            {
                                if !recv_has_unresolved {
                                    builtin_matched[op_idx] = true;
                                }
                                let arr_targets: Vec<Option<usize>> = match *args_arr {
                                    Some(arr_node) if !*args_arr_from_spread => {
                                        let pts_arr = &self.pts.values(arr_node);
                                        if pts_arr.is_empty() {
                                            vec![None]
                                        } else {
                                            pts_arr.iter().copied().map(Some).collect()
                                        }
                                    }
                                    _ => vec![None],
                                };
                                for arr_opt in arr_targets {
                                    if materialized_apply_calls.insert((op_idx, alloc, arr_opt)) {
                                        let prev_edges = self.value_edges.len();
                                        let mut raw_args = bound_raw.clone();
                                        let mut static_keys = bound_keys.clone();
                                        match (args_arr, arr_opt) {
                                            (Some(_), Some(a_alloc)) => {
                                                if let Some(lit) =
                                                    self.array_literal_elems.arguments(a_alloc)
                                                {
                                                    let k_len = lit.len();
                                                    raw_args.extend(lit);
                                                    static_keys
                                                        .extend(std::iter::repeat_n(None, k_len));
                                                } else {
                                                    let elem = self.next_node();
                                                    self.add_prop_read(
                                                        a_alloc,
                                                        TaintPropKey::Any,
                                                        elem,
                                                    );
                                                    self.add_edge(a_alloc, elem);
                                                    raw_args.push((elem, true));
                                                    static_keys.push(None);
                                                }
                                            }
                                            (Some(arr_node), None) => {
                                                let elem = self.next_node();
                                                self.add_prop_read(
                                                    *arr_node,
                                                    TaintPropKey::Any,
                                                    elem,
                                                );
                                                self.add_edge(*arr_node, elem);
                                                raw_args.push((elem, true));
                                                static_keys.push(None);
                                            }
                                            (None, _) => {}
                                        }
                                        if let Some(del_op) = self.materialize_static_builtin(
                                            kind,
                                            bound_this.or(*this_arg),
                                            &raw_args,
                                            &static_keys,
                                            *result,
                                            &mut extra_sinks,
                                            &mut staged_ops,
                                            &mut builtin_matched,
                                        ) {
                                            delegated_builtin_ops
                                                .entry(op_idx)
                                                .or_default()
                                                .push(del_op);
                                        }
                                        let new_edges: Vec<_> =
                                            self.value_edges.take_tail(prev_edges);
                                        for (s, d) in new_edges {
                                            push_edge(&mut self.value_edges, s, d);
                                        }
                                        truncated.resize(self.pts.len());
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                    PendingBuiltinOp::FnBind {
                        recv,
                        this_arg,
                        shifted_raw_args,
                        shifted_static_keys,
                        result,
                    } => {
                        if self.pts.is_empty_at(*recv) {
                            continue;
                        }
                        let (ref args, ref spread_args) =
                            split_positional_and_spread(shifted_raw_args);
                        let recv_allocs = self.pts.values(*recv).to_vec();
                        let recv_has_unresolved = recv_allocs
                            .iter()
                            .any(|a| self.unresolved_global_allocs.contains(a));
                        for alloc in recv_allocs {
                            if self.fn_sigs.contains_key(&alloc) {
                                if !recv_has_unresolved {
                                    builtin_matched[op_idx] = true;
                                }
                                if this_arg.is_none() && args.is_empty() && spread_args.is_empty() {
                                    if push_edge(&mut self.value_edges, alloc, *result) {
                                        changed = true;
                                    }
                                } else {
                                    let bound_alloc = if let Some(&existing) =
                                        bound_user_allocs.get(&(op_idx, alloc))
                                    {
                                        existing
                                    } else {
                                        let na = self.new_alloc_node();
                                        truncated.resize(self.pts.len());
                                        self.bound_user_fns.insert(
                                            na,
                                            BoundUserFn {
                                                target_fn: alloc,
                                                bound_this: *this_arg,
                                                bound_args: args.clone(),
                                                bound_spread_args: spread_args.clone(),
                                            },
                                        );
                                        bound_user_allocs.insert((op_idx, alloc), na);
                                        na
                                    };
                                    if push_edge(&mut self.value_edges, bound_alloc, *result) {
                                        changed = true;
                                    }
                                }
                            } else if let Some(prev_bound) =
                                self.bound_user_fns.get(&alloc).cloned()
                            {
                                if !recv_has_unresolved {
                                    builtin_matched[op_idx] = true;
                                }
                                if this_arg.is_none() && args.is_empty() && spread_args.is_empty() {
                                    if push_edge(&mut self.value_edges, alloc, *result) {
                                        changed = true;
                                    }
                                } else {
                                    let bound_alloc = if let Some(&existing) =
                                        bound_user_allocs.get(&(op_idx, alloc))
                                    {
                                        existing
                                    } else {
                                        let na = self.new_alloc_node();
                                        truncated.resize(self.pts.len());
                                        let (comb_args, comb_spreads) =
                                            combine_bound_user_args(&prev_bound, args, spread_args);
                                        self.bound_user_fns.insert(
                                            na,
                                            BoundUserFn {
                                                target_fn: prev_bound.target_fn,
                                                bound_this: prev_bound.bound_this.or(*this_arg),
                                                bound_args: comb_args,
                                                bound_spread_args: comb_spreads,
                                            },
                                        );
                                        bound_user_allocs.insert((op_idx, alloc), na);
                                        na
                                    };
                                    if push_edge(&mut self.value_edges, bound_alloc, *result) {
                                        changed = true;
                                    }
                                }
                            } else if let Some(&kind) = self.static_builtin_fns.get(&alloc) {
                                if !recv_has_unresolved {
                                    builtin_matched[op_idx] = true;
                                }
                                if this_arg.is_none() && shifted_raw_args.is_empty() {
                                    if push_edge(&mut self.value_edges, *recv, *result) {
                                        changed = true;
                                    }
                                } else {
                                    let bound_alloc = if let Some(&existing) =
                                        bound_allocs.get(&(op_idx, alloc))
                                    {
                                        existing
                                    } else {
                                        let na = self.new_alloc_node();
                                        truncated.resize(self.pts.len());
                                        self.bound_builtin_fns.insert(
                                            na,
                                            (
                                                kind,
                                                *this_arg,
                                                shifted_raw_args.to_vec(),
                                                shifted_static_keys.to_vec(),
                                            ),
                                        );
                                        bound_allocs.insert((op_idx, alloc), na);
                                        na
                                    };
                                    if push_edge(&mut self.value_edges, bound_alloc, *result) {
                                        changed = true;
                                    }
                                }
                            } else if let Some((kind, prev_this, prev_raw, prev_keys)) =
                                self.bound_builtin_fns.get(&alloc).cloned()
                            {
                                if !recv_has_unresolved {
                                    builtin_matched[op_idx] = true;
                                }
                                if this_arg.is_none() && shifted_raw_args.is_empty() {
                                    if push_edge(&mut self.value_edges, *recv, *result) {
                                        changed = true;
                                    }
                                } else {
                                    let bound_alloc = if let Some(&existing) =
                                        bound_allocs.get(&(op_idx, alloc))
                                    {
                                        existing
                                    } else {
                                        let na = self.new_alloc_node();
                                        truncated.resize(self.pts.len());
                                        let mut raw_args = prev_raw;
                                        raw_args.extend(shifted_raw_args.iter().copied());
                                        let mut static_keys = prev_keys;
                                        static_keys.extend(shifted_static_keys.iter().cloned());
                                        self.bound_builtin_fns.insert(
                                            na,
                                            (kind, prev_this.or(*this_arg), raw_args, static_keys),
                                        );
                                        bound_allocs.insert((op_idx, alloc), na);
                                        na
                                    };
                                    if push_edge(&mut self.value_edges, bound_alloc, *result) {
                                        changed = true;
                                    }
                                }
                            } else if let Some((default_mod_idx, default_base_dir)) =
                                self.require_fn_bases.get(&alloc).cloned()
                            {
                                // `module.require.bind(other)` binds the receiver module's directory
                                // cleanly (leaving standalone `require.bind(...)` bound to its own
                                // module directory) and marks this `FnBind` matched!
                                if !recv_has_unresolved && shifted_raw_args.is_empty() {
                                    builtin_matched[op_idx] = true;
                                }
                                let mut target_bases: Vec<(usize, String)> = Vec::new();
                                if self.unbound_module_require_allocs.contains(&alloc) {
                                    if let Some(ta) = *this_arg {
                                        for &t_alloc in &self.pts.values(ta) {
                                            if let Some(mb) = self.module_obj_bases.get(&t_alloc) {
                                                if !target_bases.contains(mb) {
                                                    target_bases.push(mb.clone());
                                                }
                                            }
                                        }
                                    }
                                }
                                if target_bases.is_empty() {
                                    target_bases.push((default_mod_idx, default_base_dir));
                                }
                                for (m_idx, base_dir) in target_bases {
                                    let req_alloc = if let Some(&existing) =
                                        created_require_allocs.get(&(m_idx, base_dir.clone()))
                                    {
                                        existing
                                    } else {
                                        let na = self.new_alloc_node();
                                        truncated.resize(self.pts.len());
                                        self.require_fn_bases.insert(na, (m_idx, base_dir.clone()));
                                        created_require_allocs.insert((m_idx, base_dir), na);
                                        na
                                    };
                                    if push_edge(&mut self.value_edges, req_alloc, *result) {
                                        changed = true;
                                    }
                                }
                            }
                        }
                    }
                    PendingBuiltinOp::ModuleCreateRequire {
                        arg0,
                        caller_mod,
                        result,
                    } => {
                        if let Some(a0) = *arg0 {
                            let poisoned = self.const_paths.get(a0) == Some(None);
                            let mut base_dirs: Vec<String> = Vec::new();
                            let mut all_known = !poisoned;
                            if !poisoned {
                                if let Some(Some(cp)) = self.const_paths.get(a0) {
                                    let d = cp.base_dir();
                                    if !base_dirs.contains(&d) {
                                        base_dirs.push(d);
                                    }
                                }
                                let a0_pts = &self.pts.values(a0);
                                if a0_pts.is_empty() {
                                    if base_dirs.is_empty() {
                                        all_known = false;
                                    }
                                } else {
                                    for alloc in a0_pts {
                                        if let Some(Some(cp)) = self.const_paths.get(*alloc) {
                                            let d = cp.base_dir();
                                            if !base_dirs.contains(&d) {
                                                base_dirs.push(d);
                                            }
                                        } else {
                                            all_known = false;
                                            break;
                                        }
                                    }
                                }
                            }
                            if all_known && !base_dirs.is_empty() {
                                builtin_matched[op_idx] = true;
                                for base_dir in base_dirs {
                                    let req_alloc = if let Some(&existing) =
                                        created_require_allocs.get(&(*caller_mod, base_dir.clone()))
                                    {
                                        existing
                                    } else {
                                        let na = self.new_alloc_node();
                                        truncated.resize(self.pts.len());
                                        self.require_fn_bases
                                            .insert(na, (*caller_mod, base_dir.clone()));
                                        created_require_allocs.insert((*caller_mod, base_dir), na);
                                        na
                                    };
                                    if push_edge(&mut self.value_edges, req_alloc, *result) {
                                        changed = true;
                                    }
                                }
                            } else {
                                builtin_matched[op_idx] = false;
                            }
                        }
                    }
                }
            }
            builtin_ops.append(&mut staged_ops);

            if self.value_edges.len() >= edge_limit
                || dynamic_writes.len() >= Self::MAX_SOLVE_DYNAMIC_WRITES
            {
                budget_exceeded = true;
                break;
            }
            if !changed {
                converged = true;
                break;
            }
        }
        let solver_incomplete = !converged || budget_exceeded;
        // The fixed-point indices are larger than the final graph. Release
        // them before allocating the two traversal directions.
        drop(added_edges);
        drop(added_writes);
        drop(writes_by_alloc);
        drop(prop_read_any_cursor);
        drop(materialized_static_calls);
        drop(materialized_apply_calls);
        drop(bound_allocs);
        drop(bound_user_allocs);
        drop(created_require_allocs);
        drop(edge_pts_cursor);
        drop(edge_trunc_propagated);
        drop(prop_write_pts_cursor);
        drop(call_callee_cursor);
        self.const_paths = Default::default();
        self.prop_reads.release_index();
        self.prop_writes.release_index();
        dynamic_writes.release_index();
        self.pending_calls.release_keys();
        self.array_literal_elems = Default::default();
        self.container_kinds = Default::default();
        let n_nodes = self.pts.len();
        self.node_modules.finish(n_nodes, self.current_module_idx);
        if solver_incomplete {
            truncated = NodeSet::new(0);
        } else {
            truncated.resize(n_nodes);
        }

        // Track opaque/unresolved call results, truncated points-to sets, and opaque seeds,
        // propagating opaqueness via O(V + E) forward worklist BFS so ANY property read whose
        // provenance is incomplete or truncated fails closed when flowing into a protected sink!
        let has_omitted =
            self.omitted_nm_reachable || !self.bounded_omitted_reached_files.is_empty();
        // Non-convergence already makes *every* property read incomplete.
        // Opaque propagation cannot add a guard then, but omitted exports may
        // still need forward edges. Do not relax either fallback.
        let opaque_nodes = if solver_incomplete { 0 } else { n_nodes };
        let mut opaque = NodeSet::new(opaque_nodes);
        let mut op_stack = Frontier::new(opaque_nodes);
        let mark_opaque = |node: usize, opaque: &mut NodeSet, op_stack: &mut Frontier| {
            if node < opaque_nodes && opaque.insert(node) {
                op_stack.push(node);
            }
        };
        if !solver_incomplete {
            if !truncated.is_empty() {
                for node in truncated.nodes() {
                    mark_opaque(node, &mut opaque, &mut op_stack);
                }
                for (node, allocs) in self.pts.iter().enumerate() {
                    if allocs.iter().any(|&a| a < n_nodes && truncated.contains(a)) {
                        mark_opaque(node, &mut opaque, &mut op_stack);
                    }
                }
            }
            for &seed in &self.opaque_seeds {
                mark_opaque(seed, &mut opaque, &mut op_stack);
            }
        }
        fn is_op_resolved(
            op_idx: usize,
            builtin_matched: &[bool],
            delegated_builtin_ops: &HashMap<usize, Vec<usize>>,
            visited: &mut HashSet<usize>,
        ) -> bool {
            if let Some(children) = delegated_builtin_ops.get(&op_idx) {
                if !visited.insert(op_idx) {
                    return false;
                }
                children
                    .iter()
                    .any(|&c| is_op_resolved(c, builtin_matched, delegated_builtin_ops, visited))
            } else {
                builtin_matched.get(op_idx).copied().unwrap_or(false)
            }
        }
        let is_call_resolved = |call_idx: usize, call: &CallRef<'_>| -> bool {
            let callee = self.pts.values(call.callee);
            // Dispatch records are only created for an observed allocation.
            // Points-to sets grow monotonically, so an empty callee can only
            // be resolved by a syntactically recognized builtin.
            let builtin_resolved = || {
                call.builtin_op_idx.is_some_and(|i| {
                    is_op_resolved(
                        i,
                        &builtin_matched,
                        &delegated_builtin_ops,
                        &mut HashSet::new(),
                    )
                })
            };
            if callee.is_empty() {
                return builtin_resolved();
            }
            let has_unresolved_global = callee
                .iter()
                .any(|alloc| self.unresolved_global_allocs.contains(alloc));
            if has_unresolved_global {
                return false;
            }
            if let Some(children) = delegated_call_ops.get(&call_idx) {
                let any_delegated_ok = children.iter().any(|&c| {
                    is_op_resolved(
                        c,
                        &builtin_matched,
                        &delegated_builtin_ops,
                        &mut HashSet::new(),
                    )
                });
                if !any_delegated_ok {
                    return false;
                }
            }
            let resolved_fn = resolved_require_calls.contains(&call_idx)
                || callee.iter().any(|alloc| {
                    if call.is_new {
                        self.class_sigs.contains_key(alloc)
                    } else {
                        self.fn_sigs.contains_key(alloc)
                            || self.bound_user_fns.contains_key(alloc)
                            || self.static_builtin_fns.contains_key(alloc)
                            || self.bound_builtin_fns.contains_key(alloc)
                    }
                });
            resolved_fn || builtin_resolved()
        };
        let mut unresolved = NodeSet::new(self.pending_calls.len());
        for (call_idx, call) in self.pending_calls.iter_without_keys().enumerate() {
            if !(call.optional_synthetic && self.pts.is_empty_at(call.callee))
                && !is_call_resolved(call_idx, &call)
            {
                unresolved.insert(call_idx);
                mark_opaque(call.result, &mut opaque, &mut op_stack);
            }
        }
        drop(delegated_builtin_ops);
        drop(delegated_call_ops);
        drop(resolved_require_calls);
        self.static_builtin_fns = Default::default();
        self.bound_builtin_fns = Default::default();

        for (op_idx, op) in builtin_ops.iter().enumerate() {
            if let PendingBuiltinOp::ModuleCreateRequire {
                caller_mod, result, ..
            } = &op
            {
                if !builtin_matched[op_idx] {
                    self.module_dynamic_imports.insert(*caller_mod);
                    mark_opaque(*result, &mut opaque, &mut op_stack);
                }
            }
        }

        // Initial sinks are already deduplicated. Reuse the same bits for
        // the entire backward closure and enqueue each root exactly once.
        let mut tainted = std::mem::take(&mut self.protected_sinks);
        tainted.resize(n_nodes);
        for sink in extra_sinks {
            if sink < n_nodes {
                tainted.insert(sink);
            }
        }
        // Partition archive modules into undirected dependency components so conservative
        // incomplete-source / unresolved-call fallbacks in an unrelated/disconnected module
        // (e.g. an unused entrypoint referencing a third-party package) NEVER suppress genuine UI
        // labels in independent modules. Any module with a truly dynamic unresolved `require(expr)`
        // or `import(expr)` conservatively links to all archive modules.
        let comp_of_mod = module_components(
            self.modules.len().max(1),
            &self.module_edges,
            &self.module_dynamic_imports,
        );
        self.module_edges = Vec::new();
        let one_component = comp_of_mod.iter().all(|&component| component == 0);
        all_writes_proven |= solver_incomplete
            && one_component
            && self
                .prop_reads
                .iter()
                .any(|(_, dst, k)| matches!(k, TaintPropKey::Any) && tainted.contains(dst));

        if all_writes_proven && read_edges.len() == 0 {
            read_edges = std::mem::take(&mut self.prop_reads).into_pairs();
        }
        // No additional reverse walk can change either decision when both
        // guards already have witnesses among the original sinks. Never use
        // returns, writes or omitted exports as evidence for these decisions.
        let all_guards_proven = all_writes_proven
            && self
                .pending_calls
                .headers()
                .enumerate()
                .any(|(idx, call)| unresolved.contains(idx) && tainted.contains(call.result));
        let mut sealed_writes = ValueEdges::default();
        if all_guards_proven {
            for ret in self.fn_sigs.returns() {
                tainted.insert(ret);
            }
            // Only writes with an allocation have successors in the omitted
            // closure. The write value itself is already a protected root.
            for (value, object) in std::mem::take(&mut self.prop_writes).into_endpoints() {
                tainted.insert(value);
                if has_omitted && !self.pts.is_empty_at(value) {
                    sealed_writes.push((value, object));
                }
            }
            for (value, _) in dynamic_writes.endpoints() {
                tainted.insert(value);
            }
        }

        let fwd_op = (!solver_incomplete || has_omitted).then(|| {
            Adjacency::build(n_nodes, |add| {
                for (src, dst) in self.value_edges.iter() {
                    if src < n_nodes && dst < n_nodes {
                        add(src, dst);
                    }
                }
                for (obj, val_dst) in read_edges.iter().chain(self.prop_reads.endpoints()) {
                    if obj < n_nodes && val_dst < n_nodes {
                        add(obj, val_dst);
                    }
                }
                for call in self.pending_calls.headers() {
                    if self.empty_member_callee != Some(call.callee)
                        && call.callee < n_nodes
                        && call.result < n_nodes
                    {
                        add(call.callee, call.result);
                    }
                    if let Some(rn) = call.receiver {
                        if rn < n_nodes && call.result < n_nodes {
                            add(rn, call.result);
                        }
                    }
                }
                let mut connect = |recv: usize, targets: &[usize]| {
                    if recv < n_nodes {
                        for &dst in targets {
                            if dst < n_nodes {
                                add(recv, dst);
                            }
                        }
                    }
                };
                for op in builtin_ops.iter() {
                    match &op {
                        PendingBuiltinOp::MapSet { recv, result, .. }
                        | PendingBuiltinOp::MapGet { recv, result, .. }
                        | PendingBuiltinOp::SetAdd { recv, result, .. }
                        | PendingBuiltinOp::ArrayElemRead { recv, result, .. }
                        | PendingBuiltinOp::StringTransform { recv, result }
                        | PendingBuiltinOp::FnCall { recv, result, .. }
                        | PendingBuiltinOp::FnApply { recv, result, .. }
                        | PendingBuiltinOp::FnBind { recv, result, .. } => {
                            connect(*recv, &[*result])
                        }
                        PendingBuiltinOp::ArraySplice {
                            recv,
                            removed_arr,
                            result,
                            ..
                        } => connect(*recv, &[*removed_arr, *result]),
                        PendingBuiltinOp::ContainerValues {
                            recv,
                            iter_arr,
                            result,
                        } => connect(*recv, &[*iter_arr, *result]),
                        PendingBuiltinOp::ContainerEntries {
                            recv,
                            iter_arr,
                            pair,
                            result,
                        } => connect(*recv, &[*pair, *iter_arr, *result]),
                        PendingBuiltinOp::ArrayTransform {
                            recv,
                            out_arr,
                            result,
                            ..
                        } => connect(*recv, &[*out_arr, *result]),
                        PendingBuiltinOp::ContainerCallback {
                            recv,
                            elem,
                            cb_res,
                            out_arr,
                            result,
                            ..
                        } => {
                            connect(*recv, &[*elem, *cb_res, *result]);
                            if let Some(oa) = *out_arr {
                                connect(*recv, &[oa]);
                            }
                        }
                        PendingBuiltinOp::ArrayReduce {
                            recv,
                            elem,
                            acc,
                            cb_res,
                            result,
                            ..
                        } => connect(*recv, &[*elem, *acc, *cb_res, *result]),
                        PendingBuiltinOp::ModuleCreateRequire { arg0, result, .. } => {
                            if let Some(a0) = *arg0 {
                                connect(a0, &[*result])
                            } else {
                                continue;
                            }
                        }
                        PendingBuiltinOp::LookupPredicate { .. }
                        | PendingBuiltinOp::ArrayPush { .. } => continue,
                    };
                }
            })
        });
        if let Some(graph) = &fwd_op {
            if !solver_incomplete {
                graph.propagate(&mut opaque, &mut op_stack);
            }
        }
        drop(op_stack);
        let fwd_op = fwd_op.filter(|_| has_omitted);

        // A missing module without a local binding can trigger export protection
        // without seeding any values. Its supplied-input traversal still runs.
        let mut is_omitted_nm_val = NodeSet::new(0);
        if let Some(graph) = fwd_op
            .as_ref()
            .filter(|_| !self.omitted_nm_nodes.is_empty())
        {
            is_omitted_nm_val.resize(n_nodes);
            let mut om_stack = Frontier::new(n_nodes);
            for &n in &self.omitted_nm_nodes {
                if n < n_nodes && is_omitted_nm_val.insert(n) {
                    om_stack.push(n);
                }
            }
            graph.propagate(&mut is_omitted_nm_val, &mut om_stack);
        }
        let has_omitted_values = !is_omitted_nm_val.is_empty();

        let mut alloc_writes = None;
        let (exposed_values, conservative_export_protection) = if let Some(graph) = fwd_op {
            let writes = self.allocation_writes(&dynamic_writes, &sealed_writes, all_guards_proven);
            let closure = self.omitted_exposure(exposure::ExposureInputs {
                forward: &graph,
                omitted: &is_omitted_nm_val,
                alloc_writes: &writes,
                copies: &copied_values_by_target,
                ops: &builtin_ops,
                matched: &builtin_matched,
                sealed_writes: &sealed_writes,
            });
            if !all_writes_proven {
                alloc_writes = Some(writes);
            }
            closure
        } else {
            (NodeSet::new(0), false)
        };
        drop(sealed_writes);
        drop(builtin_ops);
        drop(builtin_matched);
        drop(copied_values_by_target);
        let return_nodes: Vec<_> = if all_guards_proven {
            self.pts = PointsTo::default();
            dynamic_writes = PropertyEdges::default();
            for value in exposed_values.nodes() {
                tainted.insert(value);
            }
            Vec::new()
        } else {
            self.fn_sigs.returns().collect()
        };
        self.fn_sigs = Default::default();
        self.class_sigs = Default::default();
        self.bound_user_fns = Default::default();

        // Backward BFS from all protected sinks over resolved reverse edges, PLUS reverse
        // provenance links across incomplete/opaque property-read chains (`obj.a.b.c`) and
        // unresolved call chains (`f1(f2(cfg)).x.y`) so multi-hop unmodeled wrappers ALWAYS
        // propagate taint back to EVERY intermediate property name AND the originating argument!
        let rev = Adjacency::build(n_nodes, |add| {
            for (src, dst) in self.value_edges.iter() {
                add(dst, src);
            }
            for (obj, val_dst) in read_edges.iter().chain(self.prop_reads.endpoints()) {
                if val_dst < n_nodes
                    && obj < n_nodes
                    && (solver_incomplete || self.pts.is_empty_at(obj) || opaque.contains(obj))
                {
                    add(val_dst, obj);
                }
            }
            for (call_idx, call) in self.pending_calls.iter_without_keys().enumerate() {
                if unresolved.contains(call_idx) && call.result < n_nodes {
                    if let Some(rn) = call.receiver {
                        if rn < n_nodes {
                            add(call.result, rn);
                        }
                    }
                    for (arg, _) in call.raw_args.iter() {
                        if arg < n_nodes {
                            add(call.result, arg);
                        }
                    }
                }
            }
        });
        self.value_edges = Default::default();
        drop(read_edges);
        if all_guards_proven {
            self.pending_calls = PendingCalls::default();
        }
        let mut stack = Frontier::new(n_nodes);
        for sink in tainted.nodes() {
            stack.push(sink);
        }
        rev.propagate(&mut tainted, &mut stack);

        if !all_guards_proven {
            let node_comp = |node: usize| -> usize {
                if one_component {
                    return 0;
                }
                let m = self.node_modules.get(node).copied().unwrap_or(0);
                comp_of_mod.get(m).copied().unwrap_or(0)
            };

            // An already-tainted wildcard in a single incomplete component guarantees
            // every write will be protected. Nested argument traversal can only add
            // a subset of those writes. Keep the initial unresolved-call test separate:
            // only the original sinks can trigger the return-value guard.
            let mut protect_all_writes = all_writes_proven
                || solver_incomplete
                    && one_component
                    && self.prop_reads.iter().any(|(_, dst, key)| {
                        matches!(key, TaintPropKey::Any) && tainted.contains(dst)
                    });

            // Fail-closed guard for unresolved calls whose return value flows DIRECTLY into a
            // protected sink (e.g. `items[mysteryBox.get()]` or `items[dynamicTrap()]` with no
            // trailing `.label` read), scoped to the caller's connected module component:
            let mut tainted_unresolved_comps: HashSet<usize> = HashSet::new();
            let mut tainted_call_arg_roots: Vec<usize> = Vec::new();
            for (call_idx, call) in self.pending_calls.iter_without_keys().enumerate() {
                if call.result < n_nodes
                    && tainted.contains(call.result)
                    && unresolved.contains(call_idx)
                {
                    tainted_unresolved_comps.insert(node_comp(call.result));
                    if protect_all_writes {
                        break;
                    }
                    if let Some(rn) = call.receiver {
                        tainted_call_arg_roots.push(rn);
                    }
                    tainted_call_arg_roots.extend(call.raw_args.iter().map(|(arg, _)| arg));
                }
            }
            drop(unresolved);
            self.pending_calls = PendingCalls::default();
            if !tainted_unresolved_comps.is_empty() {
                for ret in return_nodes {
                    if ret < n_nodes
                        && tainted_unresolved_comps.contains(&node_comp(ret))
                        && tainted.insert(ret)
                    {
                        stack.push(ret);
                    }
                }
                if !tainted_call_arg_roots.is_empty() {
                    let mut reachable_allocs = NodeSet::new(n_nodes);
                    let mut alloc_worklist: Vec<usize> = Vec::new();
                    for root in tainted_call_arg_roots {
                        if root < n_nodes {
                            for &alloc in &self.pts.values(root) {
                                if reachable_allocs.insert(alloc) {
                                    alloc_worklist.push(alloc);
                                }
                            }
                        }
                    }
                    let alloc_writes_map = alloc_writes.unwrap_or_else(|| {
                        self.allocation_writes(&dynamic_writes, &ValueEdges::default(), false)
                    });
                    while let Some(alloc) = alloc_worklist.pop() {
                        for val_src in alloc_writes_map.neighbors(alloc) {
                            if val_src < n_nodes {
                                if tainted.insert(val_src) {
                                    stack.push(val_src);
                                }
                                for &nested_alloc in &self.pts.values(val_src) {
                                    if reachable_allocs.insert(nested_alloc) {
                                        alloc_worklist.push(nested_alloc);
                                    }
                                }
                            }
                        }
                    }
                }
                if !protect_all_writes {
                    rev.propagate(&mut tainted, &mut stack);
                }
            }

            // Fail-closed incomplete-source guard (scoped to connected module component): if ANY
            // property read `obj.<key>` flows into a protected sink while `obj`'s provenance is
            // incomplete (`solver_incomplete`, `pts[obj]` empty, or `opaque.contains(obj)` including any
            // truncated points-to set), conservatively protect all writes to `<key>` within the same
            // connected module component!
            // Note: when `*obj` is purely a direct return from an omitted external module covered by
            // the `omitted_nm_unbounded` guard below (which already protects all writable module
            // exports, `globalThis` writes, and arguments passed into omitted module calls), skip
            // over-tainting unrelated non-escaping local object literals in the caller module.
            let mut incomplete_named_by_comp: HashMap<usize, HashSet<Arc<str>>> = HashMap::new();
            let mut incomplete_any_comps: HashSet<usize> = HashSet::new();
            if !protect_all_writes {
                for (obj, val_dst, read_key) in self.prop_reads.iter() {
                    let purely_omitted_external = has_omitted_values
                        && self.omitted_nm_unbounded
                        && !solver_incomplete
                        && !truncated.contains(obj)
                        && self.pts.is_empty_at(obj)
                        && is_omitted_nm_val.contains(obj);
                    if tainted.contains(val_dst)
                        && !purely_omitted_external
                        && (solver_incomplete || self.pts.is_empty_at(obj) || opaque.contains(obj))
                    {
                        let comp = node_comp(val_dst);
                        match read_key {
                            TaintPropKey::Named(name) => {
                                incomplete_named_by_comp
                                    .entry(comp)
                                    .or_default()
                                    .insert(name.clone());
                            }
                            TaintPropKey::Any => {
                                if one_component {
                                    protect_all_writes = true;
                                    break;
                                }
                                incomplete_any_comps.insert(comp);
                            }
                        }
                    }
                }
            }
            drop(truncated);
            drop(opaque);
            self.prop_reads = PropertyEdges::default();
            if protect_all_writes {
                for (value, _) in self
                    .prop_writes
                    .endpoints()
                    .chain(dynamic_writes.endpoints())
                {
                    if tainted.insert(value) {
                        stack.push(value);
                    }
                }
                rev.propagate(&mut tainted, &mut stack);
            } else if !incomplete_any_comps.is_empty() || !incomplete_named_by_comp.is_empty() {
                for (val_src, obj, write_key) in
                    self.prop_writes.iter().chain(dynamic_writes.iter())
                {
                    let comp_src = node_comp(val_src);
                    let comp_obj = node_comp(obj);
                    let matches_comp = |comp: usize| -> bool {
                        incomplete_any_comps.contains(&comp)
                            || match write_key {
                                TaintPropKey::Any => incomplete_named_by_comp.contains_key(&comp),
                                TaintPropKey::Named(name) => incomplete_named_by_comp
                                    .get(&comp)
                                    .is_some_and(|set| set.contains(name)),
                            }
                    };
                    if (matches_comp(comp_src) || matches_comp(comp_obj)) && tainted.insert(val_src)
                    {
                        stack.push(val_src);
                    }
                }
                rev.propagate(&mut tainted, &mut stack);
            }

            // Merge escape roots last. They may reach the original guards but
            // must not retroactively trigger unresolved-call or wildcard guards.
            for value in exposed_values.nodes() {
                if tainted.insert(value) {
                    stack.push(value);
                }
            }
            rev.propagate(&mut tainted, &mut stack);
        }
        drop(rev);

        let modules = self
            .span_nodes
            .into_iter()
            .map(|entries| entries.protected(&tainted))
            .collect();
        ProtectedSpans {
            modules,
            conservative_export_protection,
        }
    }
}

/// Summary of AST-verified `enable_i18n` Statsig gate occurrences inside a JS module.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnableI18nGateScan {
    pub recognized_count: usize,
    pub changed_count: usize,
    pub ambiguous_count: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum GateReceiverKind {
    LocalGate,
    ProvenNonGate,
    Ambiguous,
    #[default]
    Unknown,
}

fn merge_gate_arg_kind(prev: Option<GateReceiverKind>, next: GateReceiverKind) -> GateReceiverKind {
    match (prev, next) {
        (None, k) => k,
        (Some(p), k) if p == k => p,
        (Some(GateReceiverKind::Ambiguous), _) | (_, GateReceiverKind::Ambiguous) => {
            GateReceiverKind::Ambiguous
        }
        (Some(GateReceiverKind::ProvenNonGate), _) | (_, GateReceiverKind::ProvenNonGate) => {
            GateReceiverKind::Ambiguous
        }
        _ => GateReceiverKind::Unknown,
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct ModuleGateExports {
    cjs_or_default_receiver: GateReceiverKind,
    cjs_or_default_callable: GateReceiverKind,
    cjs_or_default_class: GateReceiverKind,
    cjs_or_default_factory: GateReceiverKind,
    named_receivers: HashMap<String, GateReceiverKind>,
    named_callables: HashMap<String, GateReceiverKind>,
    named_classes: HashMap<String, GateReceiverKind>,
    named_factories: HashMap<String, GateReceiverKind>,
}

struct GateArchiveContext<'a> {
    current_dir: String,
    index: &'a ArchiveModuleIndex,
    module_exports: &'a HashMap<String, ModuleGateExports>,
}

#[derive(Default)]
struct GateScope {
    declaration_offsets: HashMap<String, u32>,
    receivers: HashMap<String, GateReceiverKind>,
    callables: HashMap<String, GateReceiverKind>,
    classes: HashMap<String, GateReceiverKind>,
    factories: HashMap<String, GateReceiverKind>,
    param_passthrough_factories: HashMap<String, usize>,
    fn_aliases: HashMap<String, String>,
    instance_classes: HashMap<String, String>,
    imported_namespaces: HashMap<String, String>,
    obj_prop_receivers: HashMap<String, HashMap<String, GateReceiverKind>>,
    obj_prop_callables: HashMap<String, HashMap<String, GateReceiverKind>>,
    array_lengths: HashMap<String, usize>,
    tainted_containers: HashSet<String>,
    // Objects that can name the same receiver through storage, extraction or rebinding.
    // Membership alone does not invalidate a gate; a write/escape does.
    stored_references: HashMap<String, HashSet<String>>,
    // Captured reads can execute after the source position where we first classify them.
    deferred_reads: HashMap<String, Vec<DeferredGateRead>>,
    create_require_fns: HashSet<String>,
    custom_requires: HashMap<String, String>,
}

struct DeferredGateRead {
    key: (usize, usize),
    property: Option<String>,
    // None for a closure capture, otherwise the enclosing loop whose back edge can revisit it.
    loop_end: Option<u32>,
}

struct EnableI18nGateVisitor<'s, 'a> {
    source: &'s str,
    all_key_spans: HashSet<(usize, usize)>,
    recognized_key_spans: HashSet<(usize, usize)>,
    proven_non_gate_spans: HashSet<(usize, usize)>,
    edits: Vec<(usize, usize, &'static str)>,
    recognized_count: usize,
    changed_count: usize,
    scopes: Vec<GateScope>,
    conditional_write_depth: usize,
    function_scopes: Vec<usize>,
    loop_ends: Vec<u32>,
    mutated_declarations: HashSet<u32>,
    collect_pass: bool,
    fn_param_arg_kinds: HashMap<String, Vec<Option<GateReceiverKind>>>,
    escaped_fns: HashSet<String>,
    escaped_objs: HashSet<String>,
    archive_ctx: Option<&'a GateArchiveContext<'a>>,
    exported: ModuleGateExports,
    imported_targets: std::cell::RefCell<HashSet<String>>,
}

impl<'s, 'a> EnableI18nGateVisitor<'s, 'a> {
    fn new(source: &'s str) -> Self {
        Self::new_with_archive(source, None)
    }

    fn new_with_archive(source: &'s str, archive_ctx: Option<&'a GateArchiveContext<'a>>) -> Self {
        Self {
            source,
            all_key_spans: HashSet::new(),
            recognized_key_spans: HashSet::new(),
            proven_non_gate_spans: HashSet::new(),
            edits: Vec::new(),
            recognized_count: 0,
            changed_count: 0,
            scopes: vec![GateScope::default()],
            conditional_write_depth: 0,
            function_scopes: Vec::new(),
            loop_ends: Vec::new(),
            mutated_declarations: HashSet::new(),
            collect_pass: false,
            fn_param_arg_kinds: HashMap::new(),
            escaped_fns: HashSet::new(),
            escaped_objs: HashSet::new(),
            archive_ctx,
            exported: ModuleGateExports::default(),
            imported_targets: std::cell::RefCell::new(HashSet::new()),
        }
    }

    fn note_imported_target(&self, target: &str) {
        self.imported_targets.borrow_mut().insert(target.to_owned());
    }

    fn bind_instance_class(&mut self, local_name: &str, class_name: &str) {
        if let Some(scope) = self.scopes.last_mut() {
            scope
                .instance_classes
                .insert(local_name.to_owned(), class_name.to_owned());
        }
    }

    fn lookup_instance_class(&self, name: &str) -> Option<String> {
        for scope in self.scopes.iter().rev() {
            if let Some(cls) = scope.instance_classes.get(name) {
                return Some(cls.clone());
            }
        }
        None
    }

    fn bind_imported_namespace(&mut self, local_name: &str, target_rel: &str) {
        if let Some(scope) = self.scopes.last_mut() {
            scope
                .imported_namespaces
                .insert(local_name.to_owned(), target_rel.to_owned());
        }
    }

    fn lookup_imported_namespace(&self, name: &str) -> Option<String> {
        for scope in self.scopes.iter().rev() {
            if let Some(target) = scope.imported_namespaces.get(name) {
                return Some(target.clone());
            }
        }
        None
    }

    fn bind_obj_prop_receiver(&mut self, obj_name: &str, prop: &str, kind: GateReceiverKind) {
        let canon = self.resolve_fn_alias(obj_name);
        for scope in self.scopes.iter_mut().rev() {
            if scope.receivers.contains_key(&canon)
                || scope.obj_prop_receivers.contains_key(&canon)
                || scope.array_lengths.contains_key(&canon)
            {
                scope
                    .obj_prop_receivers
                    .entry(canon)
                    .or_default()
                    .insert(prop.to_owned(), kind);
                return;
            }
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope
                .obj_prop_receivers
                .entry(canon)
                .or_default()
                .insert(prop.to_owned(), kind);
        }
    }

    fn bind_obj_prop_callable(&mut self, obj_name: &str, prop: &str, kind: GateReceiverKind) {
        let canon = self.resolve_fn_alias(obj_name);
        for scope in self.scopes.iter_mut().rev() {
            if scope.receivers.contains_key(&canon)
                || scope.obj_prop_callables.contains_key(&canon)
                || scope.obj_prop_receivers.contains_key(&canon)
            {
                scope
                    .obj_prop_callables
                    .entry(canon)
                    .or_default()
                    .insert(prop.to_owned(), kind);
                return;
            }
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope
                .obj_prop_callables
                .entry(canon)
                .or_default()
                .insert(prop.to_owned(), kind);
        }
    }

    fn bind_array_length(&mut self, arr_name: &str, len: usize) {
        let canon = self.resolve_fn_alias(arr_name);
        if let Some(scope) = self.scopes.last_mut() {
            scope.array_lengths.insert(canon, len);
        }
    }

    fn push_array_elem(&mut self, arr_name: &str, kind: GateReceiverKind) {
        let canon = self.resolve_fn_alias(arr_name);
        for scope in self.scopes.iter_mut().rev() {
            if let Some(len) = scope.array_lengths.get_mut(&canon) {
                let idx = *len;
                *len += 1;
                if kind != GateReceiverKind::Unknown {
                    scope
                        .obj_prop_receivers
                        .entry(canon)
                        .or_default()
                        .insert(idx.to_string(), kind);
                }
                return;
            }
        }
        if matches!(
            kind,
            GateReceiverKind::ProvenNonGate | GateReceiverKind::Ambiguous
        ) {
            self.taint_container(&canon);
        }
    }

    fn taint_container(&mut self, obj_name: &str) {
        let canon = self.resolve_fn_alias(obj_name);
        for scope in self.scopes.iter_mut().rev() {
            if scope.receivers.contains_key(&canon)
                || scope.obj_prop_receivers.contains_key(&canon)
                || scope.array_lengths.contains_key(&canon)
            {
                scope.tainted_containers.insert(canon);
                return;
            }
        }
        if let Some(scope) = self.scopes.last_mut() {
            scope.tainted_containers.insert(canon);
        }
    }

    fn is_container_tainted(&self, obj_name: &str) -> bool {
        let canon = self.resolve_fn_alias(obj_name);
        for scope in self.scopes.iter().rev() {
            if scope.tainted_containers.contains(&canon)
                || scope.tainted_containers.contains(obj_name)
            {
                return true;
            }
        }
        false
    }

    fn container_has_non_gate_prop(&self, obj_name: &str) -> bool {
        let canon = self.resolve_fn_alias(obj_name);
        for scope in self.scopes.iter().rev() {
            for key in [canon.as_str(), obj_name] {
                if let Some(map) = scope.obj_prop_receivers.get(key) {
                    if map.values().any(|k| {
                        matches!(
                            k,
                            GateReceiverKind::ProvenNonGate | GateReceiverKind::Ambiguous
                        )
                    }) {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn lookup_obj_prop_receiver(&self, obj_name: &str, prop: &str) -> Option<GateReceiverKind> {
        if self.is_container_tainted(obj_name) {
            return Some(GateReceiverKind::Ambiguous);
        }
        let canon = self.resolve_fn_alias(obj_name);
        for scope in self.scopes.iter().rev() {
            if let Some(map) = scope
                .obj_prop_receivers
                .get(&canon)
                .or_else(|| scope.obj_prop_receivers.get(obj_name))
            {
                if let Some(&k) = map.get(prop) {
                    return Some(k);
                }
            }
        }
        None
    }

    fn lookup_obj_prop_callable(&self, obj_name: &str, prop: &str) -> Option<GateReceiverKind> {
        if self.is_container_tainted(obj_name) {
            return Some(GateReceiverKind::Ambiguous);
        }
        let canon = self.resolve_fn_alias(obj_name);
        for scope in self.scopes.iter().rev() {
            if let Some(map) = scope
                .obj_prop_callables
                .get(&canon)
                .or_else(|| scope.obj_prop_callables.get(obj_name))
            {
                if let Some(&k) = map.get(prop) {
                    return Some(k);
                }
            }
        }
        None
    }

    fn is_create_require_fn(&self, name: &str) -> bool {
        for scope in self.scopes.iter().rev() {
            if scope.create_require_fns.contains(name) {
                return true;
            }
        }
        false
    }

    fn lookup_custom_require_dir(&self, name: &str) -> Option<String> {
        for scope in self.scopes.iter().rev() {
            if let Some(dir) = scope.custom_requires.get(name) {
                return Some(dir.clone());
            }
        }
        None
    }

    fn resolve_create_require_base_dir(&self, arg: &Expression<'_>) -> Option<String> {
        let ctx = self.archive_ctx?;
        match unwrap_expr(arg) {
            Expression::StaticMemberExpression(m)
                if m.property.name.as_str() == "url"
                    && matches!(unwrap_expr(&m.object), Expression::ImportMeta(_)) =>
            {
                Some(ctx.current_dir.clone())
            }
            Expression::StaticMemberExpression(m) if m.property.name.as_str() == "href" => {
                self.resolve_create_require_base_dir(&m.object)
            }
            Expression::NewExpression(n) if matches!(unwrap_expr(&n.callee), Expression::Identifier(id) if id.name.as_str() == "URL") =>
            {
                let rel = n
                    .arguments
                    .first()?
                    .as_expression()
                    .and_then(static_string_of_expr)?;
                let base_expr = n.arguments.get(1)?.as_expression()?;
                let base_is_meta = matches!(
                    unwrap_expr(base_expr),
                    Expression::StaticMemberExpression(m)
                        if m.property.name.as_str() == "url"
                            && matches!(unwrap_expr(&m.object), Expression::ImportMeta(_))
                );
                if !base_is_meta {
                    return None;
                }
                let (resolved, is_dir) =
                    resolve_relative_url_to_archive_path(&ctx.current_dir, rel)?;
                if is_dir {
                    Some(resolved)
                } else {
                    Some(
                        resolved
                            .rsplit_once('/')
                            .map(|(d, _)| d.to_owned())
                            .unwrap_or_default(),
                    )
                }
            }
            _ => None,
        }
    }

    fn resolve_require_call(&self, call: &CallExpression<'_>) -> Option<ResolveOutcome> {
        let ctx = self.archive_ctx?;
        let base_dir: String = match unwrap_expr(&call.callee) {
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                if name == "require" {
                    ctx.current_dir.clone()
                } else {
                    self.lookup_custom_require_dir(name)?
                }
            }
            Expression::StaticMemberExpression(m)
                if m.property.name.as_str() == "require"
                    && matches!(unwrap_expr(&m.object), Expression::Identifier(id) if id.name.as_str() == "module") =>
            {
                ctx.current_dir.clone()
            }
            _ => return None,
        };
        let spec = call
            .arguments
            .first()?
            .as_expression()
            .and_then(static_string_of_expr)?;
        let outcome = ctx.index.resolve_specifier(&base_dir, spec, false);
        if let ResolveOutcome::Found(ref target) = outcome {
            self.note_imported_target(target);
        }
        Some(outcome)
    }

    fn apply_target_exports_to_binding(&mut self, local: &str, outcome: &ResolveOutcome) {
        match outcome {
            ResolveOutcome::Found(target) => {
                self.bind_imported_namespace(local, target);
                if let Some(exp) = self.archive_ctx.and_then(|c| c.module_exports.get(target)) {
                    if exp.cjs_or_default_receiver != GateReceiverKind::Unknown {
                        self.bind_receiver(local, exp.cjs_or_default_receiver);
                    }
                    if exp.cjs_or_default_callable != GateReceiverKind::Unknown {
                        self.bind_callable(local, exp.cjs_or_default_callable);
                    }
                    if exp.cjs_or_default_class != GateReceiverKind::Unknown {
                        self.bind_class(local, exp.cjs_or_default_class);
                    }
                    if exp.cjs_or_default_factory != GateReceiverKind::Unknown {
                        self.bind_factory(local, exp.cjs_or_default_factory);
                    }
                }
            }
            ResolveOutcome::Omitted { .. } => {
                self.bind_receiver(local, GateReceiverKind::Ambiguous);
                self.bind_callable(local, GateReceiverKind::Ambiguous);
                self.bind_class(local, GateReceiverKind::Ambiguous);
                self.bind_factory(local, GateReceiverKind::Ambiguous);
            }
            _ => {}
        }
    }

    fn record_export_value_into(&self, expr: &Expression<'_>, out: &mut ModuleGateExports) {
        let unwrapped = unwrap_expr(expr);
        // Re-exporting an imported/required module directly (`module.exports = require('./read.cjs')` or `module.exports = cache`).
        if let Expression::CallExpression(c) = unwrapped {
            if let Some(ResolveOutcome::Found(target)) = self.resolve_require_call(c) {
                if let Some(src_exp) = self
                    .archive_ctx
                    .and_then(|ctx| ctx.module_exports.get(&target))
                {
                    *out = src_exp.clone();
                    return;
                }
            }
        }
        if let Expression::Identifier(id) = unwrapped {
            if let Some(target) = self.lookup_imported_namespace(id.name.as_str()) {
                if let Some(src_exp) = self
                    .archive_ctx
                    .and_then(|ctx| ctx.module_exports.get(&target))
                {
                    *out = src_exp.clone();
                    return;
                }
            }
            let name = id.name.as_str();
            if let Some(k) = self.lookup_receiver(name) {
                out.cjs_or_default_receiver = k;
            }
            if let Some(k) = self.lookup_callable(name) {
                out.cjs_or_default_callable = k;
            }
            if let Some(k) = self.lookup_class(name) {
                out.cjs_or_default_class = k;
            }
            if let Some(k) = self.lookup_factory(name) {
                out.cjs_or_default_factory = k;
            }
            for scope in self.scopes.iter().rev() {
                if let Some(props) = scope.obj_prop_receivers.get(name) {
                    for (pk, &pv) in props {
                        out.named_receivers.insert(pk.clone(), pv);
                    }
                    break;
                }
            }
            for scope in self.scopes.iter().rev() {
                if let Some(props) = scope.obj_prop_callables.get(name) {
                    for (pk, &pv) in props {
                        out.named_callables.insert(pk.clone(), pv);
                    }
                    break;
                }
            }
            return;
        }
        out.cjs_or_default_receiver = self.classify_receiver_expr(unwrapped);
        out.cjs_or_default_callable = self.classify_callable_expr(unwrapped);
        match unwrapped {
            Expression::ClassExpression(c) => {
                out.cjs_or_default_class = self.classify_class_receiver(c);
            }
            Expression::FunctionExpression(f) => {
                out.cjs_or_default_factory = self
                    .classify_factory_fn(f.body.as_ref().map(|b| b.statements.as_slice()), None);
            }
            Expression::ArrowFunctionExpression(f) => {
                out.cjs_or_default_factory = match &f.body {
                    ArrowFunctionBody::FunctionBody(body) => {
                        self.classify_factory_fn(Some(&body.statements), None)
                    }
                    other => self.classify_factory_fn(None, other.as_expression()),
                };
            }
            Expression::ObjectExpression(o) => {
                for pk in &o.properties {
                    if let ObjectPropertyKind::ObjectProperty(p) = pk {
                        if let Some(prop_name) = Self::prop_key_name(&p.key) {
                            let rk = self.classify_receiver_expr(&p.value);
                            if rk != GateReceiverKind::Unknown {
                                out.named_receivers.insert(prop_name.to_owned(), rk);
                            }
                            let ck = self.classify_callable_expr(&p.value);
                            if ck != GateReceiverKind::Unknown {
                                out.named_callables.insert(prop_name.to_owned(), ck);
                            }
                            match unwrap_expr(&p.value) {
                                Expression::ClassExpression(c) => {
                                    let clk = self.classify_class_receiver(c);
                                    if clk != GateReceiverKind::Unknown {
                                        out.named_classes.insert(prop_name.to_owned(), clk);
                                    }
                                }
                                Expression::FunctionExpression(f) => {
                                    let fk = self.classify_factory_fn(
                                        f.body.as_ref().map(|b| b.statements.as_slice()),
                                        None,
                                    );
                                    if fk != GateReceiverKind::Unknown {
                                        out.named_factories.insert(prop_name.to_owned(), fk);
                                    }
                                }
                                Expression::ArrowFunctionExpression(f) => {
                                    let fk =
                                        match &f.body {
                                            ArrowFunctionBody::FunctionBody(body) => self
                                                .classify_factory_fn(Some(&body.statements), None),
                                            other => self
                                                .classify_factory_fn(None, other.as_expression()),
                                        };
                                    if fk != GateReceiverKind::Unknown {
                                        out.named_factories.insert(prop_name.to_owned(), fk);
                                    }
                                }
                                Expression::Identifier(id) => {
                                    if let Some(clk) = self.lookup_class(id.name.as_str()) {
                                        if clk != GateReceiverKind::Unknown {
                                            out.named_classes.insert(prop_name.to_owned(), clk);
                                        }
                                    }
                                    if let Some(fk) = self.lookup_factory(id.name.as_str()) {
                                        if fk != GateReceiverKind::Unknown {
                                            out.named_factories.insert(prop_name.to_owned(), fk);
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn record_named_export_expr(&mut self, export_name: &str, expr: &Expression<'_>) {
        let rk = self.classify_receiver_expr(expr);
        if rk != GateReceiverKind::Unknown {
            self.exported
                .named_receivers
                .insert(export_name.to_owned(), rk);
        }
        let ck = self.classify_callable_expr(expr);
        if ck != GateReceiverKind::Unknown {
            self.exported
                .named_callables
                .insert(export_name.to_owned(), ck);
            if export_name == "get" {
                self.exported.cjs_or_default_receiver = ck;
            }
        }
        match unwrap_expr(expr) {
            Expression::ClassExpression(c) => {
                let clk = self.classify_class_receiver(c);
                if clk != GateReceiverKind::Unknown {
                    self.exported
                        .named_classes
                        .insert(export_name.to_owned(), clk);
                }
            }
            Expression::FunctionExpression(f) => {
                let fk = self
                    .classify_factory_fn(f.body.as_ref().map(|b| b.statements.as_slice()), None);
                if fk != GateReceiverKind::Unknown {
                    self.exported
                        .named_factories
                        .insert(export_name.to_owned(), fk);
                }
            }
            Expression::ArrowFunctionExpression(f) => {
                let fk = match &f.body {
                    ArrowFunctionBody::FunctionBody(body) => {
                        self.classify_factory_fn(Some(&body.statements), None)
                    }
                    other => self.classify_factory_fn(None, other.as_expression()),
                };
                if fk != GateReceiverKind::Unknown {
                    self.exported
                        .named_factories
                        .insert(export_name.to_owned(), fk);
                }
            }
            Expression::Identifier(id) => {
                if let Some(clk) = self.lookup_class(id.name.as_str()) {
                    if clk != GateReceiverKind::Unknown {
                        self.exported
                            .named_classes
                            .insert(export_name.to_owned(), clk);
                    }
                }
                if let Some(fk) = self.lookup_factory(id.name.as_str()) {
                    if fk != GateReceiverKind::Unknown {
                        self.exported
                            .named_factories
                            .insert(export_name.to_owned(), fk);
                    }
                }
            }
            _ => {}
        }
    }

    fn bind_fn_alias(&mut self, local_name: &str, target_fn: &str) {
        if let Some(scope) = self.scopes.last_mut() {
            scope
                .fn_aliases
                .insert(local_name.to_owned(), target_fn.to_owned());
        }
    }

    fn resolve_fn_alias(&self, name: &str) -> String {
        let mut cur = name.to_owned();
        for _ in 0..8 {
            let mut next = None;
            for scope in self.scopes.iter().rev() {
                if let Some(target) = scope.fn_aliases.get(&cur) {
                    next = Some(target.clone());
                    break;
                }
            }
            match next {
                Some(n) if n != cur => cur = n,
                _ => break,
            }
        }
        cur
    }

    fn record_fn_call_arg(&mut self, fn_name: &str, arg_idx: usize, kind: GateReceiverKind) {
        let canonical = self.resolve_fn_alias(fn_name);
        let slots = self.fn_param_arg_kinds.entry(canonical).or_default();
        if slots.len() <= arg_idx {
            slots.resize(arg_idx + 1, None);
        }
        slots[arg_idx] = Some(merge_gate_arg_kind(slots[arg_idx], kind));
    }

    fn push_scope(&mut self) {
        self.scopes.push(GateScope::default());
    }

    fn pop_scope(&mut self) {
        if self.scopes.len() > 1 {
            self.scopes.pop();
        }
    }

    fn bind_receiver(&mut self, name: &str, kind: GateReceiverKind) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.receivers.insert(name.to_owned(), kind);
        }
    }

    fn update_receiver(&mut self, name: &str, kind: GateReceiverKind) {
        self.revoke_deferred_reads(name, None);
        for scope in self.scopes.iter_mut().rev() {
            if scope.receivers.contains_key(name) {
                scope.receivers.insert(name.to_owned(), kind);
                return;
            }
        }
        self.bind_receiver(name, kind);
    }

    fn bind_callable(&mut self, name: &str, kind: GateReceiverKind) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.callables.insert(name.to_owned(), kind);
        }
    }

    fn bind_class(&mut self, name: &str, kind: GateReceiverKind) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.classes.insert(name.to_owned(), kind);
        }
    }

    fn bind_factory(&mut self, name: &str, kind: GateReceiverKind) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.factories.insert(name.to_owned(), kind);
        }
    }

    fn lookup_receiver(&self, name: &str) -> Option<GateReceiverKind> {
        for scope in self.scopes.iter().rev() {
            if let Some(&k) = scope.receivers.get(name) {
                return Some(k);
            }
        }
        None
    }

    fn lookup_callable(&self, name: &str) -> Option<GateReceiverKind> {
        for scope in self.scopes.iter().rev() {
            if let Some(&k) = scope.callables.get(name) {
                return Some(k);
            }
        }
        None
    }

    fn lookup_class(&self, name: &str) -> Option<GateReceiverKind> {
        for scope in self.scopes.iter().rev() {
            if let Some(&k) = scope.classes.get(name) {
                return Some(k);
            }
        }
        None
    }

    fn lookup_factory(&self, name: &str) -> Option<GateReceiverKind> {
        for scope in self.scopes.iter().rev() {
            if let Some(&k) = scope.factories.get(name) {
                return Some(k);
            }
        }
        None
    }

    fn collect_binding_names(pat: &BindingPattern<'_>, out: &mut HashSet<String>) {
        match pat {
            BindingPattern::BindingIdentifier(id) => {
                out.insert(id.name.as_str().to_owned());
            }
            BindingPattern::ObjectPattern(o) => {
                for p in &o.properties {
                    Self::collect_binding_names(&p.value, out);
                }
                if let Some(r) = &o.rest {
                    Self::collect_binding_names(&r.argument, out);
                }
            }
            BindingPattern::ArrayPattern(a) => {
                for el in a.elements.iter().flatten() {
                    Self::collect_binding_names(el, out);
                }
                if let Some(r) = &a.rest {
                    Self::collect_binding_names(&r.argument, out);
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                Self::collect_binding_names(&ap.left, out);
            }
        }
    }

    fn collect_stmt_locals(stmt: &Statement<'_>, locals: &mut HashSet<String>) {
        match stmt {
            Statement::VariableDeclaration(vd) => {
                for d in &vd.declarations {
                    Self::collect_binding_names(&d.id, locals);
                }
            }
            Statement::BlockStatement(b) => {
                for s in &b.body {
                    Self::collect_stmt_locals(s, locals);
                }
            }
            Statement::IfStatement(i) => {
                Self::collect_stmt_locals(&i.consequent, locals);
                if let Some(a) = &i.alternate {
                    Self::collect_stmt_locals(a, locals);
                }
            }
            Statement::SwitchStatement(sw) => {
                for c in &sw.cases {
                    for s in &c.consequent {
                        Self::collect_stmt_locals(s, locals);
                    }
                }
            }
            Statement::WhileStatement(w) => Self::collect_stmt_locals(&w.body, locals),
            Statement::DoWhileStatement(dw) => Self::collect_stmt_locals(&dw.body, locals),
            Statement::ForStatement(f) => {
                if let Some(ForStatementInit::VariableDeclaration(vd)) = &f.init {
                    for d in &vd.declarations {
                        Self::collect_binding_names(&d.id, locals);
                    }
                }
                Self::collect_stmt_locals(&f.body, locals);
            }
            Statement::ForInStatement(fi) => {
                if let ForStatementLeft::VariableDeclaration(vd) = &fi.left {
                    for d in &vd.declarations {
                        Self::collect_binding_names(&d.id, locals);
                    }
                }
                Self::collect_stmt_locals(&fi.body, locals);
            }
            Statement::ForOfStatement(fo) => {
                if let ForStatementLeft::VariableDeclaration(vd) = &fo.left {
                    for d in &vd.declarations {
                        Self::collect_binding_names(&d.id, locals);
                    }
                }
                Self::collect_stmt_locals(&fo.body, locals);
            }
            Statement::TryStatement(t) => {
                for s in &t.block.body {
                    Self::collect_stmt_locals(s, locals);
                }
                if let Some(h) = &t.handler {
                    if let Some(p) = &h.param {
                        Self::collect_binding_names(&p.pattern, locals);
                    }
                    for s in &h.body.body {
                        Self::collect_stmt_locals(s, locals);
                    }
                }
                if let Some(fin) = &t.finalizer {
                    for s in &fin.body {
                        Self::collect_stmt_locals(s, locals);
                    }
                }
            }
            Statement::LabeledStatement(l) => Self::collect_stmt_locals(&l.body, locals),
            _ => {}
        }
    }

    fn expr_refs_any(expr: &Expression<'_>, names: &HashSet<String>) -> bool {
        if names.is_empty() {
            return false;
        }
        match expr {
            Expression::Identifier(id) => names.contains(id.name.as_str()),
            Expression::ParenthesizedExpression(p) => Self::expr_refs_any(&p.expression, names),
            Expression::UnaryExpression(u) => Self::expr_refs_any(&u.argument, names),
            Expression::BinaryExpression(b) => {
                Self::expr_refs_any(&b.left, names) || Self::expr_refs_any(&b.right, names)
            }
            Expression::LogicalExpression(l) => {
                Self::expr_refs_any(&l.left, names) || Self::expr_refs_any(&l.right, names)
            }
            Expression::ConditionalExpression(c) => {
                Self::expr_refs_any(&c.test, names)
                    || Self::expr_refs_any(&c.consequent, names)
                    || Self::expr_refs_any(&c.alternate, names)
            }
            Expression::SequenceExpression(s) => {
                s.expressions.iter().any(|e| Self::expr_refs_any(e, names))
            }
            Expression::StaticMemberExpression(m) => Self::expr_refs_any(&m.object, names),
            Expression::ComputedMemberExpression(m) => {
                Self::expr_refs_any(&m.object, names) || Self::expr_refs_any(&m.expression, names)
            }
            Expression::PrivateFieldExpression(m) => Self::expr_refs_any(&m.object, names),
            Expression::CallExpression(c) => {
                Self::expr_refs_any(&c.callee, names)
                    || c.arguments.iter().any(|a| match a {
                        Argument::SpreadElement(sp) => Self::expr_refs_any(&sp.argument, names),
                        other => other
                            .as_expression()
                            .is_some_and(|e| Self::expr_refs_any(e, names)),
                    })
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(call) => {
                    Self::expr_refs_any(&call.callee, names)
                        || call.arguments.iter().any(|a| match a {
                            Argument::SpreadElement(sp) => Self::expr_refs_any(&sp.argument, names),
                            other => other
                                .as_expression()
                                .is_some_and(|e| Self::expr_refs_any(e, names)),
                        })
                }
                ChainElement::StaticMemberExpression(m) => Self::expr_refs_any(&m.object, names),
                ChainElement::ComputedMemberExpression(m) => {
                    Self::expr_refs_any(&m.object, names)
                        || Self::expr_refs_any(&m.expression, names)
                }
                ChainElement::PrivateFieldExpression(m) => Self::expr_refs_any(&m.object, names),
                ChainElement::TSNonNullExpression(t) => Self::expr_refs_any(&t.expression, names),
            },
            Expression::AwaitExpression(a) => Self::expr_refs_any(&a.argument, names),
            Expression::ObjectExpression(o) => o.properties.iter().any(|pk| match pk {
                ObjectPropertyKind::SpreadProperty(sp) => Self::expr_refs_any(&sp.argument, names),
                ObjectPropertyKind::ObjectProperty(p) => {
                    p.key
                        .as_expression()
                        .is_some_and(|e| Self::expr_refs_any(e, names))
                        || Self::expr_refs_any(&p.value, names)
                }
            }),
            Expression::ArrayExpression(a) => a.elements.iter().any(|el| match el {
                ArrayExpressionElement::SpreadElement(sp) => {
                    Self::expr_refs_any(&sp.argument, names)
                }
                ArrayExpressionElement::Elision(_) => false,
                other => other
                    .as_expression()
                    .is_some_and(|e| Self::expr_refs_any(e, names)),
            }),
            Expression::AssignmentExpression(a) => Self::expr_refs_any(&a.right, names),
            Expression::TemplateLiteral(t) => {
                t.expressions.iter().any(|e| Self::expr_refs_any(e, names))
            }
            Expression::TSAsExpression(t) => Self::expr_refs_any(&t.expression, names),
            Expression::TSSatisfiesExpression(t) => Self::expr_refs_any(&t.expression, names),
            Expression::TSNonNullExpression(t) => Self::expr_refs_any(&t.expression, names),
            Expression::TSTypeAssertion(t) => Self::expr_refs_any(&t.expression, names),
            _ => false,
        }
    }

    fn expr_has_mutation(expr: &Expression<'_>, locals: &HashSet<String>) -> bool {
        match expr {
            Expression::UnaryExpression(u) => {
                u.operator == UnaryOperator::Delete || Self::expr_has_mutation(&u.argument, locals)
            }
            Expression::AssignmentExpression(a) => {
                let is_local_ident = matches!(
                    &a.left,
                    AssignmentTarget::AssignmentTargetIdentifier(id)
                        if locals.contains(id.name.as_str())
                );
                !is_local_ident || Self::expr_has_mutation(&a.right, locals)
            }
            Expression::UpdateExpression(u) => !matches!(
                &u.argument,
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id)
                    if locals.contains(id.name.as_str())
            ),
            Expression::CallExpression(c) => {
                if let Some((recv, method)) = static_member_parts(&c.callee) {
                    if matches!(
                        method,
                        "delete"
                            | "clear"
                            | "set"
                            | "splice"
                            | "pop"
                            | "shift"
                            | "push"
                            | "unshift"
                    ) || (matches!(unwrap_expr(recv), Expression::Identifier(id) if id.name.as_str() == "Reflect")
                        && matches!(method, "deleteProperty" | "set" | "defineProperty"))
                    {
                        return true;
                    }
                }
                Self::expr_has_mutation(&c.callee, locals)
                    || c.arguments.iter().any(|a| match a {
                        Argument::SpreadElement(sp) => {
                            Self::expr_has_mutation(&sp.argument, locals)
                        }
                        other => other
                            .as_expression()
                            .is_some_and(|e| Self::expr_has_mutation(e, locals)),
                    })
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(call) => {
                    if let Some((_, method)) = static_member_parts(&call.callee) {
                        if matches!(
                            method,
                            "delete"
                                | "clear"
                                | "set"
                                | "splice"
                                | "pop"
                                | "shift"
                                | "push"
                                | "unshift"
                        ) {
                            return true;
                        }
                    }
                    Self::expr_has_mutation(&call.callee, locals)
                        || call.arguments.iter().any(|a| match a {
                            Argument::SpreadElement(sp) => {
                                Self::expr_has_mutation(&sp.argument, locals)
                            }
                            other => other
                                .as_expression()
                                .is_some_and(|e| Self::expr_has_mutation(e, locals)),
                        })
                }
                ChainElement::StaticMemberExpression(m) => {
                    Self::expr_has_mutation(&m.object, locals)
                }
                ChainElement::ComputedMemberExpression(m) => {
                    Self::expr_has_mutation(&m.object, locals)
                        || Self::expr_has_mutation(&m.expression, locals)
                }
                ChainElement::PrivateFieldExpression(m) => {
                    Self::expr_has_mutation(&m.object, locals)
                }
                ChainElement::TSNonNullExpression(t) => {
                    Self::expr_has_mutation(&t.expression, locals)
                }
            },
            Expression::ParenthesizedExpression(p) => {
                Self::expr_has_mutation(&p.expression, locals)
            }
            Expression::BinaryExpression(b) => {
                Self::expr_has_mutation(&b.left, locals)
                    || Self::expr_has_mutation(&b.right, locals)
            }
            Expression::LogicalExpression(l) => {
                Self::expr_has_mutation(&l.left, locals)
                    || Self::expr_has_mutation(&l.right, locals)
            }
            Expression::ConditionalExpression(c) => {
                Self::expr_has_mutation(&c.test, locals)
                    || Self::expr_has_mutation(&c.consequent, locals)
                    || Self::expr_has_mutation(&c.alternate, locals)
            }
            Expression::SequenceExpression(s) => s
                .expressions
                .iter()
                .any(|e| Self::expr_has_mutation(e, locals)),
            Expression::StaticMemberExpression(m) => Self::expr_has_mutation(&m.object, locals),
            Expression::ComputedMemberExpression(m) => {
                Self::expr_has_mutation(&m.object, locals)
                    || Self::expr_has_mutation(&m.expression, locals)
            }
            Expression::AwaitExpression(a) => Self::expr_has_mutation(&a.argument, locals),
            _ => false,
        }
    }

    fn expr_has_destructive_mutation(expr: &Expression<'_>) -> bool {
        match expr {
            Expression::UnaryExpression(u) => {
                u.operator == UnaryOperator::Delete
                    || Self::expr_has_destructive_mutation(&u.argument)
            }
            Expression::CallExpression(c) => {
                if let Some((recv, method)) = static_member_parts(&c.callee) {
                    if matches!(method, "delete" | "clear")
                        || (matches!(unwrap_expr(recv), Expression::Identifier(id) if id.name.as_str() == "Reflect")
                            && method == "deleteProperty")
                    {
                        return true;
                    }
                }
                Self::expr_has_destructive_mutation(&c.callee)
                    || c.arguments.iter().any(|a| match a {
                        Argument::SpreadElement(sp) => {
                            Self::expr_has_destructive_mutation(&sp.argument)
                        }
                        other => other
                            .as_expression()
                            .is_some_and(Self::expr_has_destructive_mutation),
                    })
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(call) => {
                    if let Some((_, method)) = static_member_parts(&call.callee) {
                        if matches!(method, "delete" | "clear") {
                            return true;
                        }
                    }
                    Self::expr_has_destructive_mutation(&call.callee)
                        || call.arguments.iter().any(|a| match a {
                            Argument::SpreadElement(sp) => {
                                Self::expr_has_destructive_mutation(&sp.argument)
                            }
                            other => other
                                .as_expression()
                                .is_some_and(Self::expr_has_destructive_mutation),
                        })
                }
                ChainElement::StaticMemberExpression(m) => {
                    Self::expr_has_destructive_mutation(&m.object)
                }
                ChainElement::ComputedMemberExpression(m) => {
                    Self::expr_has_destructive_mutation(&m.object)
                        || Self::expr_has_destructive_mutation(&m.expression)
                }
                ChainElement::PrivateFieldExpression(m) => {
                    Self::expr_has_destructive_mutation(&m.object)
                }
                ChainElement::TSNonNullExpression(t) => {
                    Self::expr_has_destructive_mutation(&t.expression)
                }
            },
            Expression::ParenthesizedExpression(p) => {
                Self::expr_has_destructive_mutation(&p.expression)
            }
            Expression::BinaryExpression(b) => {
                Self::expr_has_destructive_mutation(&b.left)
                    || Self::expr_has_destructive_mutation(&b.right)
            }
            Expression::LogicalExpression(l) => {
                Self::expr_has_destructive_mutation(&l.left)
                    || Self::expr_has_destructive_mutation(&l.right)
            }
            Expression::ConditionalExpression(c) => {
                Self::expr_has_destructive_mutation(&c.test)
                    || Self::expr_has_destructive_mutation(&c.consequent)
                    || Self::expr_has_destructive_mutation(&c.alternate)
            }
            Expression::SequenceExpression(s) => s
                .expressions
                .iter()
                .any(Self::expr_has_destructive_mutation),
            Expression::AssignmentExpression(a) => Self::expr_has_destructive_mutation(&a.right),
            Expression::AwaitExpression(a) => Self::expr_has_destructive_mutation(&a.argument),
            _ => false,
        }
    }

    fn expr_mutates_on_param1(
        expr: &Expression<'_>,
        locals: &HashSet<String>,
        param1_flow: &HashSet<String>,
    ) -> bool {
        match expr {
            Expression::ConditionalExpression(c) => {
                (Self::expr_refs_any(&c.test, param1_flow)
                    && (Self::expr_has_mutation(&c.consequent, locals)
                        || Self::expr_has_mutation(&c.alternate, locals)))
                    || Self::expr_mutates_on_param1(&c.test, locals, param1_flow)
                    || Self::expr_mutates_on_param1(&c.consequent, locals, param1_flow)
                    || Self::expr_mutates_on_param1(&c.alternate, locals, param1_flow)
            }
            Expression::LogicalExpression(l) => {
                (Self::expr_refs_any(&l.left, param1_flow)
                    && Self::expr_has_mutation(&l.right, locals))
                    || Self::expr_mutates_on_param1(&l.left, locals, param1_flow)
                    || Self::expr_mutates_on_param1(&l.right, locals, param1_flow)
            }
            Expression::AssignmentExpression(a) => {
                let is_local_ident = matches!(
                    &a.left,
                    AssignmentTarget::AssignmentTargetIdentifier(id)
                        if locals.contains(id.name.as_str())
                );
                (!is_local_ident && Self::expr_refs_any(&a.right, param1_flow))
                    || Self::expr_mutates_on_param1(&a.right, locals, param1_flow)
            }
            Expression::CallExpression(c) => {
                if Self::expr_has_mutation(expr, locals) && Self::expr_refs_any(expr, param1_flow) {
                    return true;
                }
                Self::expr_mutates_on_param1(&c.callee, locals, param1_flow)
                    || c.arguments.iter().any(|a| match a {
                        Argument::SpreadElement(sp) => {
                            Self::expr_mutates_on_param1(&sp.argument, locals, param1_flow)
                        }
                        other => other
                            .as_expression()
                            .is_some_and(|e| Self::expr_mutates_on_param1(e, locals, param1_flow)),
                    })
            }
            Expression::SequenceExpression(s) => s
                .expressions
                .iter()
                .any(|e| Self::expr_mutates_on_param1(e, locals, param1_flow)),
            Expression::ParenthesizedExpression(p) => {
                Self::expr_mutates_on_param1(&p.expression, locals, param1_flow)
            }
            _ => false,
        }
    }

    fn stmt_has_any_mutation(stmt: &Statement<'_>, locals: &HashSet<String>) -> bool {
        match stmt {
            Statement::BlockStatement(b) => b
                .body
                .iter()
                .any(|s| Self::stmt_has_any_mutation(s, locals)),
            Statement::ExpressionStatement(e) => Self::expr_has_mutation(&e.expression, locals),
            Statement::VariableDeclaration(vd) => vd.declarations.iter().any(|d| {
                d.init
                    .as_ref()
                    .is_some_and(|e| Self::expr_has_mutation(e, locals))
            }),
            Statement::ReturnStatement(r) => r
                .argument
                .as_ref()
                .is_some_and(|e| Self::expr_has_mutation(e, locals)),
            Statement::IfStatement(i) => {
                Self::expr_has_mutation(&i.test, locals)
                    || Self::stmt_has_any_mutation(&i.consequent, locals)
                    || i.alternate
                        .as_ref()
                        .is_some_and(|a| Self::stmt_has_any_mutation(a, locals))
            }
            Statement::SwitchStatement(sw) => {
                Self::expr_has_mutation(&sw.discriminant, locals)
                    || sw.cases.iter().any(|c| {
                        c.consequent
                            .iter()
                            .any(|s| Self::stmt_has_any_mutation(s, locals))
                    })
            }
            Statement::WhileStatement(w) => {
                Self::expr_has_mutation(&w.test, locals)
                    || Self::stmt_has_any_mutation(&w.body, locals)
            }
            Statement::DoWhileStatement(dw) => {
                Self::stmt_has_any_mutation(&dw.body, locals)
                    || Self::expr_has_mutation(&dw.test, locals)
            }
            Statement::ForStatement(f) => Self::stmt_has_any_mutation(&f.body, locals),
            Statement::ForInStatement(fi) => Self::stmt_has_any_mutation(&fi.body, locals),
            Statement::ForOfStatement(fo) => Self::stmt_has_any_mutation(&fo.body, locals),
            Statement::TryStatement(t) => {
                t.block
                    .body
                    .iter()
                    .any(|s| Self::stmt_has_any_mutation(s, locals))
                    || t.handler.as_ref().is_some_and(|h| {
                        h.body
                            .body
                            .iter()
                            .any(|s| Self::stmt_has_any_mutation(s, locals))
                    })
                    || t.finalizer.as_ref().is_some_and(|fin| {
                        fin.body
                            .iter()
                            .any(|s| Self::stmt_has_any_mutation(s, locals))
                    })
            }
            Statement::LabeledStatement(l) => Self::stmt_has_any_mutation(&l.body, locals),
            _ => false,
        }
    }

    fn stmt_inspect_get_body(
        stmt: &Statement<'_>,
        locals: &HashSet<String>,
        param1_flow: &mut HashSet<String>,
        mutates_on_param1: &mut bool,
        has_destructive_mutation: &mut bool,
        returns_param1: &mut bool,
        uses_arguments: &mut bool,
    ) {
        let mut arg_set = HashSet::new();
        arg_set.insert("arguments".to_owned());
        match stmt {
            Statement::BlockStatement(b) => {
                for s in &b.body {
                    Self::stmt_inspect_get_body(
                        s,
                        locals,
                        param1_flow,
                        mutates_on_param1,
                        has_destructive_mutation,
                        returns_param1,
                        uses_arguments,
                    );
                }
            }
            Statement::VariableDeclaration(vd) => {
                for d in &vd.declarations {
                    if let Some(init) = &d.init {
                        if Self::expr_has_destructive_mutation(init) {
                            *has_destructive_mutation = true;
                        }
                        if Self::expr_mutates_on_param1(init, locals, param1_flow) {
                            *mutates_on_param1 = true;
                        }
                        if Self::expr_refs_any(init, &arg_set) {
                            *uses_arguments = true;
                        }
                        if Self::expr_refs_any(init, param1_flow) {
                            Self::collect_binding_names(&d.id, param1_flow);
                        }
                    }
                }
            }
            Statement::ExpressionStatement(e) => {
                if Self::expr_has_destructive_mutation(&e.expression) {
                    *has_destructive_mutation = true;
                }
                if Self::expr_mutates_on_param1(&e.expression, locals, param1_flow) {
                    *mutates_on_param1 = true;
                }
                if Self::expr_refs_any(&e.expression, &arg_set) {
                    *uses_arguments = true;
                }
                if let Expression::AssignmentExpression(a) = unwrap_expr(&e.expression) {
                    if let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left {
                        if Self::expr_refs_any(&a.right, param1_flow) {
                            param1_flow.insert(id.name.as_str().to_owned());
                        }
                    }
                }
            }
            Statement::ReturnStatement(r) => {
                if let Some(arg) = &r.argument {
                    if Self::expr_has_destructive_mutation(arg) {
                        *has_destructive_mutation = true;
                    }
                    if Self::expr_mutates_on_param1(arg, locals, param1_flow) {
                        *mutates_on_param1 = true;
                    }
                    if Self::expr_refs_any(arg, &arg_set) {
                        *uses_arguments = true;
                    }
                    if Self::expr_refs_any(arg, param1_flow) {
                        *returns_param1 = true;
                    }
                }
            }
            Statement::IfStatement(i) => {
                if Self::expr_has_destructive_mutation(&i.test) {
                    *has_destructive_mutation = true;
                }
                if Self::expr_mutates_on_param1(&i.test, locals, param1_flow) {
                    *mutates_on_param1 = true;
                }
                if Self::expr_refs_any(&i.test, param1_flow)
                    && (Self::stmt_has_any_mutation(&i.consequent, locals)
                        || i.alternate
                            .as_ref()
                            .is_some_and(|a| Self::stmt_has_any_mutation(a, locals)))
                {
                    *mutates_on_param1 = true;
                }
                if Self::expr_refs_any(&i.test, &arg_set) {
                    *uses_arguments = true;
                }
                Self::stmt_inspect_get_body(
                    &i.consequent,
                    locals,
                    param1_flow,
                    mutates_on_param1,
                    has_destructive_mutation,
                    returns_param1,
                    uses_arguments,
                );
                if let Some(a) = &i.alternate {
                    Self::stmt_inspect_get_body(
                        a,
                        locals,
                        param1_flow,
                        mutates_on_param1,
                        has_destructive_mutation,
                        returns_param1,
                        uses_arguments,
                    );
                }
            }
            Statement::SwitchStatement(sw) => {
                if Self::expr_has_destructive_mutation(&sw.discriminant) {
                    *has_destructive_mutation = true;
                }
                let disc_uses_p1 = Self::expr_refs_any(&sw.discriminant, param1_flow);
                for c in &sw.cases {
                    for s in &c.consequent {
                        if disc_uses_p1 && Self::stmt_has_any_mutation(s, locals) {
                            *mutates_on_param1 = true;
                        }
                        Self::stmt_inspect_get_body(
                            s,
                            locals,
                            param1_flow,
                            mutates_on_param1,
                            has_destructive_mutation,
                            returns_param1,
                            uses_arguments,
                        );
                    }
                }
            }
            Statement::WhileStatement(w) => {
                if Self::expr_has_destructive_mutation(&w.test) {
                    *has_destructive_mutation = true;
                }
                if Self::expr_refs_any(&w.test, param1_flow)
                    && Self::stmt_has_any_mutation(&w.body, locals)
                {
                    *mutates_on_param1 = true;
                }
                Self::stmt_inspect_get_body(
                    &w.body,
                    locals,
                    param1_flow,
                    mutates_on_param1,
                    has_destructive_mutation,
                    returns_param1,
                    uses_arguments,
                );
            }
            Statement::DoWhileStatement(dw) => {
                Self::stmt_inspect_get_body(
                    &dw.body,
                    locals,
                    param1_flow,
                    mutates_on_param1,
                    has_destructive_mutation,
                    returns_param1,
                    uses_arguments,
                );
                if Self::expr_has_destructive_mutation(&dw.test) {
                    *has_destructive_mutation = true;
                }
                if Self::expr_refs_any(&dw.test, param1_flow)
                    && Self::stmt_has_any_mutation(&dw.body, locals)
                {
                    *mutates_on_param1 = true;
                }
            }
            Statement::ForStatement(f) => {
                Self::stmt_inspect_get_body(
                    &f.body,
                    locals,
                    param1_flow,
                    mutates_on_param1,
                    has_destructive_mutation,
                    returns_param1,
                    uses_arguments,
                );
            }
            Statement::ForInStatement(fi) => {
                Self::stmt_inspect_get_body(
                    &fi.body,
                    locals,
                    param1_flow,
                    mutates_on_param1,
                    has_destructive_mutation,
                    returns_param1,
                    uses_arguments,
                );
            }
            Statement::ForOfStatement(fo) => {
                Self::stmt_inspect_get_body(
                    &fo.body,
                    locals,
                    param1_flow,
                    mutates_on_param1,
                    has_destructive_mutation,
                    returns_param1,
                    uses_arguments,
                );
            }
            Statement::TryStatement(t) => {
                for s in &t.block.body {
                    Self::stmt_inspect_get_body(
                        s,
                        locals,
                        param1_flow,
                        mutates_on_param1,
                        has_destructive_mutation,
                        returns_param1,
                        uses_arguments,
                    );
                }
                if let Some(h) = &t.handler {
                    for s in &h.body.body {
                        Self::stmt_inspect_get_body(
                            s,
                            locals,
                            param1_flow,
                            mutates_on_param1,
                            has_destructive_mutation,
                            returns_param1,
                            uses_arguments,
                        );
                    }
                }
                if let Some(fin) = &t.finalizer {
                    for s in &fin.body {
                        Self::stmt_inspect_get_body(
                            s,
                            locals,
                            param1_flow,
                            mutates_on_param1,
                            has_destructive_mutation,
                            returns_param1,
                            uses_arguments,
                        );
                    }
                }
            }
            Statement::LabeledStatement(l) => Self::stmt_inspect_get_body(
                &l.body,
                locals,
                param1_flow,
                mutates_on_param1,
                has_destructive_mutation,
                returns_param1,
                uses_arguments,
            ),
            _ => {}
        }
    }

    fn classify_get_function(
        params: &FormalParameters<'_>,
        body_stmts: Option<&[Statement<'_>]>,
        body_expr: Option<&Expression<'_>>,
    ) -> GateReceiverKind {
        let mut locals = HashSet::new();
        for p in &params.items {
            Self::collect_binding_names(&p.pattern, &mut locals);
        }
        let has_rest = params.rest.is_some();
        let mut param1_flow = HashSet::new();
        if let Some(p1) = params.items.get(1) {
            Self::collect_binding_names(&p1.pattern, &mut param1_flow);
        }
        if let Some(r) = &params.rest {
            Self::collect_binding_names(&r.rest.argument, &mut locals);
            Self::collect_binding_names(&r.rest.argument, &mut param1_flow);
        }
        if let Some(stmts) = body_stmts {
            for s in stmts {
                Self::collect_stmt_locals(s, &mut locals);
            }
        }
        let mut mutates_on_param1 = false;
        let mut has_destructive_mutation = false;
        let mut returns_param1 = false;
        let mut uses_arguments = false;

        if let Some(expr) = body_expr {
            if Self::expr_has_destructive_mutation(expr) {
                has_destructive_mutation = true;
            }
            if Self::expr_mutates_on_param1(expr, &locals, &param1_flow) {
                mutates_on_param1 = true;
            }
            let mut arg_set = HashSet::new();
            arg_set.insert("arguments".to_owned());
            if Self::expr_refs_any(expr, &arg_set) {
                uses_arguments = true;
            }
            if Self::expr_refs_any(expr, &param1_flow) {
                returns_param1 = true;
            }
        } else if let Some(stmts) = body_stmts {
            for _ in 0..2 {
                for s in stmts {
                    Self::stmt_inspect_get_body(
                        s,
                        &locals,
                        &mut param1_flow,
                        &mut mutates_on_param1,
                        &mut has_destructive_mutation,
                        &mut returns_param1,
                        &mut uses_arguments,
                    );
                }
            }
        }

        if params.items.len() < 2 && !has_rest && !uses_arguments {
            return GateReceiverKind::ProvenNonGate;
        }
        if !returns_param1 && !has_rest && !uses_arguments {
            return GateReceiverKind::ProvenNonGate;
        }
        if mutates_on_param1 || has_destructive_mutation {
            return if returns_param1 {
                GateReceiverKind::Ambiguous
            } else {
                GateReceiverKind::ProvenNonGate
            };
        }
        GateReceiverKind::LocalGate
    }

    fn classify_callable_expr(&self, expr: &Expression<'_>) -> GateReceiverKind {
        match unwrap_expr(expr) {
            Expression::FunctionExpression(f) => Self::classify_get_function(
                &f.params,
                f.body.as_ref().map(|b| b.statements.as_slice()),
                None,
            ),
            Expression::ArrowFunctionExpression(f) => match &f.body {
                ArrowFunctionBody::FunctionBody(body) => {
                    Self::classify_get_function(&f.params, Some(&body.statements), None)
                }
                other => Self::classify_get_function(&f.params, None, other.as_expression()),
            },
            Expression::Identifier(id) => self
                .lookup_callable(id.name.as_str())
                .unwrap_or(GateReceiverKind::Unknown),
            Expression::StaticMemberExpression(m) if m.property.name.as_str() == "get" => {
                self.classify_receiver_expr(&m.object)
            }
            Expression::ComputedMemberExpression(m)
                if static_string_of_expr(&m.expression) == Some("get") =>
            {
                self.classify_receiver_expr(&m.object)
            }
            _ => GateReceiverKind::Unknown,
        }
    }

    fn prop_key_name<'k>(key: &'k PropertyKey<'k>) -> Option<&'k str> {
        match key {
            PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
            PropertyKey::StringLiteral(s) => s.value.as_str(),
            other => other.as_expression().and_then(static_string_of_expr),
        }
    }

    fn classify_class_receiver(&self, c: &Class<'_>) -> GateReceiverKind {
        for elem in &c.body.body {
            match elem {
                ClassElement::MethodDefinition(m)
                    if !m.r#static
                        && m.kind == MethodDefinitionKind::Method
                        && Self::prop_key_name(&m.key) == Some("get") =>
                {
                    return Self::classify_get_function(
                        &m.value.params,
                        m.value.body.as_ref().map(|b| b.statements.as_slice()),
                        None,
                    );
                }
                ClassElement::PropertyDefinition(p)
                    if !p.r#static && Self::prop_key_name(&p.key) == Some("get") =>
                {
                    if let Some(v) = &p.value {
                        return self.classify_callable_expr(v);
                    }
                }
                _ => {}
            }
        }
        GateReceiverKind::Unknown
    }

    fn classify_factory_fn(
        &self,
        body_stmts: Option<&[Statement<'_>]>,
        body_expr: Option<&Expression<'_>>,
    ) -> GateReceiverKind {
        let classify_return = |expr: &Expression<'_>| {
            let mut roots = Vec::new();
            self.reference_roots(expr, &mut roots);
            if roots.iter().any(|name| {
                self.scopes
                    .iter()
                    .rev()
                    .find_map(|s| s.declaration_offsets.get(*name))
                    .is_some_and(|offset| self.mutated_declarations.contains(offset))
            }) {
                GateReceiverKind::Ambiguous
            } else {
                self.classify_receiver_expr(expr)
            }
        };
        if let Some(expr) = body_expr {
            return classify_return(expr);
        }
        let Some(stmts) = body_stmts else {
            return GateReceiverKind::Unknown;
        };
        let mut saw: Option<GateReceiverKind> = None;
        for s in stmts {
            if let Statement::ReturnStatement(r) = s {
                if let Some(arg) = &r.argument {
                    let k = classify_return(arg);
                    saw = Some(match saw {
                        None => k,
                        Some(prev) if prev == k => prev,
                        Some(_) => GateReceiverKind::Unknown,
                    });
                }
            }
        }
        saw.unwrap_or(GateReceiverKind::Unknown)
    }

    fn bind_param_passthrough(&mut self, name: &str, param_idx: usize) {
        if let Some(scope) = self.scopes.last_mut() {
            scope
                .param_passthrough_factories
                .insert(name.to_owned(), param_idx);
        }
    }

    fn lookup_param_passthrough(&self, name: &str) -> Option<usize> {
        for scope in self.scopes.iter().rev() {
            if let Some(&idx) = scope.param_passthrough_factories.get(name) {
                return Some(idx);
            }
        }
        None
    }

    fn classify_param_passthrough(
        params: &FormalParameters<'_>,
        body_stmts: Option<&[Statement<'_>]>,
        body_expr: Option<&Expression<'_>>,
    ) -> Option<usize> {
        let mut param_indices: HashMap<&str, usize> = HashMap::new();
        for (i, p) in params.items.iter().enumerate() {
            if let BindingPattern::BindingIdentifier(id) = &p.pattern {
                param_indices.insert(id.name.as_str(), i);
            }
        }
        if param_indices.is_empty() {
            return None;
        }
        if let Some(expr) = body_expr {
            if let Expression::Identifier(id) = unwrap_expr(expr) {
                return param_indices.get(id.name.as_str()).copied();
            }
            return None;
        }
        let stmts = body_stmts?;
        let mut found: Option<usize> = None;
        for s in stmts {
            if let Statement::ReturnStatement(r) = s {
                let arg = r.argument.as_ref()?;
                let Expression::Identifier(id) = unwrap_expr(arg) else {
                    return None;
                };
                let idx = *param_indices.get(id.name.as_str())?;
                match found {
                    None => found = Some(idx),
                    Some(prev) if prev == idx => {}
                    Some(_) => return None,
                }
            }
        }
        found
    }

    fn record_class_static_helpers(&mut self, cls_name: &str, c: &Class<'_>) {
        for elem in &c.body.body {
            if let ClassElement::MethodDefinition(m) = elem {
                if m.r#static && m.kind == MethodDefinitionKind::Method {
                    if let Some(mname) = Self::prop_key_name(&m.key) {
                        let key = format!("{cls_name}.{mname}");
                        let body_stmts = m.value.body.as_ref().map(|b| b.statements.as_slice());
                        if let Some(pi) =
                            Self::classify_param_passthrough(&m.value.params, body_stmts, None)
                        {
                            self.bind_param_passthrough(&key, pi);
                        }
                        let fk = self.classify_factory_fn(body_stmts, None);
                        if fk != GateReceiverKind::Unknown {
                            self.bind_factory(&key, fk);
                        }
                    }
                }
            }
        }
    }

    fn expr_mentions_non_gate_or_ambiguous(&self, expr: &Expression<'_>) -> bool {
        match unwrap_expr(expr) {
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                matches!(
                    self.lookup_receiver(name),
                    Some(GateReceiverKind::ProvenNonGate | GateReceiverKind::Ambiguous)
                ) || matches!(
                    self.lookup_callable(name),
                    Some(GateReceiverKind::ProvenNonGate | GateReceiverKind::Ambiguous)
                ) || matches!(
                    self.lookup_class(name),
                    Some(GateReceiverKind::ProvenNonGate | GateReceiverKind::Ambiguous)
                ) || matches!(
                    self.lookup_factory(name),
                    Some(GateReceiverKind::ProvenNonGate | GateReceiverKind::Ambiguous)
                ) || self.is_container_tainted(name)
                    || self.container_has_non_gate_prop(name)
            }
            Expression::CallExpression(c) => {
                self.expr_mentions_non_gate_or_ambiguous(&c.callee)
                    || c.arguments.iter().any(|a| match a {
                        Argument::SpreadElement(sp) => {
                            self.expr_mentions_non_gate_or_ambiguous(&sp.argument)
                        }
                        other => other
                            .as_expression()
                            .is_some_and(|e| self.expr_mentions_non_gate_or_ambiguous(e)),
                    })
            }
            Expression::NewExpression(n) => {
                self.expr_mentions_non_gate_or_ambiguous(&n.callee)
                    || n.arguments.iter().any(|a| match a {
                        Argument::SpreadElement(sp) => {
                            self.expr_mentions_non_gate_or_ambiguous(&sp.argument)
                        }
                        other => other
                            .as_expression()
                            .is_some_and(|e| self.expr_mentions_non_gate_or_ambiguous(e)),
                    })
            }
            Expression::ObjectExpression(o) => o.properties.iter().any(|pk| match pk {
                ObjectPropertyKind::SpreadProperty(sp) => {
                    self.expr_mentions_non_gate_or_ambiguous(&sp.argument)
                }
                ObjectPropertyKind::ObjectProperty(p) => {
                    self.expr_mentions_non_gate_or_ambiguous(&p.value)
                }
            }),
            Expression::ArrayExpression(a) => a.elements.iter().any(|el| match el {
                ArrayExpressionElement::SpreadElement(sp) => {
                    self.expr_mentions_non_gate_or_ambiguous(&sp.argument)
                }
                ArrayExpressionElement::Elision(_) => false,
                other => other
                    .as_expression()
                    .is_some_and(|e| self.expr_mentions_non_gate_or_ambiguous(e)),
            }),
            Expression::StaticMemberExpression(m) => {
                self.expr_mentions_non_gate_or_ambiguous(&m.object)
            }
            Expression::ComputedMemberExpression(m) => {
                self.expr_mentions_non_gate_or_ambiguous(&m.object)
                    || self.expr_mentions_non_gate_or_ambiguous(&m.expression)
            }
            Expression::ConditionalExpression(c) => {
                self.expr_mentions_non_gate_or_ambiguous(&c.consequent)
                    || self.expr_mentions_non_gate_or_ambiguous(&c.alternate)
            }
            Expression::LogicalExpression(l) => {
                self.expr_mentions_non_gate_or_ambiguous(&l.left)
                    || self.expr_mentions_non_gate_or_ambiguous(&l.right)
            }
            Expression::ArrowFunctionExpression(f) => match &f.body {
                ArrowFunctionBody::FunctionBody(b) => b.statements.iter().any(|s| match s {
                    Statement::ReturnStatement(r) => r
                        .argument
                        .as_ref()
                        .is_some_and(|a| self.expr_mentions_non_gate_or_ambiguous(a)),
                    _ => false,
                }),
                other => other
                    .as_expression()
                    .is_some_and(|e| self.expr_mentions_non_gate_or_ambiguous(e)),
            },
            Expression::FunctionExpression(f) => f.body.as_ref().is_some_and(|b| {
                b.statements.iter().any(|s| match s {
                    Statement::ReturnStatement(r) => r
                        .argument
                        .as_ref()
                        .is_some_and(|a| self.expr_mentions_non_gate_or_ambiguous(a)),
                    _ => false,
                })
            }),
            _ => false,
        }
    }

    fn signed_int_of_expr(expr: &Expression<'_>) -> Option<isize> {
        match unwrap_expr(expr) {
            Expression::NumericLiteral(n) if n.value.is_finite() && n.value.fract() == 0.0 => {
                Some(n.value as isize)
            }
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::UnaryNegation => {
                if let Expression::NumericLiteral(n) = unwrap_expr(&u.argument) {
                    if n.value.is_finite() && n.value.fract() == 0.0 {
                        return Some(-(n.value as isize));
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn classify_array_elem(&self, arr: &ArrayExpression<'_>, idx: isize) -> GateReceiverKind {
        let has_spread = arr
            .elements
            .iter()
            .any(|el| matches!(el, ArrayExpressionElement::SpreadElement(_)));
        if has_spread {
            return GateReceiverKind::Unknown;
        }
        let len = arr.elements.len() as isize;
        let resolved = if idx < 0 { len + idx } else { idx };
        if resolved < 0 || resolved >= len {
            return GateReceiverKind::Unknown;
        }
        arr.elements
            .get(resolved as usize)
            .and_then(|el| el.as_expression())
            .map(|e| self.classify_receiver_expr(e))
            .unwrap_or(GateReceiverKind::Unknown)
    }

    fn classify_receiver_expr(&self, expr: &Expression<'_>) -> GateReceiverKind {
        let kind = self.classify_receiver_expr_inner(expr);
        if kind == GateReceiverKind::Unknown && self.expr_mentions_non_gate_or_ambiguous(expr) {
            return GateReceiverKind::Ambiguous;
        }
        kind
    }

    fn classify_receiver_expr_inner(&self, expr: &Expression<'_>) -> GateReceiverKind {
        match unwrap_expr(expr) {
            Expression::ObjectExpression(o) => {
                let mut current: Option<GateReceiverKind> = None;
                for pk in &o.properties {
                    match pk {
                        ObjectPropertyKind::SpreadProperty(sp) => {
                            let sk = self.classify_receiver_expr(&sp.argument);
                            current = match sk {
                                GateReceiverKind::ProvenNonGate => {
                                    Some(GateReceiverKind::ProvenNonGate)
                                }
                                GateReceiverKind::LocalGate => Some(GateReceiverKind::LocalGate),
                                GateReceiverKind::Ambiguous => Some(GateReceiverKind::Ambiguous),
                                GateReceiverKind::Unknown => match current {
                                    Some(GateReceiverKind::LocalGate)
                                    | Some(GateReceiverKind::Ambiguous) => {
                                        Some(GateReceiverKind::Ambiguous)
                                    }
                                    other => other,
                                },
                            };
                        }
                        ObjectPropertyKind::ObjectProperty(p) => {
                            if Self::prop_key_name(&p.key) == Some("get") {
                                current = Some(self.classify_callable_expr(&p.value));
                            }
                        }
                    }
                }
                current.unwrap_or(GateReceiverKind::Unknown)
            }
            Expression::NewExpression(n) => {
                match unwrap_expr(&n.callee) {
                    Expression::Identifier(id) => {
                        let name = id.name.as_str();
                        if let Some(k) = self.lookup_class(name) {
                            return k;
                        }
                        if matches!(
                            name,
                            "Map" | "WeakMap" | "URLSearchParams" | "Headers" | "FormData"
                        ) {
                            return GateReceiverKind::ProvenNonGate;
                        }
                    }
                    Expression::StaticMemberExpression(m) => {
                        if let Expression::Identifier(ns) = unwrap_expr(&m.object) {
                            if let Some(target) = self.lookup_imported_namespace(ns.name.as_str()) {
                                if let Some(k) = self
                                    .archive_ctx
                                    .and_then(|ctx| ctx.module_exports.get(&target))
                                    .and_then(|e| e.named_classes.get(m.property.name.as_str()))
                                {
                                    return *k;
                                }
                            }
                        }
                    }
                    Expression::CallExpression(c) => {
                        if let Some(outcome) = self.resolve_require_call(c) {
                            return match outcome {
                                ResolveOutcome::Found(target) => self
                                    .archive_ctx
                                    .and_then(|ctx| ctx.module_exports.get(&target))
                                    .map(|e| e.cjs_or_default_class)
                                    .unwrap_or(GateReceiverKind::Unknown),
                                ResolveOutcome::Omitted { .. } => GateReceiverKind::Ambiguous,
                                _ => GateReceiverKind::Unknown,
                            };
                        }
                    }
                    _ => {}
                }
                GateReceiverKind::Unknown
            }
            Expression::CallExpression(c) => {
                if let Some(outcome) = self.resolve_require_call(c) {
                    return match outcome {
                        ResolveOutcome::Found(target) => self
                            .archive_ctx
                            .and_then(|ctx| ctx.module_exports.get(&target))
                            .map(|e| e.cjs_or_default_receiver)
                            .unwrap_or(GateReceiverKind::Unknown),
                        ResolveOutcome::Omitted { .. } => GateReceiverKind::Ambiguous,
                        _ => GateReceiverKind::Unknown,
                    };
                }
                // Immediately-invoked function/arrow expression (IIFE): `(() => cache)()`.
                match unwrap_expr(&c.callee) {
                    Expression::ArrowFunctionExpression(f) => {
                        let (stmts, body_expr) = match &f.body {
                            ArrowFunctionBody::FunctionBody(b) => {
                                (Some(b.statements.as_slice()), None)
                            }
                            other => (None, other.as_expression()),
                        };
                        if let Some(pi) =
                            Self::classify_param_passthrough(&f.params, stmts, body_expr)
                        {
                            return c
                                .arguments
                                .get(pi)
                                .and_then(|a| a.as_expression())
                                .map(|e| self.classify_receiver_expr(e))
                                .unwrap_or(GateReceiverKind::Unknown);
                        }
                        return self.classify_factory_fn(stmts, body_expr);
                    }
                    Expression::FunctionExpression(f) => {
                        let stmts = f.body.as_ref().map(|b| b.statements.as_slice());
                        if let Some(pi) = Self::classify_param_passthrough(&f.params, stmts, None) {
                            return c
                                .arguments
                                .get(pi)
                                .and_then(|a| a.as_expression())
                                .map(|e| self.classify_receiver_expr(e))
                                .unwrap_or(GateReceiverKind::Unknown);
                        }
                        return self.classify_factory_fn(stmts, None);
                    }
                    _ => {}
                }
                if let Some((recv, method)) = static_member_parts(&c.callee) {
                    if matches!(unwrap_expr(recv), Expression::Identifier(id) if id.name.as_str() == "Object")
                    {
                        if method == "assign" {
                            let mut current: Option<GateReceiverKind> = None;
                            for arg in &c.arguments {
                                if let Some(e) = arg.as_expression() {
                                    let ak = self.classify_receiver_expr(e);
                                    current = match ak {
                                        GateReceiverKind::ProvenNonGate => {
                                            Some(GateReceiverKind::ProvenNonGate)
                                        }
                                        GateReceiverKind::LocalGate => {
                                            Some(GateReceiverKind::LocalGate)
                                        }
                                        GateReceiverKind::Ambiguous => {
                                            Some(GateReceiverKind::Ambiguous)
                                        }
                                        GateReceiverKind::Unknown => match current {
                                            Some(GateReceiverKind::LocalGate)
                                            | Some(GateReceiverKind::Ambiguous) => {
                                                Some(GateReceiverKind::Ambiguous)
                                            }
                                            other => other,
                                        },
                                    };
                                }
                            }
                            return current.unwrap_or(GateReceiverKind::Unknown);
                        }
                        if method == "create" {
                            let proto_kind = c
                                .arguments
                                .first()
                                .and_then(|a| a.as_expression())
                                .map(|e| self.classify_receiver_expr(e))
                                .unwrap_or(GateReceiverKind::Unknown);
                            if let Some(props_expr) =
                                c.arguments.get(1).and_then(|a| a.as_expression())
                            {
                                if let Expression::ObjectExpression(po) = unwrap_expr(props_expr) {
                                    for pk in &po.properties {
                                        if let ObjectPropertyKind::ObjectProperty(p) = pk {
                                            if Self::prop_key_name(&p.key) == Some("get") {
                                                if let Expression::ObjectExpression(desc) =
                                                    unwrap_expr(&p.value)
                                                {
                                                    for dpk in &desc.properties {
                                                        if let ObjectPropertyKind::ObjectProperty(
                                                            dp,
                                                        ) = dpk
                                                        {
                                                            if Self::prop_key_name(&dp.key)
                                                                == Some("value")
                                                            {
                                                                return self
                                                                    .classify_callable_expr(
                                                                        &dp.value,
                                                                    );
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            return proto_kind;
                        }
                    }
                    if matches!(unwrap_expr(recv), Expression::Identifier(id) if id.name.as_str() == "Reflect")
                        && method == "get"
                    {
                        if let (Some(target), Some(prop)) = (
                            c.arguments.first().and_then(|a| a.as_expression()),
                            c.arguments
                                .get(1)
                                .and_then(|a| a.as_expression())
                                .and_then(static_prop_key_of_expr),
                        ) {
                            return self.classify_member_receiver(target, &prop);
                        }
                    }
                    if method == "at" {
                        if let Some(idx) = c
                            .arguments
                            .first()
                            .and_then(|a| a.as_expression())
                            .and_then(Self::signed_int_of_expr)
                        {
                            if let Expression::ArrayExpression(arr) = unwrap_expr(recv) {
                                return self.classify_array_elem(arr, idx);
                            }
                            if idx >= 0 {
                                return self.classify_member_receiver(recv, &idx.to_string());
                            }
                        }
                    }
                    if let Expression::Identifier(ns) = unwrap_expr(recv) {
                        let recv_name = ns.name.as_str();
                        let member_key = format!("{recv_name}.{method}");
                        if let Some(pi) = self.lookup_param_passthrough(&member_key) {
                            return c
                                .arguments
                                .get(pi)
                                .and_then(|a| a.as_expression())
                                .map(|e| self.classify_receiver_expr(e))
                                .unwrap_or(GateReceiverKind::Unknown);
                        }
                        if let Some(k) = self.lookup_factory(&member_key) {
                            return k;
                        }
                        if let Some(target) = self.lookup_imported_namespace(recv_name) {
                            if let Some(k) = self
                                .archive_ctx
                                .and_then(|ctx| ctx.module_exports.get(&target))
                                .and_then(|e| e.named_factories.get(method))
                            {
                                return *k;
                            }
                        }
                    }
                }
                if let Expression::Identifier(id) = unwrap_expr(&c.callee) {
                    let name = id.name.as_str();
                    if let Some(pi) = self.lookup_param_passthrough(name) {
                        return c
                            .arguments
                            .get(pi)
                            .and_then(|a| a.as_expression())
                            .map(|e| self.classify_receiver_expr(e))
                            .unwrap_or(GateReceiverKind::Unknown);
                    }
                    if let Some(k) = self.lookup_factory(name) {
                        return k;
                    }
                }
                GateReceiverKind::Unknown
            }
            Expression::StaticMemberExpression(m) => {
                self.classify_member_receiver(&m.object, m.property.name.as_str())
            }
            Expression::ComputedMemberExpression(m) => static_prop_key_of_expr(&m.expression)
                .map(|p| self.classify_member_receiver(&m.object, &p))
                .unwrap_or(GateReceiverKind::Unknown),
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                if let Some(k) = self.lookup_receiver(name) {
                    return k;
                }
                if name == "Reflect" {
                    return GateReceiverKind::ProvenNonGate;
                }
                GateReceiverKind::Unknown
            }
            Expression::ClassExpression(c) => self.classify_class_receiver(c),
            _ => GateReceiverKind::Unknown,
        }
    }

    fn classify_member_receiver(&self, object: &Expression<'_>, prop: &str) -> GateReceiverKind {
        match unwrap_expr(object) {
            Expression::ObjectExpression(o) => {
                let mut found: Option<GateReceiverKind> = None;
                for pk in &o.properties {
                    match pk {
                        ObjectPropertyKind::ObjectProperty(p) => {
                            if Self::prop_key_name(&p.key) == Some(prop) {
                                if p.kind == PropertyKind::Get {
                                    if let Expression::FunctionExpression(f) = unwrap_expr(&p.value)
                                    {
                                        found = Some(self.classify_factory_fn(
                                            f.body.as_ref().map(|b| b.statements.as_slice()),
                                            None,
                                        ));
                                    }
                                } else {
                                    found = Some(self.classify_receiver_expr(&p.value));
                                }
                            }
                        }
                        ObjectPropertyKind::SpreadProperty(sp) => {
                            let sk = self.classify_member_receiver(&sp.argument, prop);
                            if sk != GateReceiverKind::Unknown {
                                found = Some(sk);
                            }
                        }
                    }
                }
                if let Some(k) = found {
                    return k;
                }
            }
            Expression::ArrayExpression(arr) => {
                if let Ok(idx) = prop.parse::<isize>() {
                    return self.classify_array_elem(arr, idx);
                }
            }
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                if let Some(target) = self.lookup_imported_namespace(name) {
                    if let Some(exp) = self
                        .archive_ctx
                        .and_then(|ctx| ctx.module_exports.get(&target))
                    {
                        if let Some(&k) = exp.named_receivers.get(prop) {
                            return k;
                        }
                        if prop == "default" {
                            return exp.cjs_or_default_receiver;
                        }
                    }
                }
                if let Some(k) = self.lookup_obj_prop_receiver(name, prop) {
                    return k;
                }
            }
            Expression::CallExpression(c) => {
                if let Some(outcome) = self.resolve_require_call(c) {
                    return match outcome {
                        ResolveOutcome::Found(target) => self
                            .archive_ctx
                            .and_then(|ctx| ctx.module_exports.get(&target))
                            .and_then(|e| {
                                e.named_receivers.get(prop).copied().or_else(|| {
                                    (prop == "default").then_some(e.cjs_or_default_receiver)
                                })
                            })
                            .unwrap_or(GateReceiverKind::Unknown),
                        ResolveOutcome::Omitted { .. } => GateReceiverKind::Ambiguous,
                        _ => GateReceiverKind::Unknown,
                    };
                }
            }
            _ => {}
        }
        GateReceiverKind::Unknown
    }

    fn classify_gate_callee(&self, callee: &Expression<'_>) -> GateReceiverKind {
        match unwrap_expr(callee) {
            Expression::Identifier(id) if id.name.as_str() == "get" => self
                .lookup_callable("get")
                .unwrap_or(GateReceiverKind::Unknown),
            Expression::StaticMemberExpression(m) if m.property.name.as_str() == "get" => {
                self.classify_receiver_expr(&m.object)
            }
            Expression::ComputedMemberExpression(m)
                if static_string_of_expr(&m.expression) == Some("get") =>
            {
                self.classify_receiver_expr(&m.object)
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) if m.property.name.as_str() == "get" => {
                    self.classify_receiver_expr(&m.object)
                }
                ChainElement::ComputedMemberExpression(m)
                    if static_string_of_expr(&m.expression) == Some("get") =>
                {
                    self.classify_receiver_expr(&m.object)
                }
                _ => GateReceiverKind::Unknown,
            },
            _ => GateReceiverKind::Unknown,
        }
    }

    fn hoist_stmts(&mut self, stmts: &[Statement<'_>]) {
        for stmt in stmts {
            match stmt {
                Statement::ImportDeclaration(imp) => {
                    self.bind_import_decl(imp);
                }
                Statement::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        let name = id.name.as_str();
                        let body_stmts = f.body.as_ref().map(|b| b.statements.as_slice());
                        let ck = Self::classify_get_function(&f.params, body_stmts, None);
                        self.bind_callable(name, ck);
                        if let Some(pi) =
                            Self::classify_param_passthrough(&f.params, body_stmts, None)
                        {
                            self.bind_param_passthrough(name, pi);
                        }
                        let fk = self.classify_factory_fn(body_stmts, None);
                        if fk != GateReceiverKind::Unknown {
                            self.bind_factory(name, fk);
                        }
                    }
                }
                Statement::ClassDeclaration(c) => {
                    if let Some(id) = &c.id {
                        let name = id.name.as_str();
                        let ck = self.classify_class_receiver(c);
                        self.bind_class(name, ck);
                        self.record_class_static_helpers(name, c);
                    }
                }
                _ => {}
            }
        }
    }

    fn bind_import_decl(&mut self, imp: &ImportDeclaration<'_>) {
        let Some(ctx) = self.archive_ctx else {
            return;
        };
        let Some(spec_str) = imp.source.value.as_str() else {
            return;
        };
        let Some(specs) = &imp.specifiers else {
            return;
        };
        if matches!(spec_str, "module" | "node:module") {
            for sp in specs {
                if let ImportDeclarationSpecifier::ImportSpecifier(s) = sp {
                    if s.imported.name().as_str() == "createRequire" {
                        if let Some(scope) = self.scopes.last_mut() {
                            scope
                                .create_require_fns
                                .insert(s.local.name.as_str().to_owned());
                        }
                    }
                }
            }
            return;
        }
        let outcome = ctx
            .index
            .resolve_specifier(&ctx.current_dir, spec_str, true);
        match outcome {
            ResolveOutcome::Found(target) => {
                self.note_imported_target(&target);
                let exp_opt = ctx.module_exports.get(&target);
                for sp in specs {
                    match sp {
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(d) => {
                            let local = d.local.name.as_str();
                            self.bind_imported_namespace(local, &target);
                            if let Some(exp) = exp_opt {
                                if exp.cjs_or_default_receiver != GateReceiverKind::Unknown {
                                    self.bind_receiver(local, exp.cjs_or_default_receiver);
                                }
                                if exp.cjs_or_default_callable != GateReceiverKind::Unknown {
                                    self.bind_callable(local, exp.cjs_or_default_callable);
                                }
                                if exp.cjs_or_default_class != GateReceiverKind::Unknown {
                                    self.bind_class(local, exp.cjs_or_default_class);
                                }
                                if exp.cjs_or_default_factory != GateReceiverKind::Unknown {
                                    self.bind_factory(local, exp.cjs_or_default_factory);
                                }
                            }
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                            let local = ns.local.name.as_str();
                            self.bind_imported_namespace(local, &target);
                            if let Some(exp) = exp_opt {
                                if exp.cjs_or_default_receiver != GateReceiverKind::Unknown {
                                    self.bind_receiver(local, exp.cjs_or_default_receiver);
                                }
                            }
                        }
                        ImportDeclarationSpecifier::ImportSpecifier(s) => {
                            let imported = s.imported.name().as_str();
                            let local = s.local.name.as_str();
                            if let Some(exp) = exp_opt {
                                if imported == "default" {
                                    self.bind_imported_namespace(local, &target);
                                    if exp.cjs_or_default_receiver != GateReceiverKind::Unknown {
                                        self.bind_receiver(local, exp.cjs_or_default_receiver);
                                    }
                                    if exp.cjs_or_default_callable != GateReceiverKind::Unknown {
                                        self.bind_callable(local, exp.cjs_or_default_callable);
                                    }
                                    if exp.cjs_or_default_class != GateReceiverKind::Unknown {
                                        self.bind_class(local, exp.cjs_or_default_class);
                                    }
                                    if exp.cjs_or_default_factory != GateReceiverKind::Unknown {
                                        self.bind_factory(local, exp.cjs_or_default_factory);
                                    }
                                } else {
                                    if let Some(&rk) = exp.named_receivers.get(imported) {
                                        self.bind_receiver(local, rk);
                                    }
                                    if let Some(&ck) = exp.named_callables.get(imported) {
                                        self.bind_callable(local, ck);
                                    } else if imported == "get"
                                        && exp.cjs_or_default_receiver != GateReceiverKind::Unknown
                                    {
                                        self.bind_callable(local, exp.cjs_or_default_receiver);
                                    }
                                    if let Some(&clk) = exp.named_classes.get(imported) {
                                        self.bind_class(local, clk);
                                    }
                                    if let Some(&fk) = exp.named_factories.get(imported) {
                                        self.bind_factory(local, fk);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            ResolveOutcome::Omitted { .. } => {
                for sp in specs {
                    let local = match sp {
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(d) => {
                            d.local.name.as_str()
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(ns) => {
                            ns.local.name.as_str()
                        }
                        ImportDeclarationSpecifier::ImportSpecifier(s) => s.local.name.as_str(),
                    };
                    self.bind_receiver(local, GateReceiverKind::Ambiguous);
                    self.bind_callable(local, GateReceiverKind::Ambiguous);
                }
            }
            _ => {}
        }
    }

    fn exact_enable_i18n_span(expr: &Expression<'_>) -> Option<(usize, usize)> {
        let e = unwrap_expr(expr);
        match e {
            Expression::StringLiteral(s) if s.value.as_str() == Some("enable_i18n") => {
                Some((s.span.start as usize, s.span.end as usize))
            }
            Expression::TemplateLiteral(t)
                if t.expressions.is_empty()
                    && t.quasis.len() == 1
                    && t.quasis[0].value.cooked.as_ref().and_then(|c| c.as_str())
                        == Some("enable_i18n") =>
            {
                Some((t.span.start as usize, t.span.end as usize))
            }
            _ => None,
        }
    }

    fn is_exact_get_callee(callee: &Expression<'_>) -> bool {
        let e = unwrap_expr(callee);
        match e {
            Expression::Identifier(id) => id.name.as_str() == "get",
            Expression::StaticMemberExpression(m) => m.property.name.as_str() == "get",
            Expression::ComputedMemberExpression(m) => {
                static_string_of_expr(&m.expression) == Some("get")
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => m.property.name.as_str() == "get",
                ChainElement::ComputedMemberExpression(m) => {
                    static_string_of_expr(&m.expression) == Some("get")
                }
                _ => false,
            },
            _ => false,
        }
    }

    fn parse_bool_fallback(
        &self,
        expr: &Expression<'_>,
    ) -> Option<((usize, usize), Option<&'static str>)> {
        let e = unwrap_expr(expr);
        match e {
            Expression::BooleanLiteral(b) => {
                let span = (b.span.start as usize, b.span.end as usize);
                Some((span, if b.value { None } else { Some("true") }))
            }
            Expression::UnaryExpression(u) if u.operator == UnaryOperator::LogicalNot => {
                if let Expression::NumericLiteral(n) = unwrap_expr(&u.argument) {
                    // Replace ONLY the inner numeric literal (`1` -> `0`), NEVER the enclosing
                    // unary expression span, so side-effecting sequences like `!(touch(), 1)`
                    // become `!(touch(), 0)` and preserve `touch()` while flipping `!1` -> `!0`!
                    let span = (n.span.start as usize, n.span.end as usize);
                    let raw = self.source.get(span.0..span.1);
                    if n.value == 1.0 && raw == Some("1") {
                        return Some((span, Some("0")));
                    }
                    if n.value == 0.0 && raw == Some("0") {
                        return Some((span, None));
                    }
                }
                None
            }
            _ => None,
        }
    }

    fn collect_bindings(&mut self, program: &Program<'_>) {
        self.collect_pass = true;
        self.hoist_stmts(&program.body);
        for stmt in &program.body {
            self.scan_stmt(stmt);
        }
    }

    fn collect_module_exports(&mut self, program: &Program<'_>) {
        self.collect_bindings(program);
        // A factory can be published before its captured receiver is rebound. Replay export
        // inference with the complete mutation summary before a dependent module uses it.
        if !self.mutated_declarations.is_empty() && self.exported != ModuleGateExports::default() {
            self.scopes = vec![GateScope::default()];
            self.exported = ModuleGateExports::default();
            self.collect_bindings(program);
        }
    }

    fn scan_program(&mut self, program: &Program<'_>) {
        self.collect_bindings(program);

        // Pass 2: scan for `enable_i18n` gate sites with full call-site parameter classifications.
        self.collect_pass = false;
        self.scopes = vec![GateScope::default()];
        for dir in &program.directives {
            if dir.expression.value.as_str() == Some("enable_i18n") {
                self.all_key_spans.insert((
                    dir.expression.span.start as usize,
                    dir.expression.span.end as usize,
                ));
            }
        }
        self.hoist_stmts(&program.body);
        for stmt in &program.body {
            self.scan_stmt(stmt);
        }
    }

    fn scan_stmt(&mut self, stmt: &Statement<'_>) {
        let is_loop = matches!(
            stmt,
            Statement::WhileStatement(_)
                | Statement::DoWhileStatement(_)
                | Statement::ForStatement(_)
                | Statement::ForInStatement(_)
                | Statement::ForOfStatement(_)
        );
        if is_loop {
            self.loop_ends.push(oxc_span::GetSpan::span(stmt).end);
        }
        let conditional = matches!(
            stmt,
            Statement::IfStatement(_)
                | Statement::SwitchStatement(_)
                | Statement::WhileStatement(_)
                | Statement::DoWhileStatement(_)
                | Statement::ForStatement(_)
                | Statement::ForInStatement(_)
                | Statement::ForOfStatement(_)
                | Statement::TryStatement(_)
        );
        self.conditional_write_depth += usize::from(conditional);
        match stmt {
            Statement::BlockStatement(b) => {
                self.push_scope();
                self.hoist_stmts(&b.body);
                for s in &b.body {
                    self.scan_stmt(s);
                }
                self.pop_scope();
            }
            Statement::ExpressionStatement(e) => self.scan_expr(&e.expression),
            Statement::ReturnStatement(r) => {
                if let Some(a) = &r.argument {
                    self.scan_expr(a);
                }
            }
            Statement::ThrowStatement(t) => self.scan_expr(&t.argument),
            Statement::IfStatement(i) => {
                self.scan_expr(&i.test);
                self.scan_stmt(&i.consequent);
                if let Some(a) = &i.alternate {
                    self.scan_stmt(a);
                }
            }
            Statement::SwitchStatement(sw) => {
                self.scan_expr(&sw.discriminant);
                self.push_scope();
                for c in &sw.cases {
                    if let Some(t) = &c.test {
                        self.scan_expr(t);
                    }
                    self.hoist_stmts(&c.consequent);
                    for s in &c.consequent {
                        self.scan_stmt(s);
                    }
                }
                self.pop_scope();
            }
            Statement::WhileStatement(w) => {
                self.scan_expr(&w.test);
                self.scan_stmt(&w.body);
            }
            Statement::DoWhileStatement(dw) => {
                self.scan_stmt(&dw.body);
                self.scan_expr(&dw.test);
            }
            Statement::ForStatement(f) => {
                self.push_scope();
                if let Some(init) = &f.init {
                    match init {
                        ForStatementInit::VariableDeclaration(vd) => self.scan_var_decl(vd),
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.scan_expr(e);
                            }
                        }
                    }
                }
                if let Some(t) = &f.test {
                    self.scan_expr(t);
                }
                if let Some(u) = &f.update {
                    self.scan_expr(u);
                }
                self.scan_stmt(&f.body);
                self.pop_scope();
            }
            Statement::ForInStatement(fi) => {
                self.push_scope();
                self.scan_for_left(&fi.left);
                self.scan_expr(&fi.right);
                self.scan_stmt(&fi.body);
                self.pop_scope();
            }
            Statement::ForOfStatement(fo) => {
                self.push_scope();
                self.scan_for_left(&fo.left);
                self.scan_expr(&fo.right);
                match &fo.left {
                    ForStatementLeft::VariableDeclaration(vd) => {
                        for decl in &vd.declarations {
                            self.link_binding_references(&decl.id, &fo.right);
                        }
                    }
                    left => {
                        if let Some(target) = left.as_assignment_target() {
                            self.link_destructured_target(target, &fo.right);
                        }
                    }
                }
                self.scan_stmt(&fo.body);
                self.pop_scope();
            }
            Statement::LabeledStatement(l) => self.scan_stmt(&l.body),
            Statement::WithStatement(w) => {
                self.scan_expr(&w.object);
                self.scan_stmt(&w.body);
            }
            Statement::TryStatement(t) => {
                self.push_scope();
                self.hoist_stmts(&t.block.body);
                for s in &t.block.body {
                    self.scan_stmt(s);
                }
                self.pop_scope();
                if let Some(h) = &t.handler {
                    self.push_scope();
                    if let Some(p) = &h.param {
                        self.scan_binding_pattern(&p.pattern);
                    }
                    self.hoist_stmts(&h.body.body);
                    for s in &h.body.body {
                        self.scan_stmt(s);
                    }
                    self.pop_scope();
                }
                if let Some(fin) = &t.finalizer {
                    self.push_scope();
                    self.hoist_stmts(&fin.body);
                    for s in &fin.body {
                        self.scan_stmt(s);
                    }
                    self.pop_scope();
                }
            }
            Statement::VariableDeclaration(vd) => self.scan_var_decl(vd),
            Statement::FunctionDeclaration(f) => {
                let fn_name = f.id.as_ref().map(|id| id.name.as_str());
                self.scan_function_named(f, fn_name);
            }
            Statement::ClassDeclaration(c) => {
                let cls_name = c.id.as_ref().map(|id| id.name.as_str());
                if let Some(name) = cls_name {
                    let ck = self.classify_class_receiver(c);
                    self.bind_class(name, ck);
                }
                self.scan_class_named(c, cls_name);
            }
            Statement::ExportDefaultDeclaration(exp) => match &exp.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        self.escaped_fns.insert(id.name.as_str().to_owned());
                    }
                    if self.collect_pass {
                        self.exported.cjs_or_default_callable = Self::classify_get_function(
                            &f.params,
                            f.body.as_ref().map(|b| b.statements.as_slice()),
                            None,
                        );
                        self.exported.cjs_or_default_factory = self.classify_factory_fn(
                            f.body.as_ref().map(|b| b.statements.as_slice()),
                            None,
                        );
                    }
                    self.scan_function(f);
                }
                ExportDefaultDeclarationKind::ClassDeclaration(c) => {
                    if self.collect_pass {
                        self.exported.cjs_or_default_class = self.classify_class_receiver(c);
                    }
                    self.scan_class(c);
                }
                other => {
                    if let Some(e) = other.as_expression() {
                        if self.collect_pass {
                            let mut next = self.exported.clone();
                            self.record_export_value_into(e, &mut next);
                            self.exported = next;
                        }
                        self.scan_expr(e);
                    }
                }
            },
            Statement::ExportDeclaration(exp) => match &exp.declaration {
                Declaration::VariableDeclaration(vd) => {
                    self.scan_var_decl(vd);
                    if self.collect_pass {
                        for d in &vd.declarations {
                            if let BindingPattern::BindingIdentifier(id) = &d.id {
                                let name = id.name.as_str();
                                self.escaped_fns.insert(name.to_owned());
                                self.escaped_objs.insert(name.to_owned());
                                if let Some(init) = &d.init {
                                    self.record_named_export_expr(name, init);
                                }
                            }
                        }
                    }
                }
                Declaration::FunctionDeclaration(f) => {
                    if let Some(id) = &f.id {
                        let name = id.name.as_str();
                        self.escaped_fns.insert(name.to_owned());
                        let ck = Self::classify_get_function(
                            &f.params,
                            f.body.as_ref().map(|b| b.statements.as_slice()),
                            None,
                        );
                        self.bind_callable(name, ck);
                        let fk = self.classify_factory_fn(
                            f.body.as_ref().map(|b| b.statements.as_slice()),
                            None,
                        );
                        if fk != GateReceiverKind::Unknown {
                            self.bind_factory(name, fk);
                        }
                        if self.collect_pass {
                            if ck != GateReceiverKind::Unknown {
                                self.exported.named_callables.insert(name.to_owned(), ck);
                                if name == "get" {
                                    self.exported.cjs_or_default_receiver = ck;
                                }
                            }
                            if fk != GateReceiverKind::Unknown {
                                self.exported.named_factories.insert(name.to_owned(), fk);
                            }
                        }
                    }
                    self.scan_function(f);
                }
                Declaration::ClassDeclaration(c) => {
                    if let Some(id) = &c.id {
                        let name = id.name.as_str();
                        let ck = self.classify_class_receiver(c);
                        self.bind_class(name, ck);
                        if self.collect_pass && ck != GateReceiverKind::Unknown {
                            self.exported.named_classes.insert(name.to_owned(), ck);
                        }
                    }
                    self.scan_class(c);
                }
                _ => {}
            },
            Statement::ExportNamedDeclaration(exp) => {
                if self.collect_pass {
                    for sp in &exp.specifiers {
                        let local = sp.local.name().as_str();
                        let exported = sp.exported.name().as_str();
                        self.escaped_fns.insert(local.to_owned());
                        self.escaped_objs.insert(local.to_owned());
                        if exported == "default" {
                            if let Some(k) = self.lookup_receiver(local) {
                                self.exported.cjs_or_default_receiver = k;
                            }
                            if let Some(k) = self.lookup_callable(local) {
                                self.exported.cjs_or_default_callable = k;
                            }
                            if let Some(k) = self.lookup_class(local) {
                                self.exported.cjs_or_default_class = k;
                            }
                            if let Some(k) = self.lookup_factory(local) {
                                self.exported.cjs_or_default_factory = k;
                            }
                        } else {
                            if let Some(k) = self.lookup_receiver(local) {
                                if k != GateReceiverKind::Unknown {
                                    self.exported.named_receivers.insert(exported.to_owned(), k);
                                }
                            }
                            if let Some(k) = self.lookup_callable(local) {
                                if k != GateReceiverKind::Unknown {
                                    self.exported.named_callables.insert(exported.to_owned(), k);
                                    if exported == "get" {
                                        self.exported.cjs_or_default_receiver = k;
                                    }
                                }
                            }
                            if let Some(k) = self.lookup_class(local) {
                                if k != GateReceiverKind::Unknown {
                                    self.exported.named_classes.insert(exported.to_owned(), k);
                                }
                            }
                            if let Some(k) = self.lookup_factory(local) {
                                if k != GateReceiverKind::Unknown {
                                    self.exported.named_factories.insert(exported.to_owned(), k);
                                }
                            }
                        }
                    }
                }
            }
            Statement::ExportFromDeclaration(exp) => {
                if self.collect_pass {
                    if let (Some(ctx), Some(spec)) = (self.archive_ctx, exp.source.value.as_str()) {
                        if let ResolveOutcome::Found(target) =
                            ctx.index.resolve_specifier(&ctx.current_dir, spec, true)
                        {
                            self.note_imported_target(&target);
                            if let Some(src_exp) = ctx.module_exports.get(&target) {
                                for sp in &exp.specifiers {
                                    let local = sp.local.name().as_str();
                                    let exported = sp.exported.name().as_str();
                                    let rk = if local == "default" {
                                        src_exp.cjs_or_default_receiver
                                    } else {
                                        src_exp
                                            .named_receivers
                                            .get(local)
                                            .copied()
                                            .unwrap_or(GateReceiverKind::Unknown)
                                    };
                                    let ck = if local == "default" {
                                        src_exp.cjs_or_default_callable
                                    } else {
                                        src_exp
                                            .named_callables
                                            .get(local)
                                            .copied()
                                            .unwrap_or(GateReceiverKind::Unknown)
                                    };
                                    let clk = if local == "default" {
                                        src_exp.cjs_or_default_class
                                    } else {
                                        src_exp
                                            .named_classes
                                            .get(local)
                                            .copied()
                                            .unwrap_or(GateReceiverKind::Unknown)
                                    };
                                    let fk = if local == "default" {
                                        src_exp.cjs_or_default_factory
                                    } else {
                                        src_exp
                                            .named_factories
                                            .get(local)
                                            .copied()
                                            .unwrap_or(GateReceiverKind::Unknown)
                                    };
                                    if exported == "default" {
                                        if rk != GateReceiverKind::Unknown {
                                            self.exported.cjs_or_default_receiver = rk;
                                        }
                                        if ck != GateReceiverKind::Unknown {
                                            self.exported.cjs_or_default_callable = ck;
                                        }
                                        if clk != GateReceiverKind::Unknown {
                                            self.exported.cjs_or_default_class = clk;
                                        }
                                        if fk != GateReceiverKind::Unknown {
                                            self.exported.cjs_or_default_factory = fk;
                                        }
                                    } else {
                                        if rk != GateReceiverKind::Unknown {
                                            self.exported
                                                .named_receivers
                                                .insert(exported.to_owned(), rk);
                                        }
                                        if ck != GateReceiverKind::Unknown {
                                            self.exported
                                                .named_callables
                                                .insert(exported.to_owned(), ck);
                                            if exported == "get" {
                                                self.exported.cjs_or_default_receiver = ck;
                                            }
                                        }
                                        if clk != GateReceiverKind::Unknown {
                                            self.exported
                                                .named_classes
                                                .insert(exported.to_owned(), clk);
                                        }
                                        if fk != GateReceiverKind::Unknown {
                                            self.exported
                                                .named_factories
                                                .insert(exported.to_owned(), fk);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Statement::ExportAllDeclaration(exp) if self.collect_pass => {
                if let (Some(ctx), Some(spec)) = (self.archive_ctx, exp.source.value.as_str()) {
                    if let ResolveOutcome::Found(target) =
                        ctx.index.resolve_specifier(&ctx.current_dir, spec, true)
                    {
                        self.note_imported_target(&target);
                        if let Some(src_exp) = ctx.module_exports.get(&target) {
                            if let Some(alias) = &exp.exported {
                                let name = alias.name().as_str();
                                if src_exp.cjs_or_default_receiver != GateReceiverKind::Unknown {
                                    self.exported
                                        .named_receivers
                                        .insert(name.to_owned(), src_exp.cjs_or_default_receiver);
                                }
                            } else {
                                for (k, &v) in &src_exp.named_receivers {
                                    self.exported.named_receivers.insert(k.clone(), v);
                                }
                                for (k, &v) in &src_exp.named_callables {
                                    self.exported.named_callables.insert(k.clone(), v);
                                }
                                for (k, &v) in &src_exp.named_classes {
                                    self.exported.named_classes.insert(k.clone(), v);
                                }
                                for (k, &v) in &src_exp.named_factories {
                                    self.exported.named_factories.insert(k.clone(), v);
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        self.conditional_write_depth -= usize::from(conditional);
        if is_loop {
            self.loop_ends.pop();
        }
    }

    fn scan_for_left(&mut self, left: &ForStatementLeft<'_>) {
        match left {
            ForStatementLeft::VariableDeclaration(vd) => self.scan_var_decl(vd),
            other => {
                if let Some(t) = other.as_assignment_target() {
                    self.scan_assignment_target(t);
                }
            }
        }
    }

    fn scan_object_expr_named(&mut self, o: &ObjectExpression<'_>, obj_name: &str) {
        for pk in &o.properties {
            match pk {
                ObjectPropertyKind::SpreadProperty(sp) => self.scan_expr(&sp.argument),
                ObjectPropertyKind::ObjectProperty(p) => {
                    if let Some(e) = p.key.as_expression() {
                        self.scan_expr(e);
                    }
                    if let Some(prop_name) = Self::prop_key_name(&p.key) {
                        self.note_stored_reference(&p.value);
                        let method_key = format!("{obj_name}.{prop_name}");
                        let rk = if p.kind == PropertyKind::Get {
                            if let Expression::FunctionExpression(f) = unwrap_expr(&p.value) {
                                self.classify_factory_fn(
                                    f.body.as_ref().map(|b| b.statements.as_slice()),
                                    None,
                                )
                            } else {
                                GateReceiverKind::Unknown
                            }
                        } else {
                            self.classify_receiver_expr(&p.value)
                        };
                        if rk != GateReceiverKind::Unknown {
                            self.bind_obj_prop_receiver(obj_name, prop_name, rk);
                        }
                        let ck = self.classify_callable_expr(&p.value);
                        if ck != GateReceiverKind::Unknown {
                            self.bind_obj_prop_callable(obj_name, prop_name, ck);
                        }
                        match unwrap_expr(&p.value) {
                            Expression::FunctionExpression(f) => {
                                let stmts = f.body.as_ref().map(|b| b.statements.as_slice());
                                if p.kind != PropertyKind::Get {
                                    if let Some(pi) =
                                        Self::classify_param_passthrough(&f.params, stmts, None)
                                    {
                                        self.bind_param_passthrough(&method_key, pi);
                                    }
                                    let fk = self.classify_factory_fn(stmts, None);
                                    if fk != GateReceiverKind::Unknown {
                                        self.bind_factory(&method_key, fk);
                                    }
                                }
                                self.scan_function_named(f, Some(&method_key));
                            }
                            Expression::ArrowFunctionExpression(f) => {
                                let (stmts, body_expr) = match &f.body {
                                    ArrowFunctionBody::FunctionBody(b) => {
                                        (Some(b.statements.as_slice()), None)
                                    }
                                    other => (None, other.as_expression()),
                                };
                                if let Some(pi) =
                                    Self::classify_param_passthrough(&f.params, stmts, body_expr)
                                {
                                    self.bind_param_passthrough(&method_key, pi);
                                }
                                let fk = self.classify_factory_fn(stmts, body_expr);
                                if fk != GateReceiverKind::Unknown {
                                    self.bind_factory(&method_key, fk);
                                }
                                self.scan_arrow_named(f, Some(&method_key));
                            }
                            _ => self.scan_expr(&p.value),
                        }
                    } else {
                        self.scan_expr(&p.value);
                    }
                }
            }
        }
    }

    fn scan_var_decl(&mut self, vd: &VariableDeclaration<'_>) {
        for d in &vd.declarations {
            self.record_declaration(&d.id, d.span.start);
            self.scan_binding_pattern(&d.id);
            if let Some(init) = &d.init {
                if let BindingPattern::BindingIdentifier(id) = &d.id {
                    let name = id.name.as_str();
                    self.link_stored_references(name, init);
                    match unwrap_expr(init) {
                        Expression::FunctionExpression(f) => {
                            self.scan_function_named(f, Some(name));
                        }
                        Expression::ArrowFunctionExpression(f) => {
                            self.scan_arrow_named(f, Some(name));
                        }
                        Expression::ObjectExpression(o) => {
                            self.scan_object_expr_named(o, name);
                        }
                        Expression::ClassExpression(c) => {
                            self.scan_class_named(c, Some(name));
                        }
                        Expression::NewExpression(n) => {
                            if let Expression::Identifier(cls_id) = unwrap_expr(&n.callee) {
                                self.bind_instance_class(name, cls_id.name.as_str());
                            }
                            self.scan_expr(init);
                        }
                        Expression::StaticMemberExpression(m)
                            if matches!(unwrap_expr(&m.object), Expression::Identifier(_)) =>
                        {
                            if let Expression::Identifier(obj_id) = unwrap_expr(&m.object) {
                                let obj_canon = self.resolve_fn_alias(obj_id.name.as_str());
                                self.bind_fn_alias(
                                    name,
                                    &format!("{obj_canon}.{}", m.property.name.as_str()),
                                );
                            }
                        }
                        Expression::ComputedMemberExpression(m)
                            if matches!(unwrap_expr(&m.object), Expression::Identifier(_))
                                && static_string_of_expr(&m.expression).is_some() =>
                        {
                            if let (Expression::Identifier(obj_id), Some(prop_name)) =
                                (unwrap_expr(&m.object), static_string_of_expr(&m.expression))
                            {
                                let obj_canon = self.resolve_fn_alias(obj_id.name.as_str());
                                self.bind_fn_alias(name, &format!("{obj_canon}.{prop_name}"));
                            }
                            self.scan_expr(&m.expression);
                        }
                        Expression::Identifier(src_id) => {
                            let src = src_id.name.as_str();
                            let canonical = self.resolve_fn_alias(src);
                            self.bind_fn_alias(name, &canonical);
                            if let Some(ns) = self.lookup_imported_namespace(src) {
                                self.bind_imported_namespace(name, &ns);
                            }
                            if let Some(cls) = self.lookup_instance_class(src) {
                                self.bind_instance_class(name, &cls);
                            }
                            if self.is_create_require_fn(src) {
                                if let Some(scope) = self.scopes.last_mut() {
                                    scope.create_require_fns.insert(name.to_owned());
                                }
                            }
                            if let Some(dir) = self.lookup_custom_require_dir(src) {
                                if let Some(scope) = self.scopes.last_mut() {
                                    scope.custom_requires.insert(name.to_owned(), dir);
                                }
                            }
                        }
                        Expression::CallExpression(c) => {
                            // Track `const req = createRequire(base)` and `const m = require(...)`.
                            let is_create_req = match unwrap_expr(&c.callee) {
                                Expression::Identifier(fn_id) => {
                                    self.is_create_require_fn(fn_id.name.as_str())
                                }
                                Expression::StaticMemberExpression(m)
                                    if m.property.name.as_str() == "createRequire" =>
                                {
                                    if let Expression::CallExpression(inner) =
                                        unwrap_expr(&m.object)
                                    {
                                        matches!(
                                            self.resolve_require_call(inner),
                                            Some(ResolveOutcome::NodeBuiltin(ref b))
                                                if b == "module" || b == "node:module"
                                        )
                                    } else {
                                        false
                                    }
                                }
                                _ => false,
                            };
                            if is_create_req {
                                if let Some(arg0) =
                                    c.arguments.first().and_then(|a| a.as_expression())
                                {
                                    if let Some(base_dir) =
                                        self.resolve_create_require_base_dir(arg0)
                                    {
                                        if let Some(scope) = self.scopes.last_mut() {
                                            scope.custom_requires.insert(name.to_owned(), base_dir);
                                        }
                                    }
                                }
                            }
                            if let Some(outcome) = self.resolve_require_call(c) {
                                self.apply_target_exports_to_binding(name, &outcome);
                            }
                            self.scan_expr(init);
                        }
                        _ => self.scan_expr(init),
                    }
                } else {
                    self.link_binding_references(&d.id, init);
                    self.scan_expr(init);
                }
                match &d.id {
                    BindingPattern::BindingIdentifier(id) => {
                        let name = id.name.as_str();
                        let rk = self.classify_receiver_expr(init);
                        if rk != GateReceiverKind::Unknown || self.lookup_receiver(name).is_none() {
                            self.bind_receiver(name, rk);
                        }
                        let ck = self.classify_callable_expr(init);
                        if ck != GateReceiverKind::Unknown {
                            self.bind_callable(name, ck);
                        }
                        match unwrap_expr(init) {
                            Expression::FunctionExpression(f) => {
                                let stmts = f.body.as_ref().map(|b| b.statements.as_slice());
                                if let Some(pi) =
                                    Self::classify_param_passthrough(&f.params, stmts, None)
                                {
                                    self.bind_param_passthrough(name, pi);
                                }
                                let fk = self.classify_factory_fn(stmts, None);
                                if fk != GateReceiverKind::Unknown {
                                    self.bind_factory(name, fk);
                                }
                            }
                            Expression::ArrowFunctionExpression(f) => {
                                let (stmts, body_expr) = match &f.body {
                                    ArrowFunctionBody::FunctionBody(body) => {
                                        (Some(body.statements.as_slice()), None)
                                    }
                                    other => (None, other.as_expression()),
                                };
                                if let Some(pi) =
                                    Self::classify_param_passthrough(&f.params, stmts, body_expr)
                                {
                                    self.bind_param_passthrough(name, pi);
                                }
                                let fk = self.classify_factory_fn(stmts, body_expr);
                                if fk != GateReceiverKind::Unknown {
                                    self.bind_factory(name, fk);
                                }
                            }
                            Expression::ClassExpression(c) => {
                                self.bind_class(name, self.classify_class_receiver(c));
                                self.record_class_static_helpers(name, c);
                            }
                            Expression::ArrayExpression(arr) => {
                                let has_spread = arr.elements.iter().any(|el| {
                                    matches!(el, ArrayExpressionElement::SpreadElement(_))
                                });
                                if !has_spread {
                                    self.bind_array_length(name, arr.elements.len());
                                    for (i, el) in arr.elements.iter().enumerate() {
                                        if let Some(e) = el.as_expression() {
                                            let ek = self.classify_receiver_expr(e);
                                            if ek != GateReceiverKind::Unknown {
                                                self.bind_obj_prop_receiver(
                                                    name,
                                                    &i.to_string(),
                                                    ek,
                                                );
                                            }
                                        }
                                    }
                                } else if self.expr_mentions_non_gate_or_ambiguous(init) {
                                    self.taint_container(name);
                                }
                            }
                            _ => {}
                        }
                    }
                    BindingPattern::ObjectPattern(o) => {
                        let rk = self.classify_receiver_expr(init);
                        if rk != GateReceiverKind::Unknown {
                            for p in &o.properties {
                                if Self::prop_key_name(&p.key) == Some("get") {
                                    if let BindingPattern::BindingIdentifier(local) = &p.value {
                                        self.bind_callable(local.name.as_str(), rk);
                                    }
                                }
                            }
                        }
                        // Destructuring from `require(...)` or an imported namespace or local object.
                        let req_outcome = match unwrap_expr(init) {
                            Expression::CallExpression(c) => self.resolve_require_call(c),
                            Expression::Identifier(id) => self
                                .lookup_imported_namespace(id.name.as_str())
                                .map(ResolveOutcome::Found),
                            _ => None,
                        };
                        match req_outcome {
                            Some(ResolveOutcome::NodeBuiltin(ref b))
                                if b == "module" || b == "node:module" =>
                            {
                                for p in &o.properties {
                                    if Self::prop_key_name(&p.key) == Some("createRequire") {
                                        if let BindingPattern::BindingIdentifier(local) = &p.value {
                                            if let Some(scope) = self.scopes.last_mut() {
                                                scope
                                                    .create_require_fns
                                                    .insert(local.name.as_str().to_owned());
                                            }
                                        }
                                    }
                                }
                            }
                            Some(ResolveOutcome::Found(target)) => {
                                if let Some(exp) = self
                                    .archive_ctx
                                    .and_then(|ctx| ctx.module_exports.get(&target))
                                {
                                    for p in &o.properties {
                                        if let (
                                            Some(prop_name),
                                            BindingPattern::BindingIdentifier(local),
                                        ) = (Self::prop_key_name(&p.key), &p.value)
                                        {
                                            let loc = local.name.as_str();
                                            if let Some(&k) = exp.named_receivers.get(prop_name) {
                                                self.bind_receiver(loc, k);
                                            }
                                            if let Some(&k) = exp.named_callables.get(prop_name) {
                                                self.bind_callable(loc, k);
                                            } else if prop_name == "get"
                                                && exp.cjs_or_default_receiver
                                                    != GateReceiverKind::Unknown
                                            {
                                                self.bind_callable(
                                                    loc,
                                                    exp.cjs_or_default_receiver,
                                                );
                                            }
                                            if let Some(&k) = exp.named_classes.get(prop_name) {
                                                self.bind_class(loc, k);
                                            }
                                            if let Some(&k) = exp.named_factories.get(prop_name) {
                                                self.bind_factory(loc, k);
                                            }
                                        }
                                    }
                                }
                            }
                            Some(ResolveOutcome::Omitted { .. }) => {
                                for p in &o.properties {
                                    if let BindingPattern::BindingIdentifier(local) = &p.value {
                                        self.bind_receiver(
                                            local.name.as_str(),
                                            GateReceiverKind::Ambiguous,
                                        );
                                        self.bind_callable(
                                            local.name.as_str(),
                                            GateReceiverKind::Ambiguous,
                                        );
                                    }
                                }
                            }
                            None => {
                                for p in &o.properties {
                                    if let (
                                        Some(prop_name),
                                        BindingPattern::BindingIdentifier(local),
                                    ) = (Self::prop_key_name(&p.key), &p.value)
                                    {
                                        let loc = local.name.as_str();
                                        let rk = self.classify_member_receiver(init, prop_name);
                                        if rk != GateReceiverKind::Unknown {
                                            self.bind_receiver(loc, rk);
                                        }
                                        if let Expression::Identifier(obj_id) = unwrap_expr(init) {
                                            if let Some(k) = self.lookup_obj_prop_callable(
                                                obj_id.name.as_str(),
                                                prop_name,
                                            ) {
                                                self.bind_callable(loc, k);
                                            }
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
            } else if let BindingPattern::BindingIdentifier(id) = &d.id {
                self.bind_receiver(id.name.as_str(), GateReceiverKind::Unknown);
            }
        }
    }

    fn link_binding_references(&mut self, pattern: &BindingPattern<'_>, source: &Expression<'_>) {
        let mut bindings = HashSet::new();
        Self::collect_binding_names(pattern, &mut bindings);
        for binding in bindings {
            self.link_stored_references(&binding, source);
        }
    }

    fn scan_binding_pattern(&mut self, pat: &BindingPattern<'_>) {
        match pat {
            BindingPattern::ObjectPattern(o) => {
                for p in &o.properties {
                    if let Some(e) = p.key.as_expression() {
                        self.scan_expr(e);
                    }
                    self.scan_binding_pattern(&p.value);
                }
                if let Some(r) = &o.rest {
                    self.scan_binding_pattern(&r.argument);
                }
            }
            BindingPattern::ArrayPattern(a) => {
                for el in a.elements.iter().flatten() {
                    self.scan_binding_pattern(el);
                }
                if let Some(r) = &a.rest {
                    self.scan_binding_pattern(&r.argument);
                }
            }
            BindingPattern::AssignmentPattern(ap) => {
                self.scan_binding_pattern(&ap.left);
                self.link_binding_references(&ap.left, &ap.right);
                self.scan_expr(&ap.right);
            }
            BindingPattern::BindingIdentifier(_) => {}
        }
    }

    fn scan_assignment_target(&mut self, target: &AssignmentTarget<'_>) {
        match target {
            AssignmentTarget::StaticMemberExpression(m) => self.scan_expr(&m.object),
            AssignmentTarget::ComputedMemberExpression(m) => {
                self.scan_expr(&m.object);
                self.scan_expr(&m.expression);
            }
            AssignmentTarget::PrivateFieldExpression(m) => self.scan_expr(&m.object),
            AssignmentTarget::ObjectAssignmentTarget(o) => {
                for p in &o.properties {
                    match p {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(id) => {
                            if let Some(init) = &id.init {
                                self.scan_expr(init);
                            }
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(prop) => {
                            if let Some(e) = prop.name.as_expression() {
                                self.scan_expr(e);
                            }
                            self.scan_assignment_target_maybe_default(&prop.binding);
                        }
                    }
                }
                if let Some(r) = &o.rest {
                    self.scan_assignment_target(&r.target);
                }
            }
            AssignmentTarget::ArrayAssignmentTarget(a) => {
                for el in a.elements.iter().flatten() {
                    self.scan_assignment_target_maybe_default(el);
                }
                if let Some(r) = &a.rest {
                    self.scan_assignment_target(&r.target);
                }
            }
            AssignmentTarget::TSAsExpression(t) => self.scan_expr(&t.expression),
            AssignmentTarget::TSSatisfiesExpression(t) => self.scan_expr(&t.expression),
            AssignmentTarget::TSNonNullExpression(t) => self.scan_expr(&t.expression),
            AssignmentTarget::TSTypeAssertion(t) => self.scan_expr(&t.expression),
            _ => {}
        }
    }

    fn scan_assignment_target_maybe_default(&mut self, target: &AssignmentTargetMaybeDefault<'_>) {
        match target {
            AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(d) => {
                self.scan_assignment_target(&d.binding);
                self.scan_expr(&d.init);
            }
            other => {
                if let Some(t) = other.as_assignment_target() {
                    self.scan_assignment_target(t);
                }
            }
        }
    }

    fn link_destructured_target(&mut self, target: &AssignmentTarget<'_>, source: &Expression<'_>) {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => {
                let name = id.name.as_str();
                self.link_stored_references(name, source);
                self.update_receiver(name, GateReceiverKind::Ambiguous);
            }
            AssignmentTarget::ObjectAssignmentTarget(object) => {
                for property in &object.properties {
                    match property {
                        AssignmentTargetProperty::AssignmentTargetPropertyIdentifier(p) => {
                            let name = p.binding.name.as_str();
                            self.link_stored_references(name, source);
                            if let Some(init) = &p.init {
                                self.link_stored_references(name, init);
                            }
                            self.update_receiver(name, GateReceiverKind::Ambiguous);
                        }
                        AssignmentTargetProperty::AssignmentTargetPropertyProperty(p) => {
                            self.link_destructured_default(&p.binding, source);
                        }
                    }
                }
                if let Some(rest) = &object.rest {
                    self.link_destructured_target(&rest.target, source);
                }
            }
            AssignmentTarget::ArrayAssignmentTarget(array) => {
                for item in array.elements.iter().flatten() {
                    self.link_destructured_default(item, source);
                }
                if let Some(rest) = &array.rest {
                    self.link_destructured_target(&rest.target, source);
                }
            }
            AssignmentTarget::StaticMemberExpression(m) => {
                self.record_projection_write(&m.object, Some(m.property.name.as_str()), source);
            }
            AssignmentTarget::ComputedMemberExpression(m) => {
                self.record_projection_write(
                    &m.object,
                    static_prop_key_of_expr(&m.expression).as_deref(),
                    source,
                );
            }
            _ => {}
        }
    }

    fn link_destructured_default(
        &mut self,
        item: &AssignmentTargetMaybeDefault<'_>,
        source: &Expression<'_>,
    ) {
        if let AssignmentTargetMaybeDefault::AssignmentTargetWithDefault(item) = item {
            self.link_destructured_target(&item.binding, source);
            self.link_destructured_target(&item.binding, &item.init);
        } else if let Some(target) = item.as_assignment_target() {
            self.link_destructured_target(target, source);
        }
    }

    fn scan_function(&mut self, f: &Function<'_>) {
        self.scan_function_named(f, None);
    }

    fn resolved_param_kind(&self, fn_name: Option<&str>, idx: usize) -> GateReceiverKind {
        let Some(name) = fn_name else {
            return GateReceiverKind::Unknown;
        };
        if self.collect_pass {
            return GateReceiverKind::Unknown;
        }
        let recorded = self
            .fn_param_arg_kinds
            .get(name)
            .and_then(|v| v.get(idx))
            .and_then(|o| *o);
        let owner_escaped = name
            .split_once('.')
            .map(|(obj, _)| obj)
            .or_else(|| name.split_once("::").map(|(cls, _)| cls))
            .is_some_and(|owner| self.escaped_objs.contains(owner));
        if self.escaped_fns.contains(name) || owner_escaped {
            return match recorded {
                Some(GateReceiverKind::ProvenNonGate | GateReceiverKind::Ambiguous) => {
                    GateReceiverKind::Ambiguous
                }
                _ => GateReceiverKind::Unknown,
            };
        }
        recorded.unwrap_or(GateReceiverKind::Unknown)
    }

    fn scan_function_named(&mut self, f: &Function<'_>, fn_name: Option<&str>) {
        self.function_scopes.push(self.scopes.len());
        self.push_scope();
        for (idx, p) in f.params.items.iter().enumerate() {
            self.record_declaration(&p.pattern, p.span.start);
            self.scan_binding_pattern(&p.pattern);
            let mut param_names = HashSet::new();
            Self::collect_binding_names(&p.pattern, &mut param_names);
            let inferred = if matches!(&p.pattern, BindingPattern::BindingIdentifier(_)) {
                self.resolved_param_kind(fn_name, idx)
            } else {
                GateReceiverKind::Unknown
            };
            for name in param_names {
                self.bind_receiver(&name, inferred);
                self.bind_callable(&name, inferred);
            }
            if let Some(init) = &p.initializer {
                self.scan_expr(init);
            }
        }
        if let Some(r) = &f.params.rest {
            self.scan_binding_pattern(&r.rest.argument);
            let mut rest_names = HashSet::new();
            Self::collect_binding_names(&r.rest.argument, &mut rest_names);
            for name in rest_names {
                self.bind_receiver(&name, GateReceiverKind::Unknown);
            }
        }
        if let Some(body) = &f.body {
            self.hoist_stmts(&body.statements);
            for s in &body.statements {
                self.scan_stmt(s);
            }
        }
        self.pop_scope();
        self.function_scopes.pop();
    }

    fn scan_arrow_named(&mut self, f: &ArrowFunctionExpression<'_>, fn_name: Option<&str>) {
        self.function_scopes.push(self.scopes.len());
        self.push_scope();
        for (idx, p) in f.params.items.iter().enumerate() {
            self.record_declaration(&p.pattern, p.span.start);
            self.scan_binding_pattern(&p.pattern);
            let mut param_names = HashSet::new();
            Self::collect_binding_names(&p.pattern, &mut param_names);
            let inferred = if matches!(&p.pattern, BindingPattern::BindingIdentifier(_)) {
                self.resolved_param_kind(fn_name, idx)
            } else {
                GateReceiverKind::Unknown
            };
            for name in param_names {
                self.bind_receiver(&name, inferred);
                self.bind_callable(&name, inferred);
            }
            if let Some(init) = &p.initializer {
                self.scan_expr(init);
            }
        }
        if let Some(r) = &f.params.rest {
            self.scan_binding_pattern(&r.rest.argument);
            let mut rest_names = HashSet::new();
            Self::collect_binding_names(&r.rest.argument, &mut rest_names);
            for name in rest_names {
                self.bind_receiver(&name, GateReceiverKind::Unknown);
            }
        }
        match &f.body {
            ArrowFunctionBody::FunctionBody(body) => {
                self.hoist_stmts(&body.statements);
                for s in &body.statements {
                    self.scan_stmt(s);
                }
            }
            other => {
                if let Some(e) = other.as_expression() {
                    self.scan_expr(e);
                }
            }
        }
        self.pop_scope();
        self.function_scopes.pop();
    }

    fn scan_class(&mut self, c: &Class<'_>) {
        self.scan_class_named(c, None);
    }

    fn scan_class_named(&mut self, c: &Class<'_>, cls_name: Option<&str>) {
        if let Some(h) = &c.heritage {
            self.scan_expr(&h.expression);
        }
        for elem in &c.body.body {
            match elem {
                ClassElement::MethodDefinition(m) => {
                    if let Some(e) = m.key.as_expression() {
                        self.scan_expr(e);
                    }
                    let method_key = cls_name.and_then(|cn| {
                        Self::prop_key_name(&m.key).map(|mn| {
                            if m.r#static {
                                format!("{cn}.{mn}")
                            } else {
                                format!("{cn}::{mn}")
                            }
                        })
                    });
                    self.scan_function_named(&m.value, method_key.as_deref());
                }
                ClassElement::PropertyDefinition(p) => {
                    if let Some(e) = p.key.as_expression() {
                        self.scan_expr(e);
                    }
                    if let Some(v) = &p.value {
                        let prop_key = cls_name.and_then(|cn| {
                            Self::prop_key_name(&p.key).map(|pn| {
                                if p.r#static {
                                    format!("{cn}.{pn}")
                                } else {
                                    format!("{cn}::{pn}")
                                }
                            })
                        });
                        match unwrap_expr(v) {
                            Expression::FunctionExpression(f) => {
                                self.scan_function_named(f, prop_key.as_deref());
                            }
                            Expression::ArrowFunctionExpression(f) => {
                                self.scan_arrow_named(f, prop_key.as_deref());
                            }
                            _ => self.scan_expr(v),
                        }
                    }
                }
                ClassElement::AccessorProperty(a) => {
                    if let Some(e) = a.key.as_expression() {
                        self.scan_expr(e);
                    }
                    if let Some(v) = &a.value {
                        self.scan_expr(v);
                    }
                }
                ClassElement::StaticBlock(sb) => {
                    self.push_scope();
                    self.hoist_stmts(&sb.body);
                    for s in &sb.body {
                        self.scan_stmt(s);
                    }
                    self.pop_scope();
                }
                ClassElement::TSIndexSignature(_) => {}
            }
        }
    }

    fn record_call_args_for_target(
        &mut self,
        target_key: &str,
        args: &[Argument<'_>],
        arg_offset: usize,
    ) {
        for (idx, a) in args.iter().skip(arg_offset).enumerate() {
            match a {
                Argument::SpreadElement(_) => {
                    let canonical = self.resolve_fn_alias(target_key);
                    self.escaped_fns.insert(canonical);
                }
                other => {
                    if let Some(e) = other.as_expression() {
                        let k = self.classify_receiver_expr(e);
                        self.record_fn_call_arg(target_key, idx, k);
                    }
                }
            }
        }
    }

    fn member_call_target<'b>(
        &self,
        expr: &'b Expression<'b>,
    ) -> Option<(String, Option<String>, Option<&'b Expression<'b>>)> {
        match unwrap_expr(expr) {
            Expression::StaticMemberExpression(m) => {
                if let Expression::Identifier(obj_id) = unwrap_expr(&m.object) {
                    let prop = m.property.name.as_str();
                    let obj_canon = self.resolve_fn_alias(obj_id.name.as_str());
                    let cls_key = self
                        .lookup_instance_class(obj_id.name.as_str())
                        .map(|cls| format!("{cls}::{prop}"));
                    return Some((format!("{obj_canon}.{prop}"), cls_key, None));
                }
                None
            }
            Expression::ComputedMemberExpression(m) => {
                if let (Expression::Identifier(obj_id), Some(prop)) =
                    (unwrap_expr(&m.object), static_string_of_expr(&m.expression))
                {
                    let obj_canon = self.resolve_fn_alias(obj_id.name.as_str());
                    let cls_key = self
                        .lookup_instance_class(obj_id.name.as_str())
                        .map(|cls| format!("{cls}::{prop}"));
                    return Some((format!("{obj_canon}.{prop}"), cls_key, Some(&m.expression)));
                }
                None
            }
            _ => None,
        }
    }

    fn record_container_mutation_call(&mut self, call: &CallExpression<'_>) {
        let member = static_member_parts(&call.callee).and_then(|(recv, method)| {
            if let Expression::Identifier(id) = unwrap_expr(recv) {
                Some((id.name.as_str(), method))
            } else {
                None
            }
        });

        if let Some((name, _)) = member.filter(|(name, method)| {
            if *method != "push" {
                return false;
            }
            let canonical = self.resolve_fn_alias(name);
            self.scopes
                .iter()
                .any(|s| s.array_lengths.contains_key(&canonical))
        }) {
            for arg in &call.arguments {
                if let Some(expr) = arg.as_expression() {
                    self.link_stored_references(name, expr);
                    self.push_array_elem(name, self.classify_receiver_expr(expr));
                } else {
                    // The spread length is unknown; later numeric slots have no stable identity.
                    self.taint_container(name);
                    break;
                }
            }
            return;
        }

        // A call can replace fields of its receiver or any object supplied by reference.
        // Invalidate stored member facts even when the incoming value is itself unknown.
        // Keep direct gate/non-gate classifications separate from these container facts.
        if let Some((name, method)) = member {
            if method != "get" {
                self.invalidate_call_argument(name);
            }
        }
        if member.is_none() {
            if let Some((base, method)) = static_member_parts(&call.callee) {
                if method != "get" {
                    let mut roots = Vec::new();
                    self.reference_roots(base, &mut roots);
                    for root in roots {
                        self.invalidate_stored_gets(root);
                    }
                }
            }
        }
        self.invalidate_arguments(&call.arguments);
    }

    fn invalidate_call_argument(&mut self, name: &str) {
        self.invalidate_stored_gets(name);
    }

    fn taint_tracked_members(&mut self, name: &str) {
        let canonical = self.resolve_fn_alias(name);
        if self.scopes.iter().any(|scope| {
            scope.obj_prop_receivers.contains_key(&canonical)
                || scope.obj_prop_callables.contains_key(&canonical)
                || scope.array_lengths.contains_key(&canonical)
        }) {
            self.taint_container(name);
        }
    }

    fn note_stored_reference(&mut self, value: &Expression<'_>) {
        if let Expression::Identifier(id) = unwrap_expr(value) {
            // Reading this object back from a container can introduce an untracked alias.
            self.taint_tracked_members(id.name.as_str());
        }
    }

    fn record_declaration(&mut self, pattern: &BindingPattern<'_>, offset: u32) {
        let offsets = &mut self.scopes.last_mut().unwrap().declaration_offsets;
        if let BindingPattern::BindingIdentifier(id) = pattern {
            offsets.insert(id.name.as_str().to_owned(), offset);
        } else {
            let mut names = HashSet::new();
            Self::collect_binding_names(pattern, &mut names);
            offsets.extend(names.into_iter().map(|name| (name, offset)));
        }
    }

    fn remember_deferred_read(&mut self, callee: &Expression<'_>, key: (usize, usize)) {
        if self.loop_ends.is_empty() && self.function_scopes.is_empty() {
            return;
        }
        let Some((name, property)) = Self::root_and_first_property(callee) else {
            return;
        };
        let canonical = self.resolve_fn_alias(name);
        for owner in [name, canonical.as_str()] {
            let Some(index) = self
                .scopes
                .iter()
                .rposition(|s| s.receivers.contains_key(owner) || s.callables.contains_key(owner))
            else {
                continue;
            };
            let captured = self
                .function_scopes
                .last()
                .is_some_and(|depth| index < *depth);
            if captured || !self.loop_ends.is_empty() {
                self.scopes[index]
                    .deferred_reads
                    .entry(owner.to_owned())
                    .or_default()
                    .push(DeferredGateRead {
                        key,
                        property: property.clone(),
                        loop_end: if captured {
                            None
                        } else {
                            self.loop_ends.first().copied()
                        },
                    });
            }
            if name == canonical {
                break;
            }
        }
    }

    fn revoke_deferred_reads(&mut self, name: &str, property: Option<&str>) {
        if self.collect_pass {
            if let Some(offset) = self
                .scopes
                .iter()
                .rev()
                .find_map(|s| s.declaration_offsets.get(name))
            {
                self.mutated_declarations.insert(*offset);
            }
            return;
        }
        let Some(scope) = self
            .scopes
            .iter_mut()
            .rev()
            .find(|s| s.receivers.contains_key(name) || s.callables.contains_key(name))
        else {
            return;
        };
        if let Some(reads) = scope.deferred_reads.get_mut(name) {
            reads.retain(|read| {
                if read
                    .loop_end
                    .is_some_and(|end| !self.loop_ends.contains(&end))
                {
                    return false;
                }
                if property.is_some()
                    && read.property.is_some()
                    && read.property.as_deref() != property
                {
                    return true;
                }
                if self.recognized_key_spans.remove(&read.key) {
                    self.recognized_count -= 1;
                }
                self.proven_non_gate_spans.remove(&read.key);
                false
            });
        }
    }

    fn root_and_first_property<'e>(
        mut expr: &'e Expression<'_>,
    ) -> Option<(&'e str, Option<String>)> {
        let mut first_property = None;
        loop {
            let (base, property) = match unwrap_expr(expr) {
                Expression::Identifier(id) => return Some((id.name.as_str(), first_property)),
                Expression::ComputedMemberExpression(m) => {
                    (&m.object, static_prop_key_of_expr(&m.expression))
                }
                Expression::ChainExpression(c) => match &c.expression {
                    ChainElement::ComputedMemberExpression(m) => {
                        (&m.object, static_prop_key_of_expr(&m.expression))
                    }
                    ChainElement::StaticMemberExpression(m) => {
                        (&m.object, Some(m.property.name.as_str().to_owned()))
                    }
                    _ => return None,
                },
                other => {
                    let (base, prop) = static_member_parts(other)?;
                    (base, Some(prop.to_owned()))
                }
            };
            first_property = property;
            expr = base;
        }
    }

    /// Named receivers which a value can carry by reference. Copying a known method
    /// carries the function itself, so a later write through that copy cannot replace the method.
    fn reference_roots<'e>(&self, value: &'e Expression<'_>, roots: &mut Vec<&'e str>) {
        if static_member_parts(value).is_some_and(|(base, key)| {
            key == "get" && self.classify_receiver_expr(base) == GateReceiverKind::LocalGate
        }) {
            return;
        }
        match unwrap_expr(value) {
            Expression::Identifier(id) => roots.push(id.name.as_str()),
            Expression::StaticMemberExpression(m) => self.reference_roots(&m.object, roots),
            Expression::ComputedMemberExpression(m) => self.reference_roots(&m.object, roots),
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::StaticMemberExpression(m) => self.reference_roots(&m.object, roots),
                ChainElement::ComputedMemberExpression(m) => self.reference_roots(&m.object, roots),
                _ => {}
            },
            Expression::ObjectExpression(object) => {
                for item in &object.properties {
                    match item {
                        ObjectPropertyKind::ObjectProperty(p) => {
                            self.reference_roots(&p.value, roots)
                        }
                        ObjectPropertyKind::SpreadProperty(p) => {
                            self.reference_roots(&p.argument, roots)
                        }
                    }
                }
            }
            Expression::ArrayExpression(array) => {
                for item in &array.elements {
                    if let ArrayExpressionElement::SpreadElement(sp) = item {
                        self.reference_roots(&sp.argument, roots);
                    } else if let Some(e) = item.as_expression() {
                        self.reference_roots(e, roots);
                    }
                }
            }
            Expression::ConditionalExpression(c) => {
                self.reference_roots(&c.consequent, roots);
                self.reference_roots(&c.alternate, roots);
            }
            Expression::LogicalExpression(l) => {
                self.reference_roots(&l.left, roots);
                self.reference_roots(&l.right, roots);
            }
            Expression::SequenceExpression(s) => {
                if let Some(last) = s.expressions.last() {
                    self.reference_roots(last, roots);
                }
            }
            Expression::AssignmentExpression(a) => self.reference_roots(&a.right, roots),
            _ => {}
        }
    }

    fn link_stored_references(&mut self, name: &str, value: &Expression<'_>) {
        let mut roots = Vec::new();
        self.reference_roots(value, &mut roots);
        for other in roots {
            let owner = self.resolve_fn_alias(name);
            let source = self.resolve_fn_alias(other);
            if owner != source {
                let links = &mut self.scopes.last_mut().unwrap().stored_references;
                links
                    .entry(owner.clone())
                    .or_default()
                    .insert(source.clone());
                links.entry(source).or_default().insert(owner);
            }
        }
    }

    fn invalidate_arguments(&mut self, args: &[Argument<'_>]) {
        let mut roots = Vec::new();
        for arg in args {
            if let Argument::SpreadElement(sp) = arg {
                self.reference_roots(&sp.argument, &mut roots);
            } else if let Some(value) = arg.as_expression() {
                self.reference_roots(value, &mut roots);
            }
        }
        for root in roots {
            self.invalidate_stored_gets(root);
        }
    }

    fn invalidate_stored_gets(&mut self, root: &str) {
        let mut pending = vec![self.resolve_fn_alias(root)];
        let mut visited = HashSet::new();
        while let Some(name) = pending.pop() {
            if !visited.insert(name.clone()) {
                continue;
            }
            self.revoke_deferred_reads(&name, None);
            for scope in &self.scopes {
                if let Some(neighbors) = scope.stored_references.get(&name) {
                    pending.extend(neighbors.iter().cloned());
                }
            }
            self.taint_tracked_members(&name);
            if self.lookup_receiver(&name) == Some(GateReceiverKind::LocalGate) {
                self.update_get_aliases(&name, GateReceiverKind::Ambiguous);
            }
        }
    }

    fn invalidate_projected_get(&mut self, base: &Expression<'_>) {
        let mut roots = Vec::new();
        self.reference_roots(base, &mut roots);
        if !roots.is_empty() {
            for root in roots {
                self.invalidate_stored_gets(root);
            }
        } else {
            // A factory/computed projection has no single known owner.
            let exposed: HashSet<_> = self
                .scopes
                .iter()
                .flat_map(|scope| scope.stored_references.keys().cloned())
                .collect();
            for name in exposed {
                self.taint_tracked_members(&name);
                if self.lookup_receiver(&name) == Some(GateReceiverKind::LocalGate) {
                    self.update_get_aliases(&name, GateReceiverKind::Ambiguous);
                }
            }
        }
    }

    fn record_projection_write(
        &mut self,
        base: &Expression<'_>,
        key: Option<&str>,
        value: &Expression<'_>,
    ) {
        if key.is_none_or(|name| name == "get") {
            self.invalidate_projected_get(base);
        }
        if key != Some("get") {
            if let Some((owner, first_property)) = Self::root_and_first_property(base) {
                self.revoke_deferred_reads(owner, first_property.as_deref().or(key));
                self.taint_tracked_members(owner);
                self.link_stored_references(owner, value);
            }
        }
    }

    fn assigned_kind(
        &self,
        previous: Option<GateReceiverKind>,
        next: GateReceiverKind,
    ) -> GateReceiverKind {
        if self.conditional_write_depth == 0 && self.scopes.len() == 1 {
            next
        } else {
            merge_gate_arg_kind(Some(previous.unwrap_or_default()), next)
        }
    }

    fn update_get_aliases(&mut self, name: &str, next: GateReceiverKind) {
        let canonical = self.resolve_fn_alias(name);
        let aliases: HashSet<_> = self
            .scopes
            .iter()
            .flat_map(|scope| scope.receivers.keys())
            .filter(|alias| self.resolve_fn_alias(alias) == canonical)
            .cloned()
            .collect();
        for alias in aliases {
            let kind = self.assigned_kind(self.lookup_receiver(&alias), next);
            self.update_receiver(&alias, kind);
        }
    }

    fn assign_member(&mut self, name: &str, prop: &str, value: &Expression<'_>) {
        self.revoke_deferred_reads(name, Some(prop));
        if prop == "get" {
            let next = self.classify_callable_expr(value);
            self.invalidate_stored_gets(name);
            self.update_get_aliases(name, next);
        } else {
            self.link_stored_references(name, value);
            let next = self.classify_receiver_expr(value);
            let kind = self.assigned_kind(self.lookup_obj_prop_receiver(name, prop), next);
            self.bind_obj_prop_receiver(name, prop, kind);
        }
    }

    fn scan_call(&mut self, call: &CallExpression<'_>) {
        if self.collect_pass {
            self.record_container_mutation_call(call);
        }
        let mut skip_callee_scan_in_collect = false;
        if self.collect_pass {
            match unwrap_expr(&call.callee) {
                Expression::Identifier(id) => {
                    let fn_name = id.name.as_str();
                    self.record_call_args_for_target(fn_name, &call.arguments, 0);
                    skip_callee_scan_in_collect = true;
                }
                callee => {
                    // Check `fn.call(thisArg, arg0, ...)` / `obj.method.call(thisArg, arg0, ...)`
                    // and `fn.apply(thisArg, [arg0, ...])` / `obj.method(arg0, ...)`.
                    let indirect_prop = match callee {
                        Expression::StaticMemberExpression(m) => {
                            Some((&m.object, Some(m.property.name.as_str()), None))
                        }
                        Expression::ComputedMemberExpression(m) => Some((
                            &m.object,
                            static_string_of_expr(&m.expression),
                            Some(&m.expression),
                        )),
                        _ => None,
                    };
                    if let Some((recv, Some(prop), comp_key)) = indirect_prop {
                        if prop == "call" {
                            if let Expression::Identifier(fn_id) = unwrap_expr(recv) {
                                self.record_call_args_for_target(
                                    fn_id.name.as_str(),
                                    &call.arguments,
                                    1,
                                );
                                skip_callee_scan_in_collect = true;
                            } else if let Some((mkey, ckey, inner_comp)) =
                                self.member_call_target(recv)
                            {
                                self.record_call_args_for_target(&mkey, &call.arguments, 1);
                                if let Some(ck) = ckey {
                                    self.record_call_args_for_target(&ck, &call.arguments, 1);
                                }
                                if let Some(ic) = inner_comp {
                                    self.scan_expr(ic);
                                }
                                skip_callee_scan_in_collect = true;
                            }
                            if let Some(ck) = comp_key {
                                self.scan_expr(ck);
                            }
                        } else if prop == "apply" {
                            let target_keys: Vec<String> = match unwrap_expr(recv) {
                                Expression::Identifier(fn_id) => {
                                    vec![fn_id.name.as_str().to_owned()]
                                }
                                _ => {
                                    if let Some((mkey, ckey, inner_comp)) =
                                        self.member_call_target(recv)
                                    {
                                        if let Some(ic) = inner_comp {
                                            self.scan_expr(ic);
                                        }
                                        let mut v = vec![mkey];
                                        if let Some(ck) = ckey {
                                            v.push(ck);
                                        }
                                        v
                                    } else {
                                        Vec::new()
                                    }
                                }
                            };
                            if !target_keys.is_empty() {
                                skip_callee_scan_in_collect = true;
                                if let Some(arr_expr) =
                                    call.arguments.get(1).and_then(|a| a.as_expression())
                                {
                                    if let Expression::ArrayExpression(arr) = unwrap_expr(arr_expr)
                                    {
                                        for (idx, el) in arr.elements.iter().enumerate() {
                                            match el {
                                                ArrayExpressionElement::SpreadElement(_) => {
                                                    for tk in &target_keys {
                                                        let c = self.resolve_fn_alias(tk);
                                                        self.escaped_fns.insert(c);
                                                    }
                                                }
                                                other => {
                                                    if let Some(e) = other.as_expression() {
                                                        let k = self.classify_receiver_expr(e);
                                                        for tk in &target_keys {
                                                            self.record_fn_call_arg(tk, idx, k);
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    } else {
                                        for tk in &target_keys {
                                            let c = self.resolve_fn_alias(tk);
                                            self.escaped_fns.insert(c);
                                        }
                                    }
                                }
                            }
                            if let Some(ck) = comp_key {
                                self.scan_expr(ck);
                            }
                        } else if let Some((mkey, ckey, inner_comp)) =
                            self.member_call_target(callee)
                        {
                            self.record_call_args_for_target(&mkey, &call.arguments, 0);
                            if let Some(ck) = ckey {
                                self.record_call_args_for_target(&ck, &call.arguments, 0);
                            }
                            if let Some(ic) = inner_comp {
                                self.scan_expr(ic);
                            }
                            skip_callee_scan_in_collect = true;
                        }
                    }
                }
            }
        } else if call.arguments.len() == 2 && Self::is_exact_get_callee(&call.callee) {
            if let (Some(arg0), Some(arg1)) = (
                call.arguments[0].as_expression(),
                call.arguments[1].as_expression(),
            ) {
                if let Some(key_span) = Self::exact_enable_i18n_span(arg0) {
                    let callee_kind = self.classify_gate_callee(&call.callee);
                    self.remember_deferred_read(&call.callee, key_span);
                    if callee_kind == GateReceiverKind::ProvenNonGate {
                        self.proven_non_gate_spans.insert(key_span);
                    } else if let (GateReceiverKind::LocalGate, Some((val_span, replacement))) =
                        (callee_kind, self.parse_bool_fallback(arg1))
                    {
                        self.recognized_key_spans.insert(key_span);
                        self.recognized_count += 1;
                        if let Some(rep) = replacement {
                            self.changed_count += 1;
                            self.edits.push((val_span.0, val_span.1, rep));
                        }
                    }
                }
            }
        }
        if !(self.collect_pass && skip_callee_scan_in_collect)
            && !matches!(unwrap_expr(&call.callee), Expression::Identifier(_))
        {
            self.scan_expr(&call.callee);
        }
        for a in &call.arguments {
            match a {
                Argument::SpreadElement(sp) => self.scan_expr(&sp.argument),
                other => {
                    if let Some(e) = other.as_expression() {
                        self.scan_expr(e);
                    }
                }
            }
        }
        if !self.collect_pass {
            self.record_container_mutation_call(call);
        }
    }

    fn scan_jsx_child(&mut self, child: &JSXChild<'_>) {
        match child {
            JSXChild::ExpressionContainer(ec) => {
                if let Some(e) = ec.expression.as_expression() {
                    self.scan_expr(e);
                }
            }
            JSXChild::Element(el) => self.scan_jsx_element(el),
            JSXChild::Fragment(frag) => {
                for c in &frag.children {
                    self.scan_jsx_child(c);
                }
            }
            _ => {}
        }
    }

    fn scan_jsx_element(&mut self, el: &JSXElement<'_>) {
        for attr in &el.opening_element.attributes {
            match attr {
                JSXAttributeItem::Attribute(a) => {
                    if let Some(JSXAttributeValue::ExpressionContainer(ec)) = &a.value {
                        if let Some(e) = ec.expression.as_expression() {
                            self.scan_expr(e);
                        }
                    }
                }
                JSXAttributeItem::SpreadAttribute(sp) => self.scan_expr(&sp.argument),
            }
        }
        for child in &el.children {
            self.scan_jsx_child(child);
        }
    }

    fn scan_expr(&mut self, expr: &Expression<'_>) {
        match expr {
            Expression::Identifier(id) => {
                if self.collect_pass {
                    let canonical = self.resolve_fn_alias(id.name.as_str());
                    self.escaped_fns.insert(canonical.clone());
                    self.escaped_objs.insert(canonical);
                }
            }
            Expression::StringLiteral(lit) => {
                if !self.collect_pass && lit.value.as_str() == Some("enable_i18n") {
                    self.all_key_spans
                        .insert((lit.span.start as usize, lit.span.end as usize));
                }
            }
            Expression::TemplateLiteral(tpl) => {
                if !self.collect_pass
                    && tpl.expressions.is_empty()
                    && tpl.quasis.len() == 1
                    && tpl.quasis[0].value.cooked.as_ref().and_then(|c| c.as_str())
                        == Some("enable_i18n")
                {
                    self.all_key_spans
                        .insert((tpl.span.start as usize, tpl.span.end as usize));
                }
                for e in &tpl.expressions {
                    self.scan_expr(e);
                }
            }
            Expression::TaggedTemplateExpression(t) => {
                self.scan_expr(&t.tag);
                for e in &t.quasi.expressions {
                    self.scan_expr(e);
                }
                let mut roots = Vec::new();
                for e in &t.quasi.expressions {
                    self.reference_roots(e, &mut roots);
                }
                for root in roots {
                    self.invalidate_stored_gets(root);
                }
            }
            Expression::CallExpression(call) => self.scan_call(call),
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(call) => self.scan_call(call),
                ChainElement::StaticMemberExpression(m) => self.scan_expr(&m.object),
                ChainElement::ComputedMemberExpression(m) => {
                    self.scan_expr(&m.object);
                    self.scan_expr(&m.expression);
                }
                ChainElement::PrivateFieldExpression(m) => self.scan_expr(&m.object),
                ChainElement::TSNonNullExpression(t) => self.scan_expr(&t.expression),
            },
            Expression::NewExpression(n) => {
                if !matches!(unwrap_expr(&n.callee), Expression::Identifier(_)) {
                    self.scan_expr(&n.callee);
                }
                for a in &n.arguments {
                    match a {
                        Argument::SpreadElement(sp) => self.scan_expr(&sp.argument),
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.scan_expr(e);
                            }
                        }
                    }
                }
                self.invalidate_arguments(&n.arguments);
            }
            Expression::ObjectExpression(o) => {
                for pk in &o.properties {
                    match pk {
                        ObjectPropertyKind::SpreadProperty(sp) => self.scan_expr(&sp.argument),
                        ObjectPropertyKind::ObjectProperty(p) => {
                            self.note_stored_reference(&p.value);
                            if let Some(e) = p.key.as_expression() {
                                self.scan_expr(e);
                            }
                            self.scan_expr(&p.value);
                        }
                    }
                }
            }
            Expression::ArrayExpression(a) => {
                for el in &a.elements {
                    match el {
                        ArrayExpressionElement::SpreadElement(sp) => self.scan_expr(&sp.argument),
                        ArrayExpressionElement::Elision(_) => {}
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.note_stored_reference(e);
                                self.scan_expr(e);
                            }
                        }
                    }
                }
            }
            Expression::StaticMemberExpression(m) => self.scan_expr(&m.object),
            Expression::ComputedMemberExpression(m) => {
                self.scan_expr(&m.object);
                self.scan_expr(&m.expression);
            }
            Expression::PrivateFieldExpression(m) => self.scan_expr(&m.object),
            Expression::BinaryExpression(b) => {
                self.scan_expr(&b.left);
                self.scan_expr(&b.right);
            }
            Expression::LogicalExpression(l) => {
                self.scan_expr(&l.left);
                self.conditional_write_depth += 1;
                self.scan_expr(&l.right);
                self.conditional_write_depth -= 1;
            }
            Expression::ConditionalExpression(c) => {
                self.scan_expr(&c.test);
                self.conditional_write_depth += 1;
                self.scan_expr(&c.consequent);
                self.scan_expr(&c.alternate);
                self.conditional_write_depth -= 1;
            }
            Expression::SequenceExpression(s) => {
                for e in &s.expressions {
                    self.scan_expr(e);
                }
            }
            Expression::UnaryExpression(u) => {
                self.scan_expr(&u.argument);
                if u.operator == UnaryOperator::Delete {
                    match unwrap_expr(&u.argument) {
                        Expression::StaticMemberExpression(m) => {
                            self.invalidate_projected_get(&m.object)
                        }
                        Expression::ComputedMemberExpression(m) => {
                            self.invalidate_projected_get(&m.object)
                        }
                        Expression::ChainExpression(c) => match &c.expression {
                            ChainElement::StaticMemberExpression(m) => {
                                self.invalidate_projected_get(&m.object)
                            }
                            ChainElement::ComputedMemberExpression(m) => {
                                self.invalidate_projected_get(&m.object)
                            }
                            _ => {}
                        },
                        _ => {}
                    }
                }
            }
            Expression::UpdateExpression(u) => {
                if let Some(m) = u.argument.as_member_expression() {
                    match m {
                        MemberExpression::StaticMemberExpression(sm) => {
                            self.scan_expr(&sm.object);
                        }
                        MemberExpression::ComputedMemberExpression(cm) => {
                            self.scan_expr(&cm.object);
                            self.scan_expr(&cm.expression);
                        }
                        MemberExpression::PrivateFieldExpression(pm) => {
                            self.scan_expr(&pm.object);
                        }
                    }
                }
            }
            Expression::AssignmentExpression(a) => {
                let mut handled_method_assign = false;
                if let AssignmentTarget::StaticMemberExpression(sm) = &a.left {
                    if let Expression::Identifier(obj_id) = unwrap_expr(&sm.object) {
                        let prop_name = sm.property.name.as_str();
                        if obj_id.name.as_str() == "module" && prop_name == "exports" {
                            if self.collect_pass {
                                let mut next = self.exported.clone();
                                self.record_export_value_into(&a.right, &mut next);
                                self.exported = next;
                            }
                        } else if obj_id.name.as_str() == "exports" {
                            if self.collect_pass {
                                self.record_named_export_expr(prop_name, &a.right);
                            }
                        } else if matches!(
                            unwrap_expr(&a.right),
                            Expression::FunctionExpression(_)
                                | Expression::ArrowFunctionExpression(_)
                        ) {
                            let obj_canon = self.resolve_fn_alias(obj_id.name.as_str());
                            let mkey = format!("{obj_canon}.{prop_name}");
                            match unwrap_expr(&a.right) {
                                Expression::FunctionExpression(f) => {
                                    self.scan_function_named(f, Some(&mkey));
                                }
                                Expression::ArrowFunctionExpression(f) => {
                                    self.scan_arrow_named(f, Some(&mkey));
                                }
                                _ => {}
                            }
                            handled_method_assign = true;
                        }
                    } else if let Expression::StaticMemberExpression(inner) =
                        unwrap_expr(&sm.object)
                    {
                        if matches!(unwrap_expr(&inner.object), Expression::Identifier(id) if id.name.as_str() == "module")
                            && inner.property.name.as_str() == "exports"
                            && self.collect_pass
                        {
                            self.record_named_export_expr(sm.property.name.as_str(), &a.right);
                        }
                    }
                } else if let AssignmentTarget::ComputedMemberExpression(cm) = &a.left {
                    if let (Expression::Identifier(obj_id), Some(prop_name)) = (
                        unwrap_expr(&cm.object),
                        static_string_of_expr(&cm.expression),
                    ) {
                        if obj_id.name.as_str() == "module" && prop_name == "exports" {
                            if self.collect_pass {
                                let mut next = self.exported.clone();
                                self.record_export_value_into(&a.right, &mut next);
                                self.exported = next;
                            }
                        } else if obj_id.name.as_str() == "exports" {
                            if self.collect_pass {
                                self.record_named_export_expr(prop_name, &a.right);
                            }
                        } else if matches!(
                            unwrap_expr(&a.right),
                            Expression::FunctionExpression(_)
                                | Expression::ArrowFunctionExpression(_)
                        ) {
                            self.scan_expr(&cm.expression);
                            let obj_canon = self.resolve_fn_alias(obj_id.name.as_str());
                            let mkey = format!("{obj_canon}.{prop_name}");
                            match unwrap_expr(&a.right) {
                                Expression::FunctionExpression(f) => {
                                    self.scan_function_named(f, Some(&mkey));
                                }
                                Expression::ArrowFunctionExpression(f) => {
                                    self.scan_arrow_named(f, Some(&mkey));
                                }
                                _ => {}
                            }
                            handled_method_assign = true;
                        }
                    }
                }
                if !handled_method_assign {
                    self.scan_assignment_target(&a.left);
                    self.scan_expr(&a.right);
                }
                match &a.left {
                    AssignmentTarget::AssignmentTargetIdentifier(id) => {
                        let rk = self.classify_receiver_expr(&a.right);
                        self.link_stored_references(id.name.as_str(), &a.right);
                        // Rebinding can leave live aliases to the old object as well as the
                        // new one. A property snapshot keyed by the variable is no longer proof.
                        self.taint_tracked_members(id.name.as_str());
                        if let Expression::Identifier(source) = unwrap_expr(&a.right) {
                            self.taint_tracked_members(source.name.as_str());
                        }
                        let kind = self.assigned_kind(self.lookup_receiver(id.name.as_str()), rk);
                        self.update_receiver(id.name.as_str(), kind);
                    }
                    AssignmentTarget::StaticMemberExpression(sm) => {
                        if let Expression::Identifier(id) = unwrap_expr(&sm.object) {
                            let prop_name = sm.property.name.as_str();
                            self.assign_member(id.name.as_str(), prop_name, &a.right);
                        } else {
                            self.record_projection_write(
                                &sm.object,
                                Some(sm.property.name.as_str()),
                                &a.right,
                            );
                        }
                    }
                    AssignmentTarget::ComputedMemberExpression(cm) => {
                        if let Expression::Identifier(id) = unwrap_expr(&cm.object) {
                            if let Some(prop_name) = static_prop_key_of_expr(&cm.expression) {
                                self.assign_member(id.name.as_str(), &prop_name, &a.right);
                            } else {
                                self.invalidate_stored_gets(id.name.as_str());
                            }
                        } else {
                            self.record_projection_write(
                                &cm.object,
                                static_prop_key_of_expr(&cm.expression).as_deref(),
                                &a.right,
                            );
                        }
                    }
                    AssignmentTarget::ArrayAssignmentTarget(_)
                    | AssignmentTarget::ObjectAssignmentTarget(_) => {
                        self.link_destructured_target(&a.left, &a.right);
                    }
                    _ => {}
                }
            }
            Expression::ParenthesizedExpression(p) => self.scan_expr(&p.expression),
            Expression::AwaitExpression(a) => self.scan_expr(&a.argument),
            Expression::YieldExpression(y) => {
                if let Some(a) = &y.argument {
                    self.scan_expr(a);
                }
            }
            Expression::ImportExpression(imp) => {
                self.scan_expr(&imp.source);
                if let Some(opts) = &imp.options {
                    self.scan_expr(opts);
                }
            }
            Expression::ArrowFunctionExpression(f) => self.scan_arrow_named(f, None),
            Expression::FunctionExpression(f) => self.scan_function(f),
            Expression::ClassExpression(c) => self.scan_class(c),
            Expression::JSXElement(el) => self.scan_jsx_element(el),
            Expression::JSXFragment(frag) => {
                for child in &frag.children {
                    self.scan_jsx_child(child);
                }
            }
            Expression::TSAsExpression(t) => self.scan_expr(&t.expression),
            Expression::TSSatisfiesExpression(t) => self.scan_expr(&t.expression),
            Expression::TSNonNullExpression(t) => self.scan_expr(&t.expression),
            Expression::TSTypeAssertion(t) => self.scan_expr(&t.expression),
            Expression::TSInstantiationExpression(t) => self.scan_expr(&t.expression),
            _ => {}
        }
    }
}

fn decode_js_escape_char(bytes: &[u8], i: usize) -> Option<(u32, usize)> {
    let next = *bytes.get(i + 1)?;
    match next {
        b'x' => {
            let h1 = (bytes.get(i + 2).copied()? as char).to_digit(16)?;
            let h2 = (bytes.get(i + 3).copied()? as char).to_digit(16)?;
            Some(((h1 << 4) | h2, 4))
        }
        b'u' => {
            if bytes.get(i + 2) == Some(&b'{') {
                let mut pos = i + 3;
                let mut val = 0u32;
                let mut digits = 0usize;
                while pos < bytes.len() && bytes[pos] != b'}' {
                    let d = (bytes[pos] as char).to_digit(16)?;
                    val = val.checked_mul(16)?.checked_add(d)?;
                    pos += 1;
                    digits += 1;
                    if digits > 6 {
                        return None;
                    }
                }
                if digits > 0 && bytes.get(pos) == Some(&b'}') {
                    Some((val, pos - i + 1))
                } else {
                    None
                }
            } else {
                let mut val = 0u32;
                for off in 0..4 {
                    let d = (bytes.get(i + 2 + off).copied()? as char).to_digit(16)?;
                    val = (val << 4) | d;
                }
                Some((val, 6))
            }
        }
        b'0'..=b'7' => {
            let mut val = (next - b'0') as u32;
            let mut len = 2;
            if let Some(&b2 @ b'0'..=b'7') = bytes.get(i + 2) {
                val = (val << 3) | (b2 - b'0') as u32;
                len = 3;
                if next <= b'3' {
                    if let Some(&b3 @ b'0'..=b'7') = bytes.get(i + 3) {
                        val = (val << 3) | (b3 - b'0') as u32;
                        len = 4;
                    }
                }
            }
            Some((val, len))
        }
        b'\n' => Some((u32::MAX, 2)), // line continuation (ignored)
        b'\r' => {
            if bytes.get(i + 2) == Some(&b'\n') {
                Some((u32::MAX, 3))
            } else {
                Some((u32::MAX, 2))
            }
        }
        0xE2 if bytes.get(i + 2) == Some(&0x80)
            && matches!(bytes.get(i + 3), Some(0xA8 | 0xA9)) =>
        {
            Some((u32::MAX, 4))
        }
        b'n' | b'r' | b't' | b'b' | b'f' | b'v' => Some((0, 2)),
        other => Some((other as u32, 2)),
    }
}

/// Fast, zero-false-negative prefilter for whether `source` could contain a JS string or template
/// literal decoding to `"enable_i18n"` (including `\x69`, `\u0069`, `\u{69}`, octal, identity, and
/// line-continuation escapes) without triggering on ordinary `\n`/`\"` escapes in huge bundles.
fn may_contain_enable_i18n_literal(source: &str) -> bool {
    const TARGET: &[u8; 11] = b"enable_i18n";
    const PI: [usize; 11] = [0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0];
    if source.contains("enable_i18n") {
        return true;
    }
    if !source.contains('\\') {
        return false;
    }
    let bytes = source.as_bytes();
    let mut i = 0usize;
    let mut matched = 0usize;
    while i < bytes.len() {
        let (ch, step) = if bytes[i] == b'\\' {
            match decode_js_escape_char(bytes, i) {
                Some((u32::MAX, s)) => {
                    i += s;
                    continue;
                }
                Some((val, s)) => (val, s),
                None => (b'\\' as u32, 1),
            }
        } else {
            (bytes[i] as u32, 1)
        };
        while matched > 0 && ch != TARGET[matched] as u32 {
            matched = PI[matched - 1];
        }
        if ch == TARGET[matched] as u32 {
            matched += 1;
            if matched == TARGET.len() {
                return true;
            }
        }
        i += step;
    }
    false
}

fn finalize_enable_i18n_gate_visitor(
    source: &str,
    mut visitor: EnableI18nGateVisitor<'_, '_>,
) -> (EnableI18nGateScan, String) {
    let total_keys = visitor.all_key_spans.len();
    if total_keys == 0 {
        return (EnableI18nGateScan::default(), source.to_string());
    }
    let ambiguous_count = visitor
        .all_key_spans
        .iter()
        .filter(|span| {
            !visitor.recognized_key_spans.contains(*span)
                && !visitor.proven_non_gate_spans.contains(*span)
        })
        .count();
    if ambiguous_count > 0 {
        return (
            EnableI18nGateScan {
                recognized_count: visitor.recognized_count,
                changed_count: 0,
                ambiguous_count,
            },
            source.to_string(),
        );
    }
    if visitor.edits.is_empty() {
        return (
            EnableI18nGateScan {
                recognized_count: visitor.recognized_count,
                changed_count: 0,
                ambiguous_count: 0,
            },
            source.to_string(),
        );
    }

    visitor.edits.sort_by_key(|(start, end, _)| (*start, *end));
    let mut out = String::with_capacity(source.len() + 16);
    let mut cursor = 0usize;
    for (start, end, rep) in visitor.edits {
        if start < cursor {
            continue;
        }
        out.push_str(&source[cursor..start]);
        out.push_str(rep);
        cursor = end;
    }
    out.push_str(&source[cursor..]);
    (
        EnableI18nGateScan {
            recognized_count: visitor.recognized_count,
            changed_count: visitor.changed_count,
            ambiguous_count: 0,
        },
        out,
    )
}

/// AST-verified rewrite of Statsig `get("enable_i18n", false)` / `get("enable_i18n", !1)`
/// fallbacks. Strictly ignores comments, help/log strings containing `"enable_i18n"` as a
/// substring, and proven non-gate `.get(...)` receivers (e.g. mutating caches or built-in maps),
/// while rejecting unrecognized/ambiguous calls such as `forget("enable_i18n", false)`.
pub fn patch_enable_i18n_gate_ast(source: &str) -> (EnableI18nGateScan, String) {
    if !may_contain_enable_i18n_literal(source) {
        return (EnableI18nGateScan::default(), source.to_string());
    }
    let allocator = Allocator::default();
    let Some(program) = parse_js(&allocator, source) else {
        if source.contains("enable_i18n") {
            return (
                EnableI18nGateScan {
                    recognized_count: 0,
                    changed_count: 0,
                    ambiguous_count: 1,
                },
                source.to_string(),
            );
        }
        return (EnableI18nGateScan::default(), source.to_string());
    };

    let mut visitor = EnableI18nGateVisitor::new(source);
    visitor.scan_program(&program);
    finalize_enable_i18n_gate_visitor(source, visitor)
}

/// Archive-aware AST rewrite of Statsig `enable_i18n` gate fallbacks across all writable modules.
/// Resolves cross-module `require(...)` / ESM `import` / `createRequire(...)` receivers via the
/// shared `ArchiveModuleIndex` so non-gate caches imported from sibling modules or `node_modules/`
/// are classified accurately (and omitted/unpacked imports fail closed), while escaped string
/// literals such as `"enable_\x6918n"` are discovered without raw substring prefiltering.
pub fn patch_enable_i18n_gate_modules_ast(
    modules: &[ArchiveJsModule],
    package_jsons: &BTreeMap<String, String>,
    limits: &ArchiveAnalysisLimits,
) -> Vec<(EnableI18nGateScan, String)> {
    let mut results: Vec<(EnableI18nGateScan, String)> = modules
        .iter()
        .map(|m| (EnableI18nGateScan::default(), m.source.clone()))
        .collect();

    // Fast path: check which writable modules could possibly contain an `enable_i18n` literal
    // (including escaped string/template literals like `"enable_\x6918n"`).
    let mut candidate_writable: Vec<usize> = Vec::new();
    for (idx, m) in modules.iter().enumerate() {
        if !m.read_only && may_contain_enable_i18n_literal(&m.source) {
            candidate_writable.push(idx);
        }
    }
    if candidate_writable.is_empty() {
        return results;
    }

    // Build shared archive index once for cross-module receiver resolution.
    let mut index = ArchiveModuleIndex::new(false);
    for m in modules {
        index.add_file(&m.relative_path);
    }
    for (pkg_path, raw) in package_jsons {
        index.add_package_json(pkg_path, raw);
    }
    for omitted_pkg_json in &limits.omitted_package_jsons {
        index.add_omitted_package_json(omitted_pkg_json, "omitted_package_json");
    }
    for omitted_path in &limits.omitted_readonly_paths {
        index.add_omitted_path(omitted_path, "omitted_readonly");
    }
    for omitted_pkg in &limits.omitted_readonly_pkgs {
        index.add_omitted_package(omitted_pkg, "omitted_package");
    }

    // Pass 0: classify each module's exported gate/non-gate receivers using a reverse-dependency
    // worklist so arbitrarily deep CJS/ESM barrel chains (128+, 500+ hops) converge in O(E) time.
    // If a pathological graph ever hits the visit budget without converging, every unstabilized
    // module and its transitive dependents are explicitly marked `Ambiguous` (fail-closed) so
    // unproven cross-file receivers can NEVER be granted write permission.
    let mut module_exports: HashMap<String, ModuleGateExports> = HashMap::new();
    let norm_paths: Vec<String> = modules
        .iter()
        .map(|m| normalize_archive_rel_path(&m.relative_path))
        .collect();
    let mut dependents: HashMap<String, Vec<usize>> = HashMap::new();
    let mut worklist: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
    let mut in_worklist: HashSet<usize> = HashSet::new();

    let allocator = Allocator::default();
    let parsed: Vec<Option<Program<'_>>> = modules
        .iter()
        .map(|m| parse_js_for_path(&allocator, &m.relative_path, &m.source))
        .collect();

    for (idx, m) in modules.iter().enumerate() {
        let Some(program) = parsed[idx].as_ref() else {
            continue;
        };
        let rel = &norm_paths[idx];
        let dir = rel
            .rsplit_once('/')
            .map(|(d, _)| d.to_owned())
            .unwrap_or_default();
        let ctx = GateArchiveContext {
            current_dir: dir,
            index: &index,
            module_exports: &module_exports,
        };
        let mut v = EnableI18nGateVisitor::new_with_archive(&m.source, Some(&ctx));
        v.collect_module_exports(program);
        for target in v.imported_targets.into_inner() {
            let list = dependents.entry(target).or_default();
            if !list.contains(&idx) {
                list.push(idx);
            }
        }
        if v.exported != ModuleGateExports::default() {
            module_exports.insert(rel.clone(), v.exported);
            if in_worklist.insert(idx) {
                worklist.push_back(idx);
            }
        }
    }

    // Seed worklist with all dependents of modules that produced exports in pass 0.
    let initial_changed: Vec<usize> = worklist.drain(..).collect();
    in_worklist.clear();
    for changed_idx in initial_changed {
        if let Some(deps) = dependents.get(&norm_paths[changed_idx]) {
            for &dep_idx in deps {
                if in_worklist.insert(dep_idx) {
                    worklist.push_back(dep_idx);
                }
            }
        }
    }

    let max_visits = modules.len().saturating_mul(16).max(256);
    let mut visits = 0usize;
    while let Some(idx) = worklist.pop_front() {
        in_worklist.remove(&idx);
        if visits >= max_visits {
            worklist.push_front(idx);
            in_worklist.insert(idx);
            break;
        }
        visits += 1;
        let m = &modules[idx];
        let Some(program) = parsed[idx].as_ref() else {
            continue;
        };
        let rel = &norm_paths[idx];
        let dir = rel
            .rsplit_once('/')
            .map(|(d, _)| d.to_owned())
            .unwrap_or_default();
        let prev_exp = module_exports.get(rel).cloned().unwrap_or_default();
        let ctx = GateArchiveContext {
            current_dir: dir,
            index: &index,
            module_exports: &module_exports,
        };
        let mut v = EnableI18nGateVisitor::new_with_archive(&m.source, Some(&ctx));
        v.collect_module_exports(program);
        for target in v.imported_targets.into_inner() {
            let list = dependents.entry(target).or_default();
            if !list.contains(&idx) {
                list.push(idx);
            }
        }
        if v.exported != prev_exp {
            module_exports.insert(rel.clone(), v.exported);
            if let Some(deps) = dependents.get(rel) {
                for &dep_idx in deps {
                    if in_worklist.insert(dep_idx) {
                        worklist.push_back(dep_idx);
                    }
                }
            }
        }
    }

    // Fail closed if propagation budget was exhausted: poison all unconverged modules and their
    // transitive dependents as `Ambiguous` so no unconverged receiver is ever patched.
    let mut unconverged_modules: HashSet<usize> = HashSet::new();
    while let Some(idx) = worklist.pop_front() {
        if !unconverged_modules.insert(idx) {
            continue;
        }
        let rel = &norm_paths[idx];
        let entry = module_exports.entry(rel.clone()).or_default();
        entry.cjs_or_default_receiver = GateReceiverKind::Ambiguous;
        entry.cjs_or_default_callable = GateReceiverKind::Ambiguous;
        entry.cjs_or_default_class = GateReceiverKind::Ambiguous;
        entry.cjs_or_default_factory = GateReceiverKind::Ambiguous;
        for v in entry.named_receivers.values_mut() {
            *v = GateReceiverKind::Ambiguous;
        }
        for v in entry.named_callables.values_mut() {
            *v = GateReceiverKind::Ambiguous;
        }
        for v in entry.named_classes.values_mut() {
            *v = GateReceiverKind::Ambiguous;
        }
        for v in entry.named_factories.values_mut() {
            *v = GateReceiverKind::Ambiguous;
        }
        if let Some(deps) = dependents.get(rel) {
            for &dep_idx in deps {
                if !unconverged_modules.contains(&dep_idx) {
                    worklist.push_back(dep_idx);
                }
            }
        }
    }

    // Final pass: scan and patch every candidate writable module with full cross-module context.
    for idx in candidate_writable {
        let m = &modules[idx];
        if unconverged_modules.contains(&idx) {
            results[idx].0 = EnableI18nGateScan {
                recognized_count: 0,
                changed_count: 0,
                ambiguous_count: 1,
            };
            continue;
        }
        let Some(program) = parsed[idx].as_ref() else {
            if m.source.contains("enable_i18n") {
                results[idx].0 = EnableI18nGateScan {
                    recognized_count: 0,
                    changed_count: 0,
                    ambiguous_count: 1,
                };
            }
            continue;
        };
        let rel = &norm_paths[idx];
        let dir = rel
            .rsplit_once('/')
            .map(|(d, _)| d.to_owned())
            .unwrap_or_default();
        let ctx = GateArchiveContext {
            current_dir: dir,
            index: &index,
            module_exports: &module_exports,
        };
        let mut visitor = EnableI18nGateVisitor::new_with_archive(&m.source, Some(&ctx));
        visitor.scan_program(program);
        results[idx] = finalize_enable_i18n_gate_visitor(&m.source, visitor);
    }

    results
}

/// Parse JS source with `oxc_parser` and safely replace only confirmed UI string literals
/// present in `dictionary`, preserving exact original byte spans for untouched code and
/// leaving unknown/ambiguous string roles AND any UI property values that flow into lookup/
/// comparison/reflection keys untouched.
pub fn patch_js_menu_literals_with_options(
    source: &str,
    dictionary: &BTreeMap<String, String>,
    options: &JsPatchOptions<'_>,
) -> (JsLiteralPatchStats, String) {
    if dictionary.is_empty() || source.is_empty() {
        return (JsLiteralPatchStats::default(), source.to_string());
    }

    let allocator = Allocator::default();
    let Some(program) = parse_js(&allocator, source) else {
        return (JsLiteralPatchStats::default(), source.to_string());
    };

    let dictionary = index_literals(dictionary);
    let mut patcher = AstPatcher::new(source, &dictionary, options);
    patcher.visit_program(&program);

    // Only pay for whole-module key-taint dataflow analysis when at least one translatable
    // UI candidate was found in this module.
    let has_translate_candidate = patcher
        .decisions
        .values()
        .any(|d| matches!(d, SpanDecision::Translate(_)));
    if has_translate_candidate {
        let tainted_spans = KeyTaintAnalyzer::analyze(&program);
        for span in tainted_spans {
            if let Some(decision) = patcher.decisions.get_mut(&span) {
                if matches!(decision, SpanDecision::Translate(_)) {
                    *decision = SpanDecision::ProtectedTrap;
                }
            }
        }
    }

    let (stats, edits) = patcher.finalize();

    if edits.is_empty() {
        return (stats, source.to_string());
    }

    let mut out = String::with_capacity(source.len() + 64);
    let mut cursor = 0usize;
    for (start, end, replacement) in edits {
        if start < cursor {
            continue;
        }
        out.push_str(&source[cursor..start]);
        out.push_str(&replacement);
        cursor = end;
    }
    out.push_str(&source[cursor..]);
    (stats, out)
}

/// Archive module descriptor for [`patch_js_modules_with_archive_context`].
#[derive(Debug, Clone)]
pub struct ArchiveJsModule {
    pub relative_path: String,
    pub source: String,
    /// Read-only context modules (such as `node_modules/` dependencies) participate in whole-archive
    /// key-taint & module-graph analysis so app operation keys consumed by third-party packages are
    /// protected, while the third-party file itself is never patched.
    pub read_only: bool,
}

/// Result of linear-time zero-AST import confinement scanning on an over-budget read-only JS file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverBudgetReadonlyScan {
    /// Every module loader reference in the file is a static literal specifier `(spec, is_esm)`,
    /// and no dynamic loader/reflection/global/eval/module-introspection primitives appear outside
    /// comments and strings.
    BoundedStaticImports(Vec<(String, bool)>),
    /// The file contains dynamic loading or unprovable introspection; callers must fail closed.
    Unbounded,
}

/// Linear-time O(N) zero-AST JavaScript token scanner for over-budget packed read-only files
/// (e.g. `node_modules/` bundles > 2 MiB with large comment blocks or static imports).
/// Properly skips `//` and `/* */` comments, single/double-quoted strings, template literals
/// (while still scanning `${...}` interpolations!), and regex literals.
pub fn scan_over_budget_readonly_imports(source: &str) -> OverBudgetReadonlyScan {
    #[derive(Clone, PartialEq, Eq)]
    enum Tok {
        Ident(String),
        Str(String),
        Punct(u8),
        Other,
    }

    let bytes = source.as_bytes();
    let len = bytes.len();
    let mut i = 0usize;
    let mut regex_allowed = true;
    let mut tmpl_brace_stack: Vec<usize> = Vec::new();
    let mut brace_depth = 0usize;
    let mut tokens: Vec<Tok> = Vec::new();
    let mut specs: Vec<(String, bool)> = Vec::new();

    let is_ident_start = |b: u8| b.is_ascii_alphabetic() || b == b'_' || b == b'$' || b >= 0x80;
    let is_ident_cont = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80;

    let read_quoted = |bytes: &[u8], start: usize, quote: u8| -> Option<(String, usize)> {
        let mut p = start + 1;
        let mut out = String::new();
        while p < bytes.len() {
            let b = bytes[p];
            if b == b'\\' {
                if p + 1 >= bytes.len() {
                    return None;
                }
                let esc = bytes[p + 1];
                match esc {
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'\\' => out.push('\\'),
                    b'\'' => out.push('\''),
                    b'"' => out.push('"'),
                    b'`' => out.push('`'),
                    b'\n' => {}
                    b'\r' => {
                        if p + 2 < bytes.len() && bytes[p + 2] == b'\n' {
                            p += 1;
                        }
                    }
                    b'x' | b'u' => {
                        // Bail to conservative Unbounded if a loader string uses hex/unicode escapes
                        // that could hide a specifier.
                        return None;
                    }
                    other => out.push(other as char),
                }
                p += 2;
                continue;
            }
            if b == quote {
                return Some((out, p + 1));
            }
            if b == b'\n' || b == b'\r' {
                return None;
            }
            if b < 0x80 {
                out.push(b as char);
                p += 1;
            } else {
                let s = std::str::from_utf8(&bytes[p..]).ok()?;
                let ch = s.chars().next()?;
                out.push(ch);
                p += ch.len_utf8();
            }
        }
        None
    };

    // Only keep a compact sliding token buffer to inspect `require`/`import`/`export`/`module`
    // patterns without accumulating millions of tokens on giant bundles.
    while i < len {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Comments (`//` and `/* ... */`).
        if b == b'/' && i + 1 < len {
            if bytes[i + 1] == b'/' {
                i += 2;
                while i < len && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
                continue;
            }
            if bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < len && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                if i + 1 >= len {
                    return OverBudgetReadonlyScan::Unbounded;
                }
                i += 2;
                continue;
            }
            // Regex literal when `/` appears in expression-start position.
            if regex_allowed {
                i += 1;
                let mut in_class = false;
                while i < len {
                    let rb = bytes[i];
                    if rb == b'\\' {
                        i += 2;
                        continue;
                    }
                    if rb == b'[' {
                        in_class = true;
                    } else if rb == b']' {
                        in_class = false;
                    } else if rb == b'/' && !in_class {
                        i += 1;
                        while i < len && bytes[i].is_ascii_alphabetic() {
                            i += 1;
                        }
                        break;
                    } else if rb == b'\n' || rb == b'\r' {
                        return OverBudgetReadonlyScan::Unbounded;
                    }
                    i += 1;
                }
                tokens.push(Tok::Other);
                regex_allowed = false;
                continue;
            }
        }
        // Quoted strings.
        if b == b'\'' || b == b'"' {
            let Some((s, next_i)) = read_quoted(bytes, i, b) else {
                return OverBudgetReadonlyScan::Unbounded;
            };
            i = next_i;
            tokens.push(Tok::Str(s));
            regex_allowed = false;
            continue;
        }
        // Template literals (static plain template or interpolated `${...}`).
        if b == b'`' {
            let mut p = i + 1;
            let mut plain = String::new();
            let mut is_plain = true;
            while p < len {
                let tb = bytes[p];
                if tb == b'\\' {
                    if p + 1 >= len {
                        return OverBudgetReadonlyScan::Unbounded;
                    }
                    if matches!(bytes[p + 1], b'x' | b'u') {
                        return OverBudgetReadonlyScan::Unbounded;
                    }
                    plain.push(bytes[p + 1] as char);
                    p += 2;
                    continue;
                }
                if tb == b'$' && p + 1 < len && bytes[p + 1] == b'{' {
                    is_plain = false;
                    brace_depth += 1;
                    tmpl_brace_stack.push(brace_depth);
                    p += 2;
                    break;
                }
                if tb == b'`' {
                    p += 1;
                    break;
                }
                if tb < 0x80 {
                    plain.push(tb as char);
                    p += 1;
                } else {
                    let Ok(s) = std::str::from_utf8(&bytes[p..]) else {
                        return OverBudgetReadonlyScan::Unbounded;
                    };
                    let Some(ch) = s.chars().next() else {
                        return OverBudgetReadonlyScan::Unbounded;
                    };
                    plain.push(ch);
                    p += ch.len_utf8();
                }
            }
            i = p;
            if is_plain {
                tokens.push(Tok::Str(plain));
                regex_allowed = false;
            } else {
                tokens.push(Tok::Other);
                regex_allowed = true;
            }
            continue;
        }
        // Resume template literal after matching `}` of `${...}`.
        if b == b'}' {
            if tmpl_brace_stack.last().copied() == Some(brace_depth) {
                tmpl_brace_stack.pop();
                brace_depth = brace_depth.saturating_sub(1);
                let mut p = i + 1;
                while p < len {
                    let tb = bytes[p];
                    if tb == b'\\' {
                        p += 2;
                        continue;
                    }
                    if tb == b'$' && p + 1 < len && bytes[p + 1] == b'{' {
                        brace_depth += 1;
                        tmpl_brace_stack.push(brace_depth);
                        p += 2;
                        break;
                    }
                    if tb == b'`' {
                        p += 1;
                        break;
                    }
                    p += 1;
                }
                i = p;
                tokens.push(Tok::Other);
                regex_allowed = false;
                continue;
            }
            brace_depth = brace_depth.saturating_sub(1);
            tokens.push(Tok::Punct(b'}'));
            regex_allowed = true;
            i += 1;
            continue;
        }
        if b == b'{' {
            brace_depth += 1;
            tokens.push(Tok::Punct(b'{'));
            regex_allowed = true;
            i += 1;
            continue;
        }
        // Identifiers / keywords.
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < len && is_ident_cont(bytes[i]) {
                i += 1;
            }
            let Ok(word) = std::str::from_utf8(&bytes[start..i]) else {
                return OverBudgetReadonlyScan::Unbounded;
            };
            let prev_is_dot = matches!(tokens.last(), Some(Tok::Punct(b'.')));
            if !prev_is_dot
                && matches!(
                    word,
                    "eval"
                        | "Function"
                        | "globalThis"
                        | "global"
                        | "window"
                        | "self"
                        | "Reflect"
                        | "Proxy"
                        | "process"
                        | "arguments"
                        | "createRequire"
                        | "getBuiltinModule"
                )
            {
                return OverBudgetReadonlyScan::Unbounded;
            }
            if prev_is_dot && matches!(word, "createRequire" | "getBuiltinModule" | "dlopen") {
                return OverBudgetReadonlyScan::Unbounded;
            }
            regex_allowed = matches!(
                word,
                "return"
                    | "throw"
                    | "case"
                    | "delete"
                    | "void"
                    | "typeof"
                    | "in"
                    | "instanceof"
                    | "new"
                    | "of"
                    | "yield"
                    | "await"
                    | "else"
                    | "do"
            );
            tokens.push(Tok::Ident(word.to_owned()));
            continue;
        }
        // Numbers.
        if b.is_ascii_digit() {
            i += 1;
            while i < len
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'_')
            {
                i += 1;
            }
            tokens.push(Tok::Other);
            regex_allowed = false;
            continue;
        }
        // Single-byte punctuation / operators.
        tokens.push(Tok::Punct(b));
        regex_allowed = !matches!(b, b')' | b']');
        i += 1;
    }

    // Validate every loader & module reference in the token stream.
    let n = tokens.len();
    let mut k = 0usize;
    while k < n {
        let prev_is_dot = k > 0 && tokens[k - 1] == Tok::Punct(b'.');
        match &tokens[k] {
            Tok::Ident(w) if !prev_is_dot && w == "require" => {
                // Only `require("literal")` is statically bounded (and loading `node:module`
                // can fabricate dynamic loaders via `createRequire` / `_load`, so fail closed).
                if k + 3 < n
                    && tokens[k + 1] == Tok::Punct(b'(')
                    && tokens[k + 3] == Tok::Punct(b')')
                {
                    if let Tok::Str(spec) = &tokens[k + 2] {
                        if matches!(spec.as_str(), "module" | "node:module") {
                            return OverBudgetReadonlyScan::Unbounded;
                        }
                        specs.push((spec.clone(), false));
                        k += 4;
                        continue;
                    }
                }
                return OverBudgetReadonlyScan::Unbounded;
            }
            Tok::Ident(w) if !prev_is_dot && w == "module" => {
                // Only `module.exports` is allowed; `module.require`, `module.constructor`,
                // `module.parent`, `module.children`, or bare `module` escape are Unbounded.
                let ok_exports = k + 2 < n
                    && tokens[k + 1] == Tok::Punct(b'.')
                    && matches!(&tokens[k + 2], Tok::Ident(p) if p == "exports");
                if !ok_exports {
                    return OverBudgetReadonlyScan::Unbounded;
                }
                k += 3;
                continue;
            }
            Tok::Ident(w) if !prev_is_dot && w == "import" => {
                // Dynamic `import("literal")`:
                if k + 1 < n && tokens[k + 1] == Tok::Punct(b'(') {
                    if k + 3 < n && tokens[k + 3] == Tok::Punct(b')') {
                        if let Tok::Str(spec) = &tokens[k + 2] {
                            if matches!(spec.as_str(), "module" | "node:module") {
                                return OverBudgetReadonlyScan::Unbounded;
                            }
                            specs.push((spec.clone(), true));
                            k += 4;
                            continue;
                        }
                    }
                    return OverBudgetReadonlyScan::Unbounded;
                }
                // Side-effect `import "literal"`:
                if k + 1 < n {
                    if let Tok::Str(spec) = &tokens[k + 1] {
                        if matches!(spec.as_str(), "module" | "node:module") {
                            return OverBudgetReadonlyScan::Unbounded;
                        }
                        specs.push((spec.clone(), true));
                        k += 2;
                        continue;
                    }
                }
                // `import ... from "literal"`:
                let mut scan = k + 1;
                let mut found = false;
                while scan + 1 < n && scan < k + 256 {
                    if matches!(&tokens[scan], Tok::Ident(fw) if fw == "from") {
                        if let Tok::Str(spec) = &tokens[scan + 1] {
                            if matches!(spec.as_str(), "module" | "node:module") {
                                return OverBudgetReadonlyScan::Unbounded;
                            }
                            specs.push((spec.clone(), true));
                            k = scan + 2;
                            found = true;
                            break;
                        }
                    }
                    scan += 1;
                }
                if !found {
                    return OverBudgetReadonlyScan::Unbounded;
                }
                continue;
            }
            Tok::Ident(w) if !prev_is_dot && w == "export" => {
                // Check for `export ... from "literal"` (re-export).
                if k + 1 < n
                    && (tokens[k + 1] == Tok::Punct(b'*') || tokens[k + 1] == Tok::Punct(b'{'))
                {
                    let mut scan = k + 1;
                    let mut depth = 0usize;
                    while scan < n && scan < k + 256 {
                        match &tokens[scan] {
                            Tok::Punct(b'{') => depth += 1,
                            Tok::Punct(b'}') => depth = depth.saturating_sub(1),
                            Tok::Ident(fw) if depth == 0 && fw == "from" => {
                                if scan + 1 < n {
                                    if let Tok::Str(spec) = &tokens[scan + 1] {
                                        if matches!(spec.as_str(), "module" | "node:module") {
                                            return OverBudgetReadonlyScan::Unbounded;
                                        }
                                        specs.push((spec.clone(), true));
                                        k = scan + 2;
                                        break;
                                    }
                                }
                                return OverBudgetReadonlyScan::Unbounded;
                            }
                            Tok::Punct(b';') if depth == 0 => break,
                            _ => {}
                        }
                        scan += 1;
                    }
                }
            }
            _ => {}
        }
        k += 1;
    }

    OverBudgetReadonlyScan::BoundedStaticImports(specs)
}

/// Read-only loading omissions reported by an ASAR adapter so
/// [`patch_js_modules_with_archive_context_and_limits`] can fail closed on app exports whenever
/// a referenced third-party package, unpacked consumer, or `package.json` was omitted.
#[derive(Debug, Clone, Default)]
pub struct ArchiveAnalysisLimits {
    pub omitted_readonly_pkgs: HashSet<String>,
    pub omitted_readonly_paths: HashSet<String>,
    pub omitted_package_jsons: HashSet<String>,
    pub bounded_omitted_imports: HashMap<String, Vec<(String, bool)>>,
    pub has_unloaded_nm_for_dynamic: bool,
    pub degraded_reasons: Vec<String>,
}

/// Output of archive-wide JS localization including degradation metadata for callers.
#[derive(Debug, Clone)]
pub struct ArchivePatchReport {
    pub results: Vec<(JsLiteralPatchStats, String)>,
    pub conservative_export_protection: bool,
}

/// AST-extracted package hints, explicit static import/require edges `(spec, is_esm)`, and
/// dynamic-loader indicator for demand-loading read-only archive files.
#[derive(Debug, Clone, Default)]
pub struct ModuleLoaderHints {
    pub packages: Vec<String>,
    pub explicit_specs: Vec<(String, bool)>,
    pub has_dynamic_loader: bool,
}

#[derive(Default)]
struct LoaderHintVisitor {
    collect_packages: bool,
    const_strings: HashMap<String, Option<String>>,
    create_require_vars: HashSet<String>,
    seen_pkgs: HashSet<String>,
    packages: Vec<String>,
    seen_explicit: HashSet<(String, bool)>,
    explicit_specs: Vec<(String, bool)>,
    has_dynamic_loader: bool,
}

impl LoaderHintVisitor {
    fn record_spec(&mut self, spec: &str) {
        if let Some(pkg) = extract_pkg_name_from_specifier(spec) {
            if self.seen_pkgs.insert(pkg.clone()) {
                self.packages.push(pkg);
            }
        }
    }

    fn record_explicit_spec(&mut self, spec: &str, is_esm: bool) {
        if self.collect_packages {
            self.record_spec(spec);
        }
        let key = (spec.to_owned(), is_esm);
        if self.seen_explicit.insert(key.clone()) {
            self.explicit_specs.push(key);
        }
    }

    fn eval_const_str(&self, expr: &Expression<'_>) -> Option<String> {
        match unwrap_expr(expr) {
            Expression::StringLiteral(s) => s.value.as_str().map(str::to_owned),
            Expression::TemplateLiteral(t) => {
                let mut out = String::new();
                for (i, q) in t.quasis.iter().enumerate() {
                    let cooked = q.value.cooked.as_ref().and_then(|c| c.as_str())?;
                    out.push_str(cooked);
                    if let Some(e) = t.expressions.get(i) {
                        out.push_str(&self.eval_const_str(e)?);
                    }
                }
                Some(out)
            }
            Expression::BinaryExpression(b) if b.operator == BinaryOperator::Addition => {
                let l = self.eval_const_str(&b.left)?;
                let r = self.eval_const_str(&b.right)?;
                Some(format!("{l}{r}"))
            }
            Expression::Identifier(id) => self
                .const_strings
                .get(id.name.as_str())
                .and_then(|o| o.clone()),
            _ => None,
        }
    }

    fn is_loader_callee(&self, callee: &Expression<'_>) -> bool {
        let e = unwrap_expr(callee);
        if let Expression::Identifier(id) = e {
            let name = id.name.as_str();
            return name == "require" || self.create_require_vars.contains(name);
        }
        if let Some((_, prop)) = static_member_parts(e) {
            return prop == "require";
        }
        false
    }

    fn scan_stmts(&mut self, stmts: &[Statement<'_>]) {
        for s in stmts {
            self.scan_stmt(s);
        }
    }

    fn scan_stmt(&mut self, stmt: &Statement<'_>) {
        match stmt {
            Statement::ImportDeclaration(imp) => {
                if let Some(s) = imp.source.value.as_str() {
                    self.record_explicit_spec(s, true);
                }
            }
            Statement::ExportFromDeclaration(exp) => {
                if let Some(s) = exp.source.value.as_str() {
                    self.record_explicit_spec(s, true);
                }
            }
            Statement::ExportAllDeclaration(exp) => {
                if let Some(s) = exp.source.value.as_str() {
                    self.record_explicit_spec(s, true);
                }
            }
            Statement::VariableDeclaration(vd) => {
                for d in &vd.declarations {
                    if let Some(init) = &d.init {
                        let cs = self.eval_const_str(init);
                        let is_cr = matches!(
                            unwrap_expr(init),
                            Expression::CallExpression(c) if matches!(
                                unwrap_expr(&c.callee),
                                Expression::Identifier(id) if id.name.as_str() == "createRequire"
                            ) || matches!(
                                static_member_parts(&c.callee),
                                Some((_, "createRequire"))
                            )
                        );
                        if let BindingPattern::BindingIdentifier(id) = &d.id {
                            let name = id.name.as_str().to_owned();
                            if is_cr {
                                self.create_require_vars.insert(name.clone());
                            }
                            if vd.kind == VariableDeclarationKind::Const {
                                self.const_strings.insert(name, cs);
                            } else if let Some(val) = cs {
                                match self.const_strings.get(&name) {
                                    None => {
                                        self.const_strings.insert(name, Some(val));
                                    }
                                    Some(Some(prev)) if prev == &val => {}
                                    _ => {
                                        self.const_strings.insert(name, None);
                                    }
                                }
                            } else {
                                self.const_strings.insert(name, None);
                            }
                        }
                        self.scan_expr(init);
                    }
                }
            }
            Statement::ExpressionStatement(e) => self.scan_expr(&e.expression),
            Statement::BlockStatement(b) => self.scan_stmts(&b.body),
            Statement::IfStatement(i) => {
                self.scan_expr(&i.test);
                self.scan_stmt(&i.consequent);
                if let Some(a) = &i.alternate {
                    self.scan_stmt(a);
                }
            }
            Statement::ReturnStatement(r) => {
                if let Some(a) = &r.argument {
                    self.scan_expr(a);
                }
            }
            Statement::ThrowStatement(t) => self.scan_expr(&t.argument),
            Statement::SwitchStatement(sw) => {
                self.scan_expr(&sw.discriminant);
                for c in &sw.cases {
                    if let Some(t) = &c.test {
                        self.scan_expr(t);
                    }
                    self.scan_stmts(&c.consequent);
                }
            }
            Statement::WhileStatement(w) => {
                self.scan_expr(&w.test);
                self.scan_stmt(&w.body);
            }
            Statement::DoWhileStatement(dw) => {
                self.scan_stmt(&dw.body);
                self.scan_expr(&dw.test);
            }
            Statement::ForStatement(f) => {
                if let Some(init) = &f.init {
                    match init {
                        ForStatementInit::VariableDeclaration(vd) => {
                            for d in &vd.declarations {
                                if let Some(e) = &d.init {
                                    self.scan_expr(e);
                                }
                            }
                        }
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.scan_expr(e);
                            }
                        }
                    }
                }
                if let Some(t) = &f.test {
                    self.scan_expr(t);
                }
                if let Some(u) = &f.update {
                    self.scan_expr(u);
                }
                self.scan_stmt(&f.body);
            }
            Statement::ForInStatement(fi) => {
                self.scan_expr(&fi.right);
                self.scan_stmt(&fi.body);
            }
            Statement::ForOfStatement(fo) => {
                self.scan_expr(&fo.right);
                self.scan_stmt(&fo.body);
            }
            Statement::TryStatement(t) => {
                self.scan_stmts(&t.block.body);
                if let Some(h) = &t.handler {
                    self.scan_stmts(&h.body.body);
                }
                if let Some(fin) = &t.finalizer {
                    self.scan_stmts(&fin.body);
                }
            }
            Statement::LabeledStatement(l) => self.scan_stmt(&l.body),
            Statement::WithStatement(w) => {
                self.scan_expr(&w.object);
                self.scan_stmt(&w.body);
            }
            Statement::FunctionDeclaration(f) => {
                if let Some(b) = &f.body {
                    self.scan_stmts(&b.statements);
                }
            }
            Statement::ClassDeclaration(c) => self.scan_class(c),
            Statement::ExportDefaultDeclaration(exp) => match &exp.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => {
                    if let Some(b) = &f.body {
                        self.scan_stmts(&b.statements);
                    }
                }
                ExportDefaultDeclarationKind::ClassDeclaration(c) => self.scan_class(c),
                other => {
                    if let Some(e) = other.as_expression() {
                        self.scan_expr(e);
                    }
                }
            },
            Statement::ExportDeclaration(exp) => match &exp.declaration {
                Declaration::VariableDeclaration(vd) => {
                    for d in &vd.declarations {
                        if let Some(e) = &d.init {
                            self.scan_expr(e);
                        }
                    }
                }
                Declaration::FunctionDeclaration(f) => {
                    if let Some(b) = &f.body {
                        self.scan_stmts(&b.statements);
                    }
                }
                Declaration::ClassDeclaration(c) => self.scan_class(c),
                _ => {}
            },
            _ => {}
        }
    }

    fn scan_class(&mut self, c: &Class<'_>) {
        if let Some(h) = &c.heritage {
            self.scan_expr(&h.expression);
        }
        for elem in &c.body.body {
            match elem {
                ClassElement::MethodDefinition(m) => {
                    if let Some(b) = &m.value.body {
                        self.scan_stmts(&b.statements);
                    }
                }
                ClassElement::PropertyDefinition(p) => {
                    if let Some(v) = &p.value {
                        self.scan_expr(v);
                    }
                }
                ClassElement::AccessorProperty(a) => {
                    if let Some(v) = &a.value {
                        self.scan_expr(v);
                    }
                }
                ClassElement::StaticBlock(sb) => self.scan_stmts(&sb.body),
                ClassElement::TSIndexSignature(_) => {}
            }
        }
    }

    fn scan_expr(&mut self, expr: &Expression<'_>) {
        match expr {
            Expression::StringLiteral(s) if self.collect_packages => {
                if let Some(raw) = s.value.as_str() {
                    if raw.len() <= 160 {
                        self.record_spec(raw);
                    }
                }
            }
            Expression::TemplateLiteral(t) => {
                if self.collect_packages {
                    if let Some(s) = self.eval_const_str(expr) {
                        if s.len() <= 160 {
                            self.record_spec(&s);
                        }
                    }
                }
                for e in &t.expressions {
                    self.scan_expr(e);
                }
            }
            Expression::ImportExpression(imp) => {
                if let Some(spec) = self.eval_const_str(&imp.source) {
                    self.record_explicit_spec(&spec, true);
                } else {
                    self.has_dynamic_loader = true;
                }
                self.scan_expr(&imp.source);
            }
            Expression::CallExpression(call) => {
                if self.is_loader_callee(&call.callee) {
                    if call.arguments.len() == 1 {
                        if let Some(e) = call.arguments[0].as_expression() {
                            if let Some(spec) = self.eval_const_str(e) {
                                self.record_explicit_spec(&spec, false);
                            } else {
                                self.has_dynamic_loader = true;
                            }
                        } else {
                            self.has_dynamic_loader = true;
                        }
                    } else {
                        self.has_dynamic_loader = true;
                    }
                }
                self.scan_expr(&call.callee);
                for a in &call.arguments {
                    match a {
                        Argument::SpreadElement(sp) => self.scan_expr(&sp.argument),
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.scan_expr(e);
                            }
                        }
                    }
                }
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(call) => {
                    self.scan_expr(&call.callee);
                    for a in &call.arguments {
                        match a {
                            Argument::SpreadElement(sp) => self.scan_expr(&sp.argument),
                            other => {
                                if let Some(e) = other.as_expression() {
                                    self.scan_expr(e);
                                }
                            }
                        }
                    }
                }
                ChainElement::StaticMemberExpression(m) => self.scan_expr(&m.object),
                ChainElement::ComputedMemberExpression(m) => {
                    self.scan_expr(&m.object);
                    self.scan_expr(&m.expression);
                }
                ChainElement::PrivateFieldExpression(m) => self.scan_expr(&m.object),
                ChainElement::TSNonNullExpression(t) => self.scan_expr(&t.expression),
            },
            Expression::NewExpression(n) => {
                self.scan_expr(&n.callee);
                for a in &n.arguments {
                    match a {
                        Argument::SpreadElement(sp) => self.scan_expr(&sp.argument),
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.scan_expr(e);
                            }
                        }
                    }
                }
            }
            Expression::ObjectExpression(o) => {
                for pk in &o.properties {
                    match pk {
                        ObjectPropertyKind::SpreadProperty(sp) => self.scan_expr(&sp.argument),
                        ObjectPropertyKind::ObjectProperty(p) => {
                            if let Some(e) = p.key.as_expression() {
                                self.scan_expr(e);
                            }
                            self.scan_expr(&p.value);
                        }
                    }
                }
            }
            Expression::ArrayExpression(a) => {
                for el in &a.elements {
                    match el {
                        ArrayExpressionElement::SpreadElement(sp) => self.scan_expr(&sp.argument),
                        ArrayExpressionElement::Elision(_) => {}
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.scan_expr(e);
                            }
                        }
                    }
                }
            }
            Expression::StaticMemberExpression(m) => self.scan_expr(&m.object),
            Expression::ComputedMemberExpression(m) => {
                self.scan_expr(&m.object);
                self.scan_expr(&m.expression);
            }
            Expression::PrivateFieldExpression(m) => self.scan_expr(&m.object),
            Expression::BinaryExpression(b) => {
                if self.collect_packages && b.operator == BinaryOperator::Addition {
                    if let Some(s) = self.eval_const_str(expr) {
                        if s.len() <= 160 {
                            self.record_spec(&s);
                        }
                    }
                }
                self.scan_expr(&b.left);
                self.scan_expr(&b.right);
            }
            Expression::LogicalExpression(l) => {
                self.scan_expr(&l.left);
                self.scan_expr(&l.right);
            }
            Expression::ConditionalExpression(c) => {
                self.scan_expr(&c.test);
                self.scan_expr(&c.consequent);
                self.scan_expr(&c.alternate);
            }
            Expression::SequenceExpression(s) => {
                for e in &s.expressions {
                    self.scan_expr(e);
                }
            }
            Expression::UnaryExpression(u) => self.scan_expr(&u.argument),
            Expression::AssignmentExpression(a) => {
                if let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left {
                    self.const_strings.insert(id.name.as_str().to_owned(), None);
                }
                self.scan_expr(&a.right);
            }
            Expression::ParenthesizedExpression(p) => self.scan_expr(&p.expression),
            Expression::AwaitExpression(a) => self.scan_expr(&a.argument),
            Expression::YieldExpression(y) => {
                if let Some(a) = &y.argument {
                    self.scan_expr(a);
                }
            }
            Expression::ArrowFunctionExpression(f) => match &f.body {
                ArrowFunctionBody::FunctionBody(body) => self.scan_stmts(&body.statements),
                other => {
                    if let Some(e) = other.as_expression() {
                        self.scan_expr(e);
                    }
                }
            },
            Expression::FunctionExpression(f) => {
                if let Some(b) = &f.body {
                    self.scan_stmts(&b.statements);
                }
            }
            Expression::ClassExpression(c) => self.scan_class(c),
            Expression::TSAsExpression(t) => self.scan_expr(&t.expression),
            Expression::TSSatisfiesExpression(t) => self.scan_expr(&t.expression),
            Expression::TSNonNullExpression(t) => self.scan_expr(&t.expression),
            Expression::TSTypeAssertion(t) => self.scan_expr(&t.expression),
            Expression::TSInstantiationExpression(t) => self.scan_expr(&t.expression),
            _ => {}
        }
    }
}

/// AST-based extractor for npm package names referenced via bare specifiers, relative
/// `./node_modules/<pkg>` paths, static template literals, or immutable constant string
/// concatenation (`const k = 'rea' + 'der'; require(k)`), plus a dynamic-loader flag.
pub fn extract_module_loader_hints(source: &str) -> ModuleLoaderHints {
    if source.is_empty() {
        return ModuleLoaderHints::default();
    }
    let allocator = Allocator::default();
    let program = parse_js(&allocator, source);
    loader_hints(source, program.as_ref())
}

/// When every package has already been loaded, only explicit edges can
/// bring in more files. Keep the same traversal and constant tracking but
/// skip guessing package names from ordinary literals and concatenations.
fn explicit_loader_specs(program: Option<&Program<'_>>) -> Vec<(String, bool)> {
    let mut visitor = LoaderHintVisitor::default();
    if let Some(program) = program {
        visitor.scan_stmts(&program.body);
    }
    // As in loader_hints, syntax fallback never synthesizes explicit edges.
    visitor.explicit_specs
}

fn loader_hints(source: &str, program: Option<&Program<'_>>) -> ModuleLoaderHints {
    if let Some(program) = program {
        let mut visitor = LoaderHintVisitor {
            collect_packages: true,
            ..LoaderHintVisitor::default()
        };
        visitor.scan_stmts(&program.body);
        return ModuleLoaderHints {
            packages: visitor.packages,
            explicit_specs: visitor.explicit_specs,
            has_dynamic_loader: visitor.has_dynamic_loader,
        };
    }
    // Syntax fallback: scan string/template literals and flag dynamic loader conservatively.
    let mut pkgs = Vec::new();
    let mut seen = HashSet::new();
    let bytes = source.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let q = bytes[i];
        if q == b'"' || q == b'\'' || q == b'`' {
            let start = i + 1;
            i = start;
            while i < bytes.len() && bytes[i] != q && bytes[i] != b'\n' && bytes[i] != b'\r' {
                if bytes[i] == b'\\' {
                    i += 2;
                } else {
                    i += 1;
                }
            }
            if i < bytes.len() && bytes[i] == q && i > start && i - start <= 160 {
                if let Ok(lit) = std::str::from_utf8(&bytes[start..i]) {
                    if let Some(pkg) = extract_pkg_name_from_specifier(lit) {
                        if seen.insert(pkg.clone()) {
                            pkgs.push(pkg);
                        }
                    }
                }
            }
        }
        i += 1;
    }
    ModuleLoaderHints {
        packages: pkgs,
        explicit_specs: Vec::new(),
        has_dynamic_loader: true,
    }
}

/// Extract npm package names referenced via `require(...)`, `from "..."`, or `import(...)`
/// (including relative `./node_modules/<pkg>`, static templates, and constant string variables)
/// so ASAR adapters can demand-load referenced `node_modules/` packages in large archives.
pub fn extract_bare_package_hints(source: &str) -> Vec<String> {
    extract_module_loader_hints(source).packages
}

fn collect_ordered_json_strings(val: &OrderedJson, out: &mut Vec<String>) {
    match val {
        OrderedJson::String(s) => out.push(s.clone()),
        OrderedJson::Array(arr) => {
            for item in arr {
                collect_ordered_json_strings(item, out);
            }
        }
        OrderedJson::Object(entries) => {
            for (_, v) in entries {
                collect_ordered_json_strings(v, out);
            }
        }
        _ => {}
    }
}

/// Reorder candidate `node_modules/` file paths so each package's `"main"` / `"exports"`
/// entrypoints and root `index.*` files are loaded BEFORE sibling files when enforcing a file cap.
pub fn prioritize_nm_candidates(
    candidates: &mut [(String, usize)],
    package_jsons_raw: &BTreeMap<String, String>,
) {
    let mut entrypoints: HashSet<String> = HashSet::new();
    for (raw_path, text) in package_jsons_raw {
        let norm_pkg = normalize_archive_rel_path(raw_path);
        if crate::js_module_resolver::node_modules_suffix(&norm_pkg).is_none() {
            continue;
        }
        let dir = norm_pkg.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let Some(parsed) = OrderedJson::parse(text) else {
            continue;
        };
        let mut targets: Vec<String> = Vec::new();
        if let Some(main) = parsed.get("main").and_then(|v| v.as_str()) {
            targets.push(main.to_owned());
        }
        if let Some(exports) = parsed.get("exports") {
            collect_ordered_json_strings(exports, &mut targets);
        }
        for t in targets {
            if t.contains('*') {
                continue;
            }
            if let Some(joined) = join_archive_path(dir, &t) {
                let lower = joined.to_ascii_lowercase();
                entrypoints.insert(lower.clone());
                for ext in [
                    ".js",
                    ".cjs",
                    ".mjs",
                    "/index.js",
                    "/index.cjs",
                    "/index.mjs",
                ] {
                    entrypoints.insert(format!("{lower}{ext}"));
                }
            }
        }
    }

    let rank = |rel: &str| -> u8 {
        let norm = normalize_archive_rel_path(rel).to_ascii_lowercase();
        if entrypoints.contains(&norm) {
            return 0;
        }
        if let Some(after_nm) = crate::js_module_resolver::node_modules_suffix(&norm) {
            let segs: Vec<&str> = after_nm.split('/').filter(|s| !s.is_empty()).collect();
            let depth = if segs.first().is_some_and(|s| s.starts_with('@')) {
                3
            } else {
                2
            };
            if segs.len() == depth
                && matches!(
                    segs.last().copied(),
                    Some("index.js" | "index.cjs" | "index.mjs")
                )
            {
                return 1;
            }
        }
        2
    };

    // Rank normalizes the path and looks up package metadata. Compute it once
    // per candidate while preserving lexical order within each priority.
    candidates.sort_by(|(a, _), (b, _)| a.cmp(b));
    candidates.sort_by_cached_key(|(path, _)| rank(path));
}

/// Parse a whole-archive set of JS modules with `package.json` metadata, optional read-only
/// `node_modules/` consumers, and explicit omission metadata, returning both patched outputs and
/// whether unbounded omission forced conservative export protection.
pub fn patch_js_modules_with_archive_context_report(
    modules: &[ArchiveJsModule],
    package_jsons_raw: &BTreeMap<String, String>,
    dictionary: &BTreeMap<String, String>,
    options: &JsPatchOptions<'_>,
    limits: &ArchiveAnalysisLimits,
) -> ArchivePatchReport {
    let mut results = Vec::with_capacity(modules.len());
    let conservative_export_protection = visit_js_module_patches(
        modules,
        package_jsons_raw,
        dictionary,
        options,
        limits,
        |idx, stats, replacement| {
            results.push((
                stats,
                replacement.unwrap_or_else(|| modules[idx].source.clone()),
            ));
            Ok::<(), std::convert::Infallible>(())
        },
    )
    .unwrap_or_else(|never| match never {});
    ArchivePatchReport {
        results,
        conservative_export_protection,
    }
}

#[derive(Clone, Copy)]
struct ModuleSyntax {
    esm: bool,
    parse_failed: bool,
}

impl ModuleSyntax {
    fn from_program(module: &ArchiveJsModule, program: Option<&Program<'_>>) -> Self {
        Self {
            esm: program.is_some_and(has_esm_syntax),
            parse_failed: !module.source.is_empty() && program.is_none(),
        }
    }
}

fn has_esm_syntax(program: &Program<'_>) -> bool {
    program.body.iter().any(|s| {
        matches!(
            s,
            Statement::ImportDeclaration(_)
                | Statement::ExportDeclaration(_)
                | Statement::ExportDefaultDeclaration(_)
                | Statement::ExportNamedDeclaration(_)
                | Statement::ExportFromDeclaration(_)
                | Statement::ExportAllDeclaration(_)
        )
    })
}

struct ProtectedSpans {
    modules: Vec<Box<[(u32, u32)]>>,
    conservative_export_protection: bool,
}

impl ProtectedSpans {
    fn storage_bytes(&self) -> usize {
        std::mem::size_of_val(self.modules.as_slice())
            + self
                .modules
                .iter()
                .map(|spans| std::mem::size_of_val(&**spans))
                .sum::<usize>()
    }
}

// Only the cross-module key analysis is language independent. Never cache
// source text, translations, user predicates, ASTs or the points-to graph.
fn protected_spans(
    modules: &mut std::borrow::Cow<'_, [ArchiveJsModule]>,
    scans: &[ModuleScan],
    packages: &BTreeMap<String, String>,
    limits: &ArchiveAnalysisLimits,
) -> std::sync::Arc<ProtectedSpans> {
    let analyze = |modules: &mut std::borrow::Cow<'_, [ArchiveJsModule]>| {
        let mut package_jsons: BTreeMap<String, OrderedJson> = BTreeMap::new();
        for (raw_path, text) in packages {
            if let Some(val) = OrderedJson::parse(text) {
                let norm = normalize_archive_rel_path(raw_path);
                package_jsons.insert(norm.clone(), val.clone());
                let lower = norm.to_ascii_lowercase();
                if lower != norm {
                    package_jsons.entry(lower).or_insert(val);
                }
            }
        }

        Arc::new(KeyTaintAnalyzer::analyze_modules_with_limits(
            modules,
            scans,
            package_jsons,
            limits,
        ))
    };
    // Avoid serializing independent small patches. Allow one expensive
    // analysis at a time, including concurrent requests for the same archive.
    if modules.iter().map(|m| m.source.len()).sum::<usize>() < cache::MIN_ARCHIVE {
        return analyze(modules);
    }
    match graph_key(modules, scans, packages, limits) {
        Some(key) => cache::graph(key, modules, scans, analyze),
        None => analyze(modules),
    }
}

fn graph_key(
    modules: &[ArchiveJsModule],
    scans: &[ModuleScan],
    packages: &BTreeMap<String, String>,
    limits: &ArchiveAnalysisLimits,
) -> Option<cache::Key> {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(b"cca:js-analysis:archive-key-flow:v1");
    digest.update((modules.len() as u64).to_le_bytes());
    for (module, scan) in modules.iter().zip(scans) {
        digest.update(scan.key.unwrap_or_else(|| cache::module_key(module)));
    }
    use std::collections::BTreeSet;
    let context = (
        packages,
        limits.omitted_readonly_pkgs.iter().collect::<BTreeSet<_>>(),
        limits
            .omitted_readonly_paths
            .iter()
            .collect::<BTreeSet<_>>(),
        limits.omitted_package_jsons.iter().collect::<BTreeSet<_>>(),
        limits
            .bounded_omitted_imports
            .iter()
            .collect::<BTreeMap<_, _>>(),
        limits.has_unloaded_nm_for_dynamic,
        &limits.degraded_reasons,
    );
    serde_json::to_writer(&mut digest, &context).ok()?;
    Some(digest.finalize().into())
}

mod cache;
mod codec;
mod prepass;
pub use cache::{
    analysis_cache_stats, analysis_cache_task, install_analysis_cache, with_analysis_cache_writes,
    AnalysisCacheStats, AnalysisCacheStore,
};
mod archive;
mod inputs;
use archive::ModuleScan;
pub use archive::{visit_js_module_patches, JsModuleBatch};
pub use inputs::{ArchiveSource, FULL_LOAD_NM_THRESHOLD};

/// Parse a whole-archive set of JS modules with `package.json` metadata, optional read-only
/// `node_modules/` consumers, and explicit omission metadata (for files skipped due to size/budget
/// caps), applying unified cross-file CommonJS + ESM key-taint dataflow analysis.
pub fn patch_js_modules_with_archive_context_and_limits(
    modules: &[ArchiveJsModule],
    package_jsons_raw: &BTreeMap<String, String>,
    dictionary: &BTreeMap<String, String>,
    options: &JsPatchOptions<'_>,
    limits: &ArchiveAnalysisLimits,
) -> Vec<(JsLiteralPatchStats, String)> {
    patch_js_modules_with_archive_context_report(
        modules,
        package_jsons_raw,
        dictionary,
        options,
        limits,
    )
    .results
}

/// Parse a whole-archive set of JS modules with `package.json` metadata (for `"type"`, `"main"`,
/// `"imports"`, `"exports"`) and optional read-only `node_modules/` consumers, applying unified
/// cross-file CommonJS + ESM key-taint dataflow analysis.
pub fn patch_js_modules_with_archive_context(
    modules: &[ArchiveJsModule],
    package_jsons_raw: &BTreeMap<String, String>,
    dictionary: &BTreeMap<String, String>,
    options: &JsPatchOptions<'_>,
) -> Vec<(JsLiteralPatchStats, String)> {
    patch_js_modules_with_archive_context_and_limits(
        modules,
        package_jsons_raw,
        dictionary,
        options,
        &ArchiveAnalysisLimits::default(),
    )
}

/// Parse a whole-archive set of JS modules (`(relative_path, source)`) and apply unified
/// cross-file CommonJS (`require`/`module.exports`/`exports`) + ESM (`import`/`export`)
/// key-taint dataflow analysis so operation keys defined in one module and consumed in another
/// are protected while disjoint UI menus across the archive still localize cleanly.
pub fn patch_js_modules_with_options(
    modules: &[(String, String)],
    dictionary: &BTreeMap<String, String>,
    options: &JsPatchOptions<'_>,
) -> Vec<(JsLiteralPatchStats, String)> {
    let wrapped: Vec<ArchiveJsModule> = modules
        .iter()
        .map(|(relative_path, source)| ArchiveJsModule {
            relative_path: relative_path.clone(),
            source: source.clone(),
            read_only: false,
        })
        .collect();
    patch_js_modules_with_archive_context(&wrapped, &BTreeMap::new(), dictionary, options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_loader_scan_matches_full_scan_including_nested_loads_and_fallback() {
        let source = r#"
            import "package-a";
            const load = createRequire(import.meta.url);
            const prefix = "./view";
            const path = `${prefix}.txt`;
            load(path);
            require(path);
            import(path);
            const message = `content: ${require("./icon.css")}`;
            display("unused" + require("./nested.md"));
            require(unknown);
        "#;
        let arena = Allocator::default();
        let program = parse_js(&arena, source).unwrap();
        let full = extract_module_loader_hints(source);
        assert!(full.has_dynamic_loader);
        assert!(full.packages.iter().any(|p| p == "package-a"));
        let specs = explicit_loader_specs(Some(&program));
        assert_eq!(specs, full.explicit_specs);
        assert_eq!(
            specs,
            [
                ("package-a".into(), true),
                ("./view.txt".into(), false),
                ("./view.txt".into(), true),
                ("./icon.css".into(), false),
                ("./nested.md".into(), false),
            ]
        );
        let invalid = "require('./entry.txt'); const =";
        assert_eq!(
            explicit_loader_specs(parse_js(&arena, invalid).as_ref()),
            extract_module_loader_hints(invalid).explicit_specs,
        );
    }

    #[test]
    fn folded_property_names_preserve_structural_precedence() {
        let source = r#"const view = {
            ["LaBeL"]: "Show report", Title: "Show report",
            statusICONName: { label: "Show report" }, unknown: "Show report"
        };"#;
        let options = JsPatchOptions {
            extra_structural_props: &["title"],
            extra_skip_literal: None,
        };
        let dict = BTreeMap::from([("Show report".into(), "显示报告".into())]);
        let (stats, output) = patch_js_menu_literals_with_options(source, &dict, &options);
        assert_eq!(output, source.replacen("Show report", "显示报告", 1));
        assert_eq!(stats.replaced_count, 1);
        assert_eq!(stats.skipped_trap_count, 3);
    }

    fn protected_at_edge_limit(
        source: &str,
        prepare: impl FnOnce(&mut KeyTaintAnalyzer),
    ) -> Vec<&str> {
        let allocator = Allocator::default();
        let program = parse_js_for_path(&allocator, "limited.js", source).unwrap();
        let mut graph = KeyTaintAnalyzer::new();
        graph.eval_stmts(&program.body, 0, None, None);
        prepare(&mut graph);
        graph.edge_limit = graph.value_edges.len();
        graph.solve().modules[0]
            .iter()
            .map(|&(start, end)| &source[start as usize..end as usize])
            .collect()
    }

    #[test]
    fn effect_only_operands_preserve_nested_sinks_and_side_effects() {
        let source = r#"
            void table[0];
            if (!false) void table['subscript'];
            void (1, 2n, typeof 'type');
            void (null !== 'comparison');
            const slot = {};
            void (slot.value = 'assigned');
            void table[slot.value];
            void !!'ordinary';
            void ('arithmetic' * 3);
        "#;
        let allocator = Allocator::default();
        let program = parse_js_for_path(&allocator, "effects.js", source).unwrap();
        let spans = KeyTaintAnalyzer::analyze(&program);
        let mut actual: Vec<_> = spans
            .into_iter()
            .map(|(start, end)| &source[start as usize..end as usize])
            .collect();
        actual.sort_unstable();
        assert_eq!(
            actual,
            ["'assigned'", "'comparison'", "'subscript'", "'type'"]
        );
    }

    #[test]
    fn forward_exposure_and_direct_guards_match_indirect_propagation() {
        let source = r#"
            function exported(cb) {
                const inner = function (item) { item.hook('escaped argument'); };
                cb.invoke(inner);
                return 'return value';
            }
            globalThis.fn = exported;
            const cfg = { label: 'written', child: { text: 'nested' } };
            void table[cfg[key]];
            void table[missing('unknown argument')];
            const unrelated = 'not exposed';
        "#;
        let arena = Allocator::default();
        let program = parse_js_for_path(&arena, "guards.cjs", source).unwrap();
        let run = |indirect, omitted| {
            let mut graph = KeyTaintAnalyzer::new();
            graph.edge_limit = 0;
            graph.eval_stmts(&program.body, 0, None, None);
            graph.omitted_nm_reachable = omitted;
            graph.omitted_nm_unbounded = omitted;
            // The same sinks, reached through an extra hop, cannot satisfy
            // either direct-witness shortcut. Exercise the general path too.
            if indirect {
                let sinks = std::mem::take(&mut graph.protected_sinks);
                for node in sinks.nodes() {
                    let sink = graph.next_node();
                    graph.add_edge(node, sink);
                    graph.add_sink(sink);
                }
            }
            let result = graph.solve();
            assert_eq!(result.conservative_export_protection, omitted);
            result.modules[0]
                .iter()
                .map(|&(a, b)| &source[a as usize..b as usize])
                .collect::<Vec<_>>()
        };
        for omitted in [false, true] {
            let full = run(true, omitted);
            assert_eq!(run(false, omitted), full);
            for text in [
                "'written'",
                "'nested'",
                "'return value'",
                "'unknown argument'",
            ] {
                assert!(full.contains(&text), "{text} in {full:?}");
            }
            assert_eq!(full.contains(&"'escaped argument'"), omitted);
            assert!(!full.contains(&"'not exposed'"));
        }
    }

    #[test]
    fn ordered_graph_collection_matches_serial_across_batches_and_failed_modules() {
        use std::borrow::Cow;
        let mut files: Vec<_> = (0..146)
            .map(|i| ArchiveJsModule {
                relative_path: format!("bundle/{i}.js"),
                source: format!("export const id{i} = 'Label {i}';"),
                read_only: false,
            })
            .collect();
        files[0].source = "export const name = 'protected';".into();
        files[63].source.clear();
        files[64].source = "function broken(".into();
        files[65].source = format!(
            "/*{}*/ export const s = 'unrelated';",
            "x".repeat(cache::MIN_ARCHIVE)
        );
        files[66].source = "export { name } from './0.js';".into();
        files[145].source = "import { name } from './66.js'; void table[name];".into();
        files[145].read_only = true;
        let mut scans: Vec<_> = (0..files.len())
            .map(|i| {
                let mut scan = ModuleScan::default();
                scan.syntax = Some(ModuleSyntax {
                    esm: true,
                    parse_failed: false,
                });
                scan.discard_source = i % 2 == 1;
                scan
            })
            .collect();
        scans[6].syntax.as_mut().unwrap().parse_failed = true;
        let run = |modules: &mut Cow<'_, [ArchiveJsModule]>| {
            KeyTaintAnalyzer::analyze_modules_with_limits(
                modules,
                &scans,
                BTreeMap::new(),
                &ArchiveAnalysisLimits::default(),
            )
        };
        let reference = run(&mut Cow::Borrowed(&files));
        let mut owned = Cow::Owned(files.clone());
        let pipelined = run(&mut owned);
        assert!(!reference.modules[0].is_empty());
        assert_eq!(reference.modules, pipelined.modules);
        assert_eq!(
            reference.conservative_export_protection,
            pipelined.conservative_export_protection
        );
        for (i, module) in owned.iter().enumerate() {
            assert_eq!(
                module.source.is_empty(),
                scans[i].discard_source || files[i].source.is_empty()
            );
        }
    }

    #[test]
    fn scope_filter_only_rejects_definite_misses() {
        let mut scope = ScopeBindings::default();
        let names = ["a", "abc", "α", "β", "ab", "A", "arguments", "𠮷"];
        for (i, name) in names.iter().enumerate() {
            scope.insert(name, i);
            for (j, key) in names.iter().enumerate() {
                assert_eq!(scope.get(key).copied(), (j <= i).then_some(j));
            }
            assert_eq!(scope.get("absent"), None);
        }
    }

    #[test]
    fn saturated_private_nodes_match_the_expanded_graph() {
        let source = r#"
            function publish(input, ...rest) {
                input.send('callback');
                input[key]('computed');
                rest.map(x => x);
                return 'public return';
            }
            globalThis.exported = publish;
            const local = {};
            local.send('unrelated');
            void table[local.get('direct')];
            function defaults(p = 'default') { return p; }
            function mapped(a) { arguments[0] = 'mapped'; return a; }
            const dynamic = 'selector';
            local[dynamic]('unused');
        "#;
        let allocator = Allocator::default();
        let program = parse_js_for_path(&allocator, "budget.js", source).unwrap();
        let run = |build_limit| {
            let mut graph = KeyTaintAnalyzer::new();
            graph.edge_limit = build_limit;
            graph.eval_stmts(&program.body, 0, None, None);
            graph.omitted_nm_reachable = true;
            graph.omitted_nm_unbounded = true;
            graph.edge_limit = 0;
            let nodes = graph.pts.len();
            let edges = graph.value_edges.len();
            let spans = graph.solve();
            (
                nodes,
                edges,
                spans.modules,
                spans.conservative_export_protection,
            )
        };
        let (nodes, edges, full, conservative) = run(usize::MAX);
        let (small, reduced, folded, guard) = run(0);
        assert!(small < nodes && reduced < edges);
        assert!(guard && conservative);
        assert_eq!(folded, full);
        for limit in 1..edges {
            let (_, _, mixed, guard) = run(limit);
            assert_eq!(mixed, full, "saturation at edge {limit}");
            assert_eq!(guard, conservative);
        }
        let literals: Vec<_> = folded[0]
            .iter()
            .map(|&(start, end)| &source[start as usize..end as usize])
            .collect();
        for lit in ["'callback'", "'computed'", "'direct'", "'selector'"] {
            assert!(literals.contains(&lit), "{lit:?} in {literals:?}");
        }
        assert!(!literals.contains(&"'unrelated'"));
        assert!(!literals.contains(&"'unused'"));
    }

    #[test]
    fn full_edge_budget_keeps_dynamic_writes_but_not_unrelated_array_literals() {
        // The original numeric indices do not match the named read. Copying
        // these values into wildcard slots is what protects them.
        let source = r#"
            const list = ['copied'];
            list.values();
            [].concat(['concatenated']);
            [['flattened']].flat();
            function f() {}
            f.apply(null, ['applied']);
            const spare = ['ordinary'];
            const state = {};
            void table[state.label];
        "#;
        assert_eq!(
            protected_at_edge_limit(source, |_| {}),
            ["'copied'", "'concatenated'", "'flattened'", "'applied'"]
        );
    }

    #[test]
    fn wildcard_protection_preserves_the_initial_unresolved_call_boundary() {
        let source = r#"
            function f() { return 'return'; }
            const row = { label: 'written', other: unknown() };
            void table[row[index]];
            const spare = 'ordinary';
        "#;
        assert_eq!(protected_at_edge_limit(source, |_| {}), ["'written'"]);
        let with_sink = format!("{source} void table[unknown()];");
        assert_eq!(
            protected_at_edge_limit(&with_sink, |_| {}),
            ["'return'", "'written'"]
        );
    }

    #[test]
    fn full_edge_budget_distinguishes_missing_exports_from_missing_call_inputs() {
        let source = "const alias = missing; alias('argument');";
        for has_binding in [false, true] {
            let protected = protected_at_edge_limit(source, |graph| {
                graph.omitted_nm_reachable = true;
                graph.omitted_nm_unbounded = true;
                if has_binding {
                    let node = graph.lookup_var(0, "missing");
                    graph.omitted_nm_nodes.push(node);
                }
            });
            assert_eq!(protected.contains(&"'argument'"), has_binding);
        }
    }

    #[test]
    fn ast_patcher_protects_class_expression_static_subscript_and_quoted_object_method_names() {
        let mut dict = BTreeMap::new();
        dict.insert("Quit Claude".into(), "退出 Claude".into());
        dict.insert("New Conversation".into(), "新建对话".into());

        let js = r#"
const staticProp = (class { static ["Quit Claude"] = 17 })["Quit Claude"];
const staticQuotedProp = (class { static "Quit Claude" = 17 })["Quit Claude"];
const localKey = "Quit Claude";
const localKeyLookup = ({ "Quit Claude": 17 })[localKey];
const tryHasOwn = Object.hasOwn({ "Quit Claude": 1 }, (() => {
  try {
    return ({ label: "Quit Claude" }).label;
  } catch {
    return "fallback";
  }
})());
const switchHasOwn = Object.hasOwn({ "New Conversation": 1 }, ((n) => {
  switch (n) {
    case 1:
      return ({ label: "New Conversation" }).label;
    default:
      return "fallback";
  }
})(1));
const quotedMethodObj = {
  "Quit Claude"() { return 17; },
  get "New Conversation"() { return 19; },
  get label() {
    const helperKey = "Quit Claude";
    const check = ({ "Quit Claude": 31 })[helperKey];
    return check === 31 ? "Quit Claude" : "other";
  },
};
const quotedMethodResult = quotedMethodObj["Quit Claude"]();
const quotedGetterResult = quotedMethodObj["New Conversation"];
const uiLabel = quotedMethodObj.label;
const classMethodVal = new (class { "Quit Claude"() { return 23; } })()["Quit Claude"]();
const reflectCfg = { label: "Quit Claude" };
const reflectGetLookup = ({ "Quit Claude": 29 })[Reflect.get(reflectCfg, "label")];
const descCfg = { label: "Quit Claude" };
const descLookup = ({ "Quit Claude": 37 })[Object.getOwnPropertyDescriptor(descCfg, "label").value];
const valuesCfg = { label: "Quit Claude" };
const valuesLookup = ({ "Quit Claude": 41 })[Object.values(valuesCfg)["0"]];
const entriesCfg = { label: "Quit Claude" };
const [, entriesKey] = Object.entries(entriesCfg)[0];
const entriesLookup = ({ "Quit Claude": 43 })[entriesKey];
console.log(JSON.stringify({
  staticProp,
  staticQuotedProp,
  localKeyLookup,
  tryHasOwn,
  switchHasOwn,
  quotedMethodResult,
  quotedGetterResult,
  classMethodVal,
  reflectGetLookup,
  descLookup,
  valuesLookup,
  entriesLookup,
  uiLabel,
}));
"#;

        let (stats, patched) =
            patch_js_menu_literals_with_options(js, &dict, &JsPatchOptions::default());
        assert_eq!(stats.replaced_count, 1, "patched:\n{patched}");
        assert!(patched.contains(r#"return check === 31 ? "退出 Claude" : "other";"#));
        assert!(patched.contains(r#"const localKey = "Quit Claude";"#));
        assert!(patched.contains(r#"const helperKey = "Quit Claude";"#));

        let run_node = |code: &str| -> serde_json::Value {
            let out = std::process::Command::new("node")
                .args(["-e", code])
                .output()
                .expect("node executable must be available");
            assert!(
                out.status.success(),
                "node failed:\nstderr={}\ncode:\n{code}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).expect("json stdout")
        };
        let before = run_node(js);
        let after = run_node(&patched);
        assert_eq!(before["staticProp"], 17);
        assert_eq!(after["staticProp"], 17);
        assert_eq!(before["staticQuotedProp"], 17);
        assert_eq!(after["staticQuotedProp"], 17);
        assert_eq!(before["localKeyLookup"], 17);
        assert_eq!(after["localKeyLookup"], 17);
        assert_eq!(before["tryHasOwn"], true);
        assert_eq!(after["tryHasOwn"], true);
        assert_eq!(before["switchHasOwn"], true);
        assert_eq!(after["switchHasOwn"], true);
        assert_eq!(before["quotedMethodResult"], 17);
        assert_eq!(after["quotedMethodResult"], 17);
        assert_eq!(before["quotedGetterResult"], 19);
        assert_eq!(after["quotedGetterResult"], 19);
        assert_eq!(before["classMethodVal"], 23);
        assert_eq!(after["classMethodVal"], 23);
        assert_eq!(before["reflectGetLookup"], 29);
        assert_eq!(after["reflectGetLookup"], 29);
        assert_eq!(before["descLookup"], 37);
        assert_eq!(after["descLookup"], 37);
        assert_eq!(before["valuesLookup"], 41);
        assert_eq!(after["valuesLookup"], 41);
        assert_eq!(before["entriesLookup"], 43);
        assert_eq!(after["entriesLookup"], 43);
        assert_eq!(after["uiLabel"], "退出 Claude");
    }

    #[test]
    fn ast_patcher_preserves_container_and_incomplete_source_property_keys_while_translating_disjoint_menus(
    ) {
        let mut dict = BTreeMap::new();
        dict.insert("Quit Claude".into(), "退出 Claude".into());
        dict.insert("New Conversation".into(), "新建对话".into());

        // 1. Standard containers (`rows.push(cfg)` + `Map.set/get`): protect key objects precisely
        //    while STILL translating disjoint visible menu items in the same script!
        let js_containers = r#"
const items = { "Quit Claude": 17, "New Conversation": 19 };
const rows = [];
const rowCfg = { label: "Quit Claude" };
rows.push(rowCfg);
const rowKey = rows[0].label;
const rowLookup = items[rowKey];
const rowHasOwn = Object.hasOwn(items, rowKey);

const store = new Map();
const mapCfg = { label: "New Conversation" };
store.set("main", mapCfg);
const mapKey = store.get("main").label;
const mapLookup = items[mapKey];
const mapHasOwn = Object.hasOwn(items, mapKey);

const visibleMenu = [{ label: "Quit Claude" }, { label: "New Conversation" }];
console.log(JSON.stringify({
  rowLookup,
  rowHasOwn,
  mapLookup,
  mapHasOwn,
  menu0: visibleMenu[0].label,
  menu1: visibleMenu[1].label,
}));
"#;
        let (stats, patched) =
            patch_js_menu_literals_with_options(js_containers, &dict, &JsPatchOptions::default());
        assert_eq!(stats.replaced_count, 2, "patched:\n{patched}");

        let run_node = |code: &str| -> serde_json::Value {
            let out = std::process::Command::new("node")
                .args(["-e", code])
                .output()
                .expect("node executable must be available");
            assert!(
                out.status.success(),
                "node failed:\nstderr={}\ncode:\n{code}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).expect("json stdout")
        };
        let before = run_node(js_containers);
        let after = run_node(&patched);
        assert_eq!(before["rowLookup"], 17);
        assert_eq!(after["rowLookup"], 17);
        assert_eq!(after["rowHasOwn"], true);
        assert_eq!(before["mapLookup"], 19);
        assert_eq!(after["mapLookup"], 19);
        assert_eq!(after["mapHasOwn"], true);
        assert_eq!(after["menu0"], "退出 Claude");
        assert_eq!(after["menu1"], "新建对话");

        // 2. Opaque / unmodeled custom container (`externalVault.put(cfg); externalVault.take().label`):
        //    incomplete provenance MUST fail closed and preserve `label` so lookup NEVER breaks!
        let js_opaque = r#"
const externalVault = (() => {
  const hidden = new WeakMap();
  const tag = {};
  return {
    put(v) { hidden.set(tag, v); },
    take() { return hidden.get(tag); },
  };
})();
const items = { "Quit Claude": 17 };
const cfg = { label: "Quit Claude" };
externalVault.put(cfg);
const opaqueKey = externalVault.take().label;
const titleMenu = { title: "New Conversation" };
console.log(JSON.stringify({
  opaqueLookup: items[opaqueKey],
  opaqueHasOwn: Object.hasOwn(items, opaqueKey),
  titleMenu: titleMenu.title,
}));
"#;
        let (_stats2, patched2) =
            patch_js_menu_literals_with_options(js_opaque, &dict, &JsPatchOptions::default());
        let after2 = run_node(&patched2);
        assert_eq!(after2["opaqueLookup"], 17);
        assert_eq!(after2["opaqueHasOwn"], true);
        assert_eq!(after2["titleMenu"], "新建对话");

        // 3. Plain objects defining custom `.get()` (including `this`-bound getters) & `.slice()`
        //    MUST NOT be hijacked as `Map.get` / `Array.prototype.slice`, while disjoint visible
        //    menus in the same file STILL translate!
        let js_custom_methods = r#"
const items = { "Quit Claude": 17, "New Conversation": 19 };
const cfgA = { label: "Quit Claude" };
const boxA = { get() { return cfgA; } };
const boxB = { cfg: { label: "New Conversation" }, get() { return this.cfg; } };
const boxC = { slice() { return cfgA; } };
const visibleMenu = [{ label: "Quit Claude" }, { label: "New Conversation" }];
console.log(JSON.stringify({
  boxALookup: items[boxA.get().label],
  boxAHasOwn: Object.hasOwn(items, boxA.get().label),
  boxBLookup: items[boxB.get().label],
  boxBHasOwn: Object.hasOwn(items, boxB.get().label),
  boxCLookup: items[boxC.slice().label],
  menu0: visibleMenu[0].label,
  menu1: visibleMenu[1].label,
}));
"#;
        let (stats3, patched3) = patch_js_menu_literals_with_options(
            js_custom_methods,
            &dict,
            &JsPatchOptions::default(),
        );
        assert_eq!(stats3.replaced_count, 2, "patched3:\n{patched3}");
        let after3 = run_node(&patched3);
        assert_eq!(after3["boxALookup"], 17);
        assert_eq!(after3["boxAHasOwn"], true);
        assert_eq!(after3["boxBLookup"], 19);
        assert_eq!(after3["boxBHasOwn"], true);
        assert_eq!(after3["boxCLookup"], 17);
        assert_eq!(after3["menu0"], "退出 Claude");
        assert_eq!(after3["menu1"], "新建对话");

        // 4. High-cardinality arrays (40 distinct objects <= MAX_PTS_PER_NODE=128 stays exact AND
        //    translates disjoint menus; 140 distinct objects > MAX_PTS_PER_NODE=128 triggers
        //    truncation -> `opaque` -> fail-closed incomplete-source guard so the tail item STILL
        //    never breaks lookup or `Object.hasOwn`!).
        let mut js_40 = String::from("const items = { \"Quit Claude\": 17 };\nconst rows = [];\n");
        for i in 0..39 {
            js_40.push_str(&format!("rows.push({{ label: \"Item {i}\" }});\n"));
        }
        js_40.push_str(
            r#"rows.push({ label: "Quit Claude" });
const lastKey = rows[39].label;
const visibleMenu = { label: "Quit Claude", title: "New Conversation" };
console.log(JSON.stringify({
  lookup: items[lastKey],
  hasOwn: Object.hasOwn(items, lastKey),
  menuLabel: visibleMenu.label,
  menuTitle: visibleMenu.title,
}));
"#,
        );
        let (stats4, patched4) =
            patch_js_menu_literals_with_options(&js_40, &dict, &JsPatchOptions::default());
        assert_eq!(
            stats4.replaced_count, 2,
            "40-item exact case must still translate disjoint menu"
        );
        let after4 = run_node(&patched4);
        assert_eq!(after4["lookup"], 17);
        assert_eq!(after4["hasOwn"], true);
        assert_eq!(after4["menuLabel"], "退出 Claude");
        assert_eq!(after4["menuTitle"], "新建对话");

        let mut js_140 = String::from("const items = { \"Quit Claude\": 17 };\nconst rows = [];\n");
        for i in 0..139 {
            js_140.push_str(&format!("rows.push({{ label: \"Item {i}\" }});\n"));
        }
        js_140.push_str(
            r#"rows.push({ label: "Quit Claude" });
const lastKey = rows[139].label;
const titleMenu = { title: "New Conversation" };
console.log(JSON.stringify({
  lookup: items[lastKey],
  hasOwn: Object.hasOwn(items, lastKey),
  titleMenu: titleMenu.title,
}));
"#,
        );
        let (_stats5, patched5) =
            patch_js_menu_literals_with_options(&js_140, &dict, &JsPatchOptions::default());
        let after5 = run_node(&patched5);
        assert_eq!(after5["lookup"], 17);
        assert_eq!(after5["hasOwn"], true);
        assert_eq!(after5["titleMenu"], "新建对话");

        // 5. Prototype literal (`__proto__`), transparent & trapping `Proxy`, `Object.setPrototypeOf`,
        //    class inheritance (`extends`), unresolved direct-string-returning helper, and exact
        //    32-candidate boundary MUST all preserve lookup keys while disjoint menus translate!
        let mut js_proto_proxy_32 = String::from(
            r#"
const items = { "Quit Claude": 17, "New Conversation": 19 };
const protoCfg = { label: "Quit Claude" };
const protoBox = { __proto__: { get() { return protoCfg.label; } } };
const proxyCfg = { label: "New Conversation" };
const proxyBox = new Proxy({ get() { return proxyCfg.label; } }, {});
const trapCfg = { label: "Quit Claude" };
const trapProxy = new Proxy({}, { get() { return trapCfg.label; } });
const setProtoCfg = { label: "New Conversation" };
const setProtoBox = Object.setPrototypeOf({}, { get() { return setProtoCfg.label; } });
class BaseGetter { get() { return protoCfg.label; } }
class SubGetter extends BaseGetter {}
const subBox = new SubGetter();
const hiddenKeyCfg = { label: "Quit Claude" };
const dynamicDispatch = ((m) => {
  const fns = new Map([[1, () => hiddenKeyCfg.label]]);
  return fns.get(m);
})(1);
const rows32 = [];
"#,
        );
        for i in 0..31 {
            js_proto_proxy_32.push_str(&format!("rows32.push({{ label: \"Row32_{i}\" }});\n"));
        }
        js_proto_proxy_32.push_str(
            r#"rows32.push({ label: "Quit Claude" });
const visibleMenu = [{ label: "Quit Claude" }, { title: "New Conversation" }];
console.log(JSON.stringify({
  protoLookup: items[protoBox.get()],
  protoHasOwn: Object.hasOwn(items, protoBox.get()),
  proxyLookup: items[proxyBox.get()],
  proxyHasOwn: Object.hasOwn(items, proxyBox.get()),
  trapLookup: items[trapProxy.anyProp],
  setProtoLookup: items[setProtoBox.get()],
  subLookup: items[subBox.get()],
  dynLookup: items[dynamicDispatch()],
  rows32Lookup: items[rows32[31].label],
  rows32HasOwn: Object.hasOwn(items, rows32[31].label),
  menuLabel: visibleMenu[0].label,
  menuTitle: visibleMenu[1].title,
}));
"#,
        );
        let (stats6, patched6) = patch_js_menu_literals_with_options(
            &js_proto_proxy_32,
            &dict,
            &JsPatchOptions::default(),
        );
        assert_eq!(stats6.replaced_count, 2, "patched6:\n{patched6}");
        let after6 = run_node(&patched6);
        assert_eq!(after6["protoLookup"], 17);
        assert_eq!(after6["protoHasOwn"], true);
        assert_eq!(after6["proxyLookup"], 19);
        assert_eq!(after6["proxyHasOwn"], true);
        assert_eq!(after6["trapLookup"], 17);
        assert_eq!(after6["setProtoLookup"], 19);
        assert_eq!(after6["subLookup"], 17);
        assert_eq!(after6["dynLookup"], 17);
        assert_eq!(after6["rows32Lookup"], 17);
        assert_eq!(after6["rows32HasOwn"], true);
        assert_eq!(after6["menuLabel"], "退出 Claude");
        assert_eq!(after6["menuTitle"], "新建对话");

        // 6. Paired singular `Object.getOwnPropertyDescriptor(cfg, "label").value` vs plural
        //    `Object.getOwnPropertyDescriptors(cfg).label.value` across BOTH `__proto__` literal
        //    and transparent `Proxy`, PLUS an arbitrary unmodeled multi-hop chain
        //    (`unmodeledWrap(cfg).outer.inner.val`) to verify backward multi-hop taint propagation
        //    while disjoint visible menus STILL translate cleanly!
        let js_desc_and_multihop = r#"
const items = { "Quit Claude": 17, "New Conversation": 19 };
const protoSingleCfg = { label: "Quit Claude" };
const protoSingleBox = { __proto__: { get() { return Object.getOwnPropertyDescriptor(protoSingleCfg, "label").value; } } };
const protoPluralCfg = { label: "Quit Claude" };
const protoPluralBox = { __proto__: { get() { return Object.getOwnPropertyDescriptors(protoPluralCfg).label.value; } } };
const proxySingleCfg = { label: "New Conversation" };
const proxySingleBox = new Proxy({ get() { return Object.getOwnPropertyDescriptor(proxySingleCfg, "label").value; } }, {});
const proxyPluralCfg = { label: "New Conversation" };
const proxyPluralBox = new Proxy({ get() { return Object.getOwnPropertyDescriptors(proxyPluralCfg).label.value; } }, {});
const multiHopCfg = { label: "Quit Claude" };
const unmodeledWrap = (o) => JSON.parse(JSON.stringify({ outer: { inner: { val: o.label } } }));
const multiHopBox = new Proxy({ get() { return unmodeledWrap(multiHopCfg).outer.inner.val; } }, {});
const visibleMenu = [{ label: "Quit Claude" }, { title: "New Conversation" }];
console.log(JSON.stringify({
  protoSingleLookup: items[protoSingleBox.get()],
  protoSingleHasOwn: Object.hasOwn(items, protoSingleBox.get()),
  protoPluralLookup: items[protoPluralBox.get()],
  protoPluralHasOwn: Object.hasOwn(items, protoPluralBox.get()),
  proxySingleLookup: items[proxySingleBox.get()],
  proxySingleHasOwn: Object.hasOwn(items, proxySingleBox.get()),
  proxyPluralLookup: items[proxyPluralBox.get()],
  proxyPluralHasOwn: Object.hasOwn(items, proxyPluralBox.get()),
  multiHopLookup: items[multiHopBox.get()],
  multiHopHasOwn: Object.hasOwn(items, multiHopBox.get()),
  menuLabel: visibleMenu[0].label,
  menuTitle: visibleMenu[1].title,
}));
"#;
        let (stats7, patched7) = patch_js_menu_literals_with_options(
            js_desc_and_multihop,
            &dict,
            &JsPatchOptions::default(),
        );
        assert_eq!(stats7.replaced_count, 2, "patched7:\n{patched7}");
        let after7 = run_node(&patched7);
        assert_eq!(after7["protoSingleLookup"], 17);
        assert_eq!(after7["protoSingleHasOwn"], true);
        assert_eq!(after7["protoPluralLookup"], 17);
        assert_eq!(after7["protoPluralHasOwn"], true);
        assert_eq!(after7["proxySingleLookup"], 19);
        assert_eq!(after7["proxySingleHasOwn"], true);
        assert_eq!(after7["proxyPluralLookup"], 19);
        assert_eq!(after7["proxyPluralHasOwn"], true);
        assert_eq!(after7["multiHopLookup"], 17);
        assert_eq!(after7["multiHopHasOwn"], true);
        assert_eq!(after7["menuLabel"], "退出 Claude");
        assert_eq!(after7["menuTitle"], "新建对话");

        // 7. Spread arguments (`Object.getOwnPropertyDescriptors(...[cfg]).label.value`,
        //    `Object.create(...[null, Object.getOwnPropertyDescriptors(cfg)]).label`) AND descriptor
        //    maps (`Object.create(null, Object.getOwnPropertyDescriptors(cfg)).label`,
        //    `Object.defineProperties({}, Object.getOwnPropertyDescriptors(cfg)).label`) across
        //    BOTH `__proto__` and transparent `Proxy`, while disjoint visible menus STILL translate!
        let js_spread_and_create = r#"
const items = { "Quit Claude": 17, "New Conversation": 19 };
const protoSpreadCfg = { label: "Quit Claude" };
const protoSpreadBox = { __proto__: { get() { return Object.getOwnPropertyDescriptors(...[protoSpreadCfg]).label.value; } } };
const proxySpreadCfg = { label: "New Conversation" };
const proxySpreadBox = new Proxy({ get() { return Object.getOwnPropertyDescriptors(...[proxySpreadCfg]).label.value; } }, {});
const protoCreateCfg = { label: "Quit Claude" };
const protoCreateBox = { __proto__: { get() { return Object.create(null, Object.getOwnPropertyDescriptors(protoCreateCfg)).label; } } };
const proxyCreateCfg = { label: "New Conversation" };
const proxyCreateBox = new Proxy({ get() { return Object.create(null, Object.getOwnPropertyDescriptors(proxyCreateCfg)).label; } }, {});
const createSpreadCfg = { label: "Quit Claude" };
const createSpreadBox = new Proxy({ get() { return Object.create(...[null, Object.getOwnPropertyDescriptors(...[createSpreadCfg])]).label; } }, {});
const defPropsCfg = { label: "New Conversation" };
const defPropsBox = { __proto__: { get() { return Object.defineProperties({}, Object.getOwnPropertyDescriptors(defPropsCfg)).label; } } };
const visibleMenu = [{ label: "Quit Claude" }, { title: "New Conversation" }];
console.log(JSON.stringify({
  protoSpreadLookup: items[protoSpreadBox.get()],
  protoSpreadHasOwn: Object.hasOwn(items, protoSpreadBox.get()),
  proxySpreadLookup: items[proxySpreadBox.get()],
  proxySpreadHasOwn: Object.hasOwn(items, proxySpreadBox.get()),
  protoCreateLookup: items[protoCreateBox.get()],
  protoCreateHasOwn: Object.hasOwn(items, protoCreateBox.get()),
  proxyCreateLookup: items[proxyCreateBox.get()],
  proxyCreateHasOwn: Object.hasOwn(items, proxyCreateBox.get()),
  createSpreadLookup: items[createSpreadBox.get()],
  createSpreadHasOwn: Object.hasOwn(items, createSpreadBox.get()),
  defPropsLookup: items[defPropsBox.get()],
  defPropsHasOwn: Object.hasOwn(items, defPropsBox.get()),
  menuLabel: visibleMenu[0].label,
  menuTitle: visibleMenu[1].title,
}));
"#;
        let (stats8, patched8) = patch_js_menu_literals_with_options(
            js_spread_and_create,
            &dict,
            &JsPatchOptions::default(),
        );
        assert_eq!(stats8.replaced_count, 2, "patched8:\n{patched8}");
        let after8 = run_node(&patched8);
        assert_eq!(after8["protoSpreadLookup"], 17);
        assert_eq!(after8["protoSpreadHasOwn"], true);
        assert_eq!(after8["proxySpreadLookup"], 19);
        assert_eq!(after8["proxySpreadHasOwn"], true);
        assert_eq!(after8["protoCreateLookup"], 17);
        assert_eq!(after8["protoCreateHasOwn"], true);
        assert_eq!(after8["proxyCreateLookup"], 19);
        assert_eq!(after8["proxyCreateHasOwn"], true);
        assert_eq!(after8["createSpreadLookup"], 17);
        assert_eq!(after8["createSpreadHasOwn"], true);
        assert_eq!(after8["defPropsLookup"], 19);
        assert_eq!(after8["defPropsHasOwn"], true);
        assert_eq!(after8["menuLabel"], "退出 Claude");
        assert_eq!(after8["menuTitle"], "新建对话");

        // 8. Direct `Object.create(cfg, { action: { get() { return this.label; } } }).action`,
        //    copied accessor `Object.create(cfg, Object.getOwnPropertyDescriptors(accessorSrc)).action`,
        //    AND local aliases (`const describe = Object.getOwnPropertyDescriptors`, destructured
        //    `const { getOwnPropertyDescriptors: describe2, create: createObj } = Object`):
        //    ALL preserve lookup keys `17 / true` while BOTH disjoint `label` AND `title` menus
        //    translate cleanly (ZERO over-taint of unrelated `label` fields!).
        let js_accessors_and_aliases = r#"
const items = { "Quit Claude": 17, "New Conversation": 19 };
const directAccProtoCfg = { label: "Quit Claude" };
const directAccProtoBox = { __proto__: { get() { return Object.create(directAccProtoCfg, { action: { get() { return this.label; } } }).action; } } };
const directAccProxyCfg = { label: "New Conversation" };
const directAccProxyBox = new Proxy({ get() { return Object.create(directAccProxyCfg, { action: { get() { return this.label; } } }).action; } }, {});
const accessorSrc = { get action() { return this.label; } };
const copiedAccProtoCfg = { label: "Quit Claude" };
const copiedAccProtoBox = { __proto__: { get() { return Object.create(copiedAccProtoCfg, Object.getOwnPropertyDescriptors(accessorSrc)).action; } } };
const copiedAccProxyCfg = { label: "New Conversation" };
const copiedAccProxyBox = new Proxy({ get() { return Object.create(copiedAccProxyCfg, Object.getOwnPropertyDescriptors(accessorSrc)).action; } }, {});
const describe = Object.getOwnPropertyDescriptors;
const aliasCfg = { label: "Quit Claude" };
const aliasBox = new Proxy({ get() { return describe(...[aliasCfg]).label.value; } }, {});
const { getOwnPropertyDescriptors: describe2, create: createObj } = Object;
const destructAliasCfg = { label: "New Conversation" };
const destructAliasBox = { __proto__: { get() { return createObj(destructAliasCfg, describe2(accessorSrc)).action; } } };
const visibleMenu = [{ label: "Quit Claude" }, { title: "New Conversation" }];
console.log(JSON.stringify({
  directAccProtoLookup: items[directAccProtoBox.get()],
  directAccProtoHasOwn: Object.hasOwn(items, directAccProtoBox.get()),
  directAccProxyLookup: items[directAccProxyBox.get()],
  directAccProxyHasOwn: Object.hasOwn(items, directAccProxyBox.get()),
  copiedAccProtoLookup: items[copiedAccProtoBox.get()],
  copiedAccProtoHasOwn: Object.hasOwn(items, copiedAccProtoBox.get()),
  copiedAccProxyLookup: items[copiedAccProxyBox.get()],
  copiedAccProxyHasOwn: Object.hasOwn(items, copiedAccProxyBox.get()),
  aliasLookup: items[aliasBox.get()],
  aliasHasOwn: Object.hasOwn(items, aliasBox.get()),
  destructAliasLookup: items[destructAliasBox.get()],
  destructAliasHasOwn: Object.hasOwn(items, destructAliasBox.get()),
  menuLabel: visibleMenu[0].label,
  menuTitle: visibleMenu[1].title,
}));
"#;
        let (stats9, patched9) = patch_js_menu_literals_with_options(
            js_accessors_and_aliases,
            &dict,
            &JsPatchOptions::default(),
        );
        assert_eq!(stats9.replaced_count, 2, "patched9:\n{patched9}");
        let after9 = run_node(&patched9);
        assert_eq!(after9["directAccProtoLookup"], 17);
        assert_eq!(after9["directAccProtoHasOwn"], true);
        assert_eq!(after9["directAccProxyLookup"], 19);
        assert_eq!(after9["directAccProxyHasOwn"], true);
        assert_eq!(after9["copiedAccProtoLookup"], 17);
        assert_eq!(after9["copiedAccProtoHasOwn"], true);
        assert_eq!(after9["copiedAccProxyLookup"], 19);
        assert_eq!(after9["copiedAccProxyHasOwn"], true);
        assert_eq!(after9["aliasLookup"], 17);
        assert_eq!(after9["aliasHasOwn"], true);
        assert_eq!(after9["destructAliasLookup"], 19);
        assert_eq!(after9["destructAliasHasOwn"], true);
        assert_eq!(after9["menuLabel"], "退出 Claude");
        assert_eq!(after9["menuTitle"], "新建对话");

        // 9. First-class static built-in alias solver regressions:
        //    - Closure rebinding a descriptor alias AFTER closure definition (`let d = Object.getOwnPropertyDescriptors; function read() { ... } d = localFn;`)
        //    - Forwarding descriptor alias via `.call(...args)` (`args = [null, cfg]`), `.apply(...[null, [cfg]])`, and `.bind(null, cfg)()` across `__proto__` and `Proxy`
        //    - Separate declaration and assignment (`let sepDescribe; sepDescribe = Object.getOwnPropertyDescriptors`)
        //    ALL preserve lookup `17 / true` AND translate BOTH independent menu `label` and `title`!
        let js_alias_rebind_and_spread_call = r#"
const items = { "Quit Claude": 17, "New Conversation": 19 };
const rebindCfg = { label: "Quit Claude" };
let rebindDescribe = Object.getOwnPropertyDescriptors;
function readRebound() { return rebindDescribe(rebindCfg); }
rebindDescribe = (o) => o.label;

const rebindObjCfg = { label: "New Conversation" };
let rebindDescribeObj = Object.getOwnPropertyDescriptors;
function readReboundObj() { return rebindDescribeObj(rebindObjCfg).label.value; }
rebindDescribeObj = (o) => ({ label: { value: o.label } });

const describe = Object.getOwnPropertyDescriptors;
const protoCallSpreadCfg = { label: "Quit Claude" };
const protoCallSpreadArgs = [null, protoCallSpreadCfg];
const protoCallSpreadBox = { __proto__: { get() { return describe.call(...protoCallSpreadArgs).label.value; } } };
const proxyCallSpreadCfg = { label: "New Conversation" };
const proxyCallSpreadArgs = [null, proxyCallSpreadCfg];
const proxyCallSpreadBox = new Proxy({ get() { return describe.call(...proxyCallSpreadArgs).label.value; } }, {});
const applySpreadCfg = { label: "Quit Claude" };
const applySpreadArgs = [null, [applySpreadCfg]];
const applySpreadBox = new Proxy({ get() { return describe.apply(...applySpreadArgs).label.value; } }, {});
const bindCfg = { label: "New Conversation" };
const boundDescribe = describe.bind(null, bindCfg);

let sepDescribe;
sepDescribe = Object.getOwnPropertyDescriptors;
const sepCfg = { label: "Quit Claude" };
const sepBox = new Proxy({ get() { return sepDescribe(...[sepCfg]).label.value; } }, {});

const visibleMenu = [{ label: "Quit Claude" }, { title: "New Conversation" }];
console.log(JSON.stringify({
  rebindLookup: items[readRebound()],
  rebindHasOwn: Object.hasOwn(items, readRebound()),
  rebindObjLookup: items[readReboundObj()],
  rebindObjHasOwn: Object.hasOwn(items, readReboundObj()),
  protoCallSpreadLookup: items[protoCallSpreadBox.get()],
  protoCallSpreadHasOwn: Object.hasOwn(items, protoCallSpreadBox.get()),
  proxyCallSpreadLookup: items[proxyCallSpreadBox.get()],
  proxyCallSpreadHasOwn: Object.hasOwn(items, proxyCallSpreadBox.get()),
  applySpreadLookup: items[applySpreadBox.get()],
  applySpreadHasOwn: Object.hasOwn(items, applySpreadBox.get()),
  bindLookup: items[boundDescribe().label.value],
  bindHasOwn: Object.hasOwn(items, boundDescribe().label.value),
  sepLookup: items[sepBox.get()],
  sepHasOwn: Object.hasOwn(items, sepBox.get()),
  menuLabel: visibleMenu[0].label,
  menuTitle: visibleMenu[1].title,
}));
"#;
        let (stats10, patched10) = patch_js_menu_literals_with_options(
            js_alias_rebind_and_spread_call,
            &dict,
            &JsPatchOptions::default(),
        );
        assert_eq!(stats10.replaced_count, 2, "patched10:\n{patched10}");
        let after10 = run_node(&patched10);
        assert_eq!(after10["rebindLookup"], 17);
        assert_eq!(after10["rebindHasOwn"], true);
        assert_eq!(after10["rebindObjLookup"], 19);
        assert_eq!(after10["rebindObjHasOwn"], true);
        assert_eq!(after10["protoCallSpreadLookup"], 17);
        assert_eq!(after10["protoCallSpreadHasOwn"], true);
        assert_eq!(after10["proxyCallSpreadLookup"], 19);
        assert_eq!(after10["proxyCallSpreadHasOwn"], true);
        assert_eq!(after10["applySpreadLookup"], 17);
        assert_eq!(after10["applySpreadHasOwn"], true);
        assert_eq!(after10["bindLookup"], 19);
        assert_eq!(after10["bindHasOwn"], true);
        assert_eq!(after10["sepLookup"], 17);
        assert_eq!(after10["sepHasOwn"], true);
        assert_eq!(after10["menuLabel"], "退出 Claude");
        assert_eq!(after10["menuTitle"], "新建对话");

        // 10. Implicit `arguments` forwarding in non-arrow functions (`describe.call(...arguments)`,
        //     `describe.apply(null, arguments)`, `describe(arguments[0])`, and nested arrow
        //     inheriting lexical `arguments`) PLUS pre-bound `Function.prototype.call.bind(describe)`,
        //     `Function.prototype.apply.bind(describe)`, and `Function.prototype.call.call(describe, ...)`:
        //     ALL preserve lookup `17 / true` AND translate BOTH independent menu `label` and `title`
        //     (ZERO over-tainting of disjoint visible menus!).
        let js_arguments_and_proto_call_bind = r#"
const items = { "Quit Claude": 17, "New Conversation": 19 };
const describe = Object.getOwnPropertyDescriptors;

function forwardArgsCall() {
  return describe.call(...arguments).label.value;
}
function forwardArgsApply() {
  return describe.apply(null, arguments).label.value;
}
function forwardArgsIndex() {
  return describe(arguments[0]).label.value;
}
function forwardArgsNestedArrow() {
  return (() => describe.call(...arguments).label.value)();
}

const argsProtoCfg = { label: "Quit Claude" };
const argsProtoBox = { __proto__: { get() { return forwardArgsCall(null, argsProtoCfg); } } };
const argsProxyCfg = { label: "New Conversation" };
const argsProxyBox = new Proxy({ get() { return forwardArgsCall(null, argsProxyCfg); } }, {});
const argsApplyCfg = { label: "Quit Claude" };
const argsIndexCfg = { label: "New Conversation" };
const argsArrowCfg = { label: "Quit Claude" };

const callDescribe = Function.prototype.call.bind(Object.getOwnPropertyDescriptors);
const callDescribeNull = Function.prototype.call.bind(describe, null);
const applyDescribe = Function.prototype.apply.bind(describe);
const boundProtoCfg = { label: "Quit Claude" };
const boundProtoBox = { __proto__: { get() { return callDescribe(null, boundProtoCfg).label.value; } } };
const boundProxyCfg = { label: "New Conversation" };
const boundProxyBox = new Proxy({ get() { return callDescribe(null, boundProxyCfg).label.value; } }, {});
const boundNullCfg = { label: "Quit Claude" };
const boundApplyCfg = { label: "New Conversation" };
const callCallCfg = { label: "Quit Claude" };
const fnExprCallBind = (() => {}).call.bind(describe);
const fnExprBindCfg = { label: "New Conversation" };

const visibleMenu = [{ label: "Quit Claude" }, { title: "New Conversation" }];
console.log(JSON.stringify({
  argsProtoLookup: items[argsProtoBox.get()],
  argsProtoHasOwn: Object.hasOwn(items, argsProtoBox.get()),
  argsProxyLookup: items[argsProxyBox.get()],
  argsProxyHasOwn: Object.hasOwn(items, argsProxyBox.get()),
  argsApplyLookup: items[forwardArgsApply(argsApplyCfg)],
  argsApplyHasOwn: Object.hasOwn(items, forwardArgsApply(argsApplyCfg)),
  argsIndexLookup: items[forwardArgsIndex(argsIndexCfg)],
  argsIndexHasOwn: Object.hasOwn(items, forwardArgsIndex(argsIndexCfg)),
  argsArrowLookup: items[forwardArgsNestedArrow(null, argsArrowCfg)],
  argsArrowHasOwn: Object.hasOwn(items, forwardArgsNestedArrow(null, argsArrowCfg)),
  boundProtoLookup: items[boundProtoBox.get()],
  boundProtoHasOwn: Object.hasOwn(items, boundProtoBox.get()),
  boundProxyLookup: items[boundProxyBox.get()],
  boundProxyHasOwn: Object.hasOwn(items, boundProxyBox.get()),
  boundNullLookup: items[callDescribeNull(boundNullCfg).label.value],
  boundNullHasOwn: Object.hasOwn(items, callDescribeNull(boundNullCfg).label.value),
  boundApplyLookup: items[applyDescribe(null, [boundApplyCfg]).label.value],
  boundApplyHasOwn: Object.hasOwn(items, applyDescribe(null, [boundApplyCfg]).label.value),
  callCallLookup: items[Function.prototype.call.call(describe, null, callCallCfg).label.value],
  callCallHasOwn: Object.hasOwn(items, Function.prototype.call.call(describe, null, callCallCfg).label.value),
  fnExprBindLookup: items[fnExprCallBind(null, fnExprBindCfg).label.value],
  fnExprBindHasOwn: Object.hasOwn(items, fnExprCallBind(null, fnExprBindCfg).label.value),
  menuLabel: visibleMenu[0].label,
  menuTitle: visibleMenu[1].title,
}));
"#;
        let (stats11, patched11) = patch_js_menu_literals_with_options(
            js_arguments_and_proto_call_bind,
            &dict,
            &JsPatchOptions::default(),
        );
        assert_eq!(stats11.replaced_count, 2, "patched11:\n{patched11}");
        let after11 = run_node(&patched11);
        assert_eq!(after11["argsProtoLookup"], 17);
        assert_eq!(after11["argsProtoHasOwn"], true);
        assert_eq!(after11["argsProxyLookup"], 19);
        assert_eq!(after11["argsProxyHasOwn"], true);
        assert_eq!(after11["argsApplyLookup"], 17);
        assert_eq!(after11["argsApplyHasOwn"], true);
        assert_eq!(after11["argsIndexLookup"], 19);
        assert_eq!(after11["argsIndexHasOwn"], true);
        assert_eq!(after11["argsArrowLookup"], 17);
        assert_eq!(after11["argsArrowHasOwn"], true);
        assert_eq!(after11["boundProtoLookup"], 17);
        assert_eq!(after11["boundProtoHasOwn"], true);
        assert_eq!(after11["boundProxyLookup"], 19);
        assert_eq!(after11["boundProxyHasOwn"], true);
        assert_eq!(after11["boundNullLookup"], 17);
        assert_eq!(after11["boundNullHasOwn"], true);
        assert_eq!(after11["boundApplyLookup"], 19);
        assert_eq!(after11["boundApplyHasOwn"], true);
        assert_eq!(after11["callCallLookup"], 17);
        assert_eq!(after11["callCallHasOwn"], true);
        assert_eq!(after11["fnExprBindLookup"], 19);
        assert_eq!(after11["fnExprBindHasOwn"], true);
        assert_eq!(after11["menuLabel"], "退出 Claude");
        assert_eq!(after11["menuTitle"], "新建对话");
    }

    #[test]
    fn ast_patcher_tracks_cross_file_cjs_and_esm_mapped_arguments_defaults_bound_user_fns_and_slice_call(
    ) {
        let mut dict = BTreeMap::new();
        dict.insert("Quit Claude".to_owned(), "退出 Claude".to_owned());
        dict.insert("New Conversation".to_owned(), "新建对话".to_owned());

        let run_node_script = |js: &str| -> serde_json::Value {
            let out = std::process::Command::new("node")
                .args(["-e", js])
                .output()
                .expect("node executable must be available");
            assert!(
                out.status.success(),
                "node failed:\nstderr={}\njs:\n{js}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).expect("parse node JSON")
        };

        // 1. Cross-file CJS & ESM module graph via `patch_js_modules_with_options`.
        let cjs_defs = r#"module.exports = { cfg: { label: "Quit Claude" } };"#;
        let cjs_use = r#"
const { cfg } = require("./defs.cjs");
const items = { "Quit Claude": 17 };
const menu = { label: "New Conversation" };
console.log(JSON.stringify([items[cfg.label] ?? null, menu.label]));
"#;
        let cjs_res = patch_js_modules_with_options(
            &[
                ("dist/defs.cjs".to_owned(), cjs_defs.to_owned()),
                ("dist/use.cjs".to_owned(), cjs_use.to_owned()),
            ],
            &dict,
            &JsPatchOptions::default(),
        );
        assert_eq!(
            cjs_res[0].0.replaced_count, 0,
            "exported op key must stay untouched: {}",
            cjs_res[0].1
        );
        assert_eq!(
            cjs_res[1].0.replaced_count, 1,
            "independent menu must translate: {}",
            cjs_res[1].1
        );

        let esm_defs = r#"export const cfg = { label: "Quit Claude" };"#;
        let esm_use = r#"
import { cfg } from "./defs.mjs";
const items = { "Quit Claude": 17 };
const menu = { label: "New Conversation" };
console.log(JSON.stringify([items[cfg.label] ?? null, menu.label]));
"#;
        let esm_res = patch_js_modules_with_options(
            &[
                ("dist/defs.mjs".to_owned(), esm_defs.to_owned()),
                ("dist/use.mjs".to_owned(), esm_use.to_owned()),
            ],
            &dict,
            &JsPatchOptions::default(),
        );
        assert_eq!(
            esm_res[0].0.replaced_count, 0,
            "exported ESM op key must stay untouched: {}",
            esm_res[0].1
        );
        assert_eq!(
            esm_res[1].0.replaced_count, 1,
            "independent ESM menu must translate: {}",
            esm_res[1].1
        );

        // Execute patched CJS & ESM modules in real Node.js!
        let tmp = std::env::temp_dir().join(format!(
            "cca_mod_graph_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("defs.cjs"), &cjs_res[0].1).unwrap();
        std::fs::write(tmp.join("use.cjs"), &cjs_res[1].1).unwrap();
        std::fs::write(tmp.join("defs.mjs"), &esm_res[0].1).unwrap();
        std::fs::write(tmp.join("use.mjs"), &esm_res[1].1).unwrap();
        for entry in ["use.cjs", "use.mjs"] {
            let out = std::process::Command::new("node")
                .arg(tmp.join(entry))
                .output()
                .expect("run node module");
            assert!(
                out.status.success(),
                "node {entry} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(
                parsed,
                serde_json::json!([17, "新建对话"]),
                "module {entry}"
            );
        }
        let _ = std::fs::remove_dir_all(&tmp);

        // 2. Non-strict bidirectional `arguments[0] <-> x`, strict & non-simple controls,
        //    default parameter initializers, `bind.apply` / `Reflect.apply`, all 6 user
        //    `f.bind(null, 0)` partial-application cases, and `Array.prototype.slice.call(arguments)`.
        let cases: &[(&str, &str)] = &[
            (
                "mapped_param_to_args",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f(x) { x = cfg; return desc(arguments[0]).label.value; }
const k = f({ label: "other" });
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "mapped_args_to_param",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f(x) { arguments[0] = cfg; return desc(x).label.value; }
const k = f({ label: "other" });
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "strict_control",
                r#"
"use strict";
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f(x) { x = { label: "other" }; return desc(arguments[0]).label.value; }
const k = f(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "nonsimple_control",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f(x = {}) { x = { label: "other" }; return desc(arguments[0]).label.value; }
const k = f(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "default_mixed",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f(copy = cfg) { return desc(copy).label.value; }
f({ label: "other" });
const k = f();
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "default_only_omitted",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f(copy = cfg) { return desc(copy).label.value; }
const k = f();
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "default_mixed_arguments",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f(x, copy = arguments[0]) { return desc(copy).label.value; }
f({ label: "other" }, { label: "other2" });
const k = f(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "default_mixed_arrow",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
const f = (x, copy = x) => desc(copy).label.value;
f({ label: "other" }, { label: "other2" });
const k = f(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "bind_apply",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
const callDesc = Function.prototype.bind.apply(Function.prototype.call, [desc]);
const k = callDesc(null, cfg).label.value;
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "reflect_bind_apply",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
const callDesc = Reflect.apply(Function.prototype.bind, Function.prototype.call, [desc]);
const k = callDesc(null, cfg).label.value;
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "simple_bound",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f(first, x) { return desc(x).label.value; }
const g = f.bind(null, 0);
const k = g(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "mixed_bound",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f(first, x) { return desc(x).label.value; }
f(0, { label: "other" });
const g = f.bind(null, 0);
const k = g(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "chained_bound",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f(a, b, x) { return desc(x).label.value; }
f(0, 1, { label: "other" });
const g = f.bind(null, 0).bind(null, 1);
const k = g(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "slice_call",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f() { const args = Array.prototype.slice.call(arguments); return desc(args[0]).label.value; }
const k = f(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "slice_literal_method",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f() { const args = [].slice.call(arguments); return desc(args[0]).label.value; }
const k = f(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "slice_prebound",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
const toArr = Function.prototype.call.bind(Array.prototype.slice);
function f() { const args = toArr(arguments); return desc(args[0]).label.value; }
const k = f(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
            (
                "array_from_control",
                r#"
const items = { "Quit Claude": 17 };
const desc = Object.getOwnPropertyDescriptors;
const cfg = { label: "Quit Claude" };
function f() { const args = Array.from(arguments); return desc(args[0]).label.value; }
const k = f(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#,
            ),
        ];

        for &(name, src) in cases {
            let (stats, patched) =
                patch_js_menu_literals_with_options(src, &dict, &JsPatchOptions::default());
            assert_eq!(
                stats.replaced_count, 2,
                "case '{name}' must translate both independent menu fields:\n{patched}"
            );
            let actual = run_node_script(&patched);
            assert_eq!(
                actual,
                serde_json::json!([17, true, "新建对话", "新建对话"]),
                "case '{name}' runtime result mismatch:\n{patched}"
            );
        }
    }

    #[test]
    fn enable_i18n_gate_ast_ignores_comments_strings_and_rejects_unrelated_calls() {
        let comment_only = "// Example: stats.get('enable_i18n', false)\nconst ok = 1;";
        let (scan1, out1) = patch_enable_i18n_gate_ast(comment_only);
        assert_eq!(scan1, EnableI18nGateScan::default());
        assert_eq!(out1, comment_only);

        let helptext = r#"const msg = "stats.get('enable_i18n', false)"; console.log(msg);"#;
        let (scan2, out2) = patch_enable_i18n_gate_ast(helptext);
        assert_eq!(scan2, EnableI18nGateScan::default());
        assert_eq!(out2, helptext);

        let unrelated_fn =
            r#"function forget(k, v) { return [k, v]; } forget("enable_i18n", false);"#;
        let (scan3, out3) = patch_enable_i18n_gate_ast(unrelated_fn);
        assert_eq!(scan3.recognized_count, 0);
        assert_eq!(scan3.changed_count, 0);
        assert_eq!(scan3.ambiguous_count, 1);
        assert_eq!(out3, unrelated_fn);

        let unresolved = r#"const a = stats.get('enable_i18n', false); const b = cfg["get"]("enable_i18n", !1);"#;
        let (scan, output) = patch_enable_i18n_gate_ast(unresolved);
        assert_eq!(scan.ambiguous_count, 2);
        assert_eq!(scan.changed_count, 0);
        assert_eq!(output, unresolved);

        let valid = r#"const stats = {get: (key, fallback) => fallback}, cfg = stats; const a = stats.get('enable_i18n', false); const b = cfg["get"]("enable_i18n", !1);"#;
        let (scan4, out4) = patch_enable_i18n_gate_ast(valid);
        assert_eq!(scan4.recognized_count, 2);
        assert_eq!(scan4.changed_count, 2);
        assert_eq!(scan4.ambiguous_count, 0);
        assert!(out4.contains("stats.get('enable_i18n', true)"));
        assert!(out4.contains(r#"cfg["get"]("enable_i18n", !0)"#));

        let run_node_inline = |script: &str| -> serde_json::Value {
            let out = std::process::Command::new("node")
                .args(["-e", script])
                .output()
                .expect("node executable must be available");
            assert!(
                out.status.success(),
                "node -e failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).expect("parse node JSON")
        };

        // Non-gate local mutating `.get(k, arg1)` alongside a real gate must stay untouched
        // (recognized=1, changed=1, ambiguous=0), never falsely rejected or mutated!
        let different_get = r#"
const flags = { get(k, fallback) { return fallback; } };
const prefs = { enable_i18n: "keep" };
const cache = {
  get(key, evict) {
    const cur = prefs[key];
    if (evict) delete prefs[key];
    return cur;
  },
};
const out = [flags.get("enable_i18n", false), cache.get("enable_i18n", false), prefs.enable_i18n ?? null];
console.log(JSON.stringify(out));
"#;
        let (scan5, out5) = patch_enable_i18n_gate_ast(different_get);
        assert_eq!(scan5.recognized_count, 1);
        assert_eq!(scan5.changed_count, 1);
        assert_eq!(scan5.ambiguous_count, 0);
        assert_eq!(
            run_node_inline(&out5),
            serde_json::json!([true, "keep", "keep"])
        );

        // Gate call inside an UpdateExpression computed member target (`counts[flags.get(...)]++`)
        // must be discovered and patched consistently with direct reads!
        let update_expr = r#"
const flags = { get(k, fallback) { return fallback; } };
const counts = { true: 0, false: 0 };
const first = flags.get("enable_i18n", false);
counts[flags.get("enable_i18n", false)]++;
console.log(JSON.stringify([first, counts]));
"#;
        let (scan6, out6) = patch_enable_i18n_gate_ast(update_expr);
        assert_eq!(scan6.recognized_count, 2);
        assert_eq!(scan6.changed_count, 2);
        assert_eq!(scan6.ambiguous_count, 0);
        assert_eq!(
            run_node_inline(&out6),
            serde_json::json!([true, { "true": 1, "false": 0 }])
        );

        // Interprocedural parameter receiver (`read(cache)`), source-order spread override
        // (`{ get: (k, f) => f, ...cache }`), and harmless telemetry/exposure counter (`reads++`)
        // paired with a pure control gate.
        let through_param = r#"
const flags = { get: (k, f) => f };
const prefs = { enable_i18n: "keep" };
const cache = { get(k, remove) { const v = prefs[k]; if (remove) delete prefs[k]; return v; } };
function read(obj) { return obj.get("enable_i18n", false); }
const x = flags.get("enable_i18n", false);
console.log(JSON.stringify([x, read(cache), prefs.enable_i18n ?? null]));
"#;
        let (scan7, out7) = patch_enable_i18n_gate_ast(through_param);
        assert_eq!(scan7.recognized_count, 1);
        assert_eq!(scan7.changed_count, 1);
        assert_eq!(scan7.ambiguous_count, 0);
        assert_eq!(
            run_node_inline(&out7),
            serde_json::json!([true, "keep", "keep"])
        );

        let spread_override = r#"
const flags = { get: (k, f) => f };
const prefs = { enable_i18n: "keep" };
const cache = { get(k, remove) { const v = prefs[k]; if (remove) delete prefs[k]; return v; } };
const target = { get: (k, f) => f, ...cache };
const x = flags.get("enable_i18n", false);
console.log(JSON.stringify([x, target.get("enable_i18n", false), prefs.enable_i18n ?? null]));
"#;
        let (scan8, out8) = patch_enable_i18n_gate_ast(spread_override);
        assert_eq!(scan8.recognized_count, 1);
        assert_eq!(scan8.changed_count, 1);
        assert_eq!(scan8.ambiguous_count, 0);
        assert_eq!(
            run_node_inline(&out8),
            serde_json::json!([true, "keep", "keep"])
        );

        let exposure_counter = r#"
let reads = 0;
const flags = { get(k, fallback) { reads++; return fallback; } };
const second = { get: (k, f) => f };
const a = flags.get("enable_i18n", false), b = second.get("enable_i18n", false);
console.log(JSON.stringify([a, b, reads]));
"#;
        let (scan9, out9) = patch_enable_i18n_gate_ast(exposure_counter);
        assert_eq!(scan9.recognized_count, 2);
        assert_eq!(scan9.changed_count, 2);
        assert_eq!(scan9.ambiguous_count, 0);
        assert_eq!(run_node_inline(&out9), serde_json::json!([true, true, 1]));

        let exposure_control = r#"
const flags = { get(k, fallback) { return fallback; } };
const second = { get: (k, f) => f };
const a = flags.get("enable_i18n", false), b = second.get("enable_i18n", false);
console.log(JSON.stringify([a, b]));
"#;
        let (scan10, out10) = patch_enable_i18n_gate_ast(exposure_control);
        assert_eq!(scan10.recognized_count, 2);
        assert_eq!(scan10.changed_count, 2);
        assert_eq!(scan10.ambiguous_count, 0);
        assert_eq!(run_node_inline(&out10), serde_json::json!([true, true]));
    }

    #[test]
    fn large_archive_protection_is_language_independent_and_tracks_readonly_changes() {
        let mut modules = vec![
            ArchiveJsModule {
                relative_path: "ui.mjs".into(),
                source: format!(r#"export const menu = {{ label: "Quit Claude", title: "New Conversation" }}; /*{}*/"#, " ".repeat(1024 * 1024)),
                read_only: false,
            },
            ArchiveJsModule {
                relative_path: "reader.mjs".into(),
                source: r#"import {menu} from "./ui.mjs"; const commands = {}; void commands[menu.label];"#.into(),
                read_only: true,
            },
        ];
        let patch = |modules: &[ArchiveJsModule], value: &str| {
            let dict = BTreeMap::from([
                ("Quit Claude".into(), "退出".into()),
                ("New Conversation".into(), value.into()),
            ]);
            patch_js_modules_with_archive_context(
                modules,
                &BTreeMap::new(),
                &dict,
                &JsPatchOptions::default(),
            )
            .remove(0)
            .1
        };
        for value in ["新建对话", "新增對話"] {
            let text = patch(&modules, value);
            assert!(text.contains("Quit Claude"));
            assert!(text.contains(value));
        }
        modules[1].source = "export const unused = 0;".into();
        assert!(patch(&modules, "新建对话").contains("退出"));
    }

    #[test]
    fn archive_context_resolution_interop_strict_mode_and_component_isolation_match_node() {
        let mut dict = BTreeMap::new();
        dict.insert("Quit Claude".into(), "退出 Claude".into());
        dict.insert("New Conversation".into(), "新建对话".into());

        let run_node_case = |files: &[(&str, String)], entry: &str| -> serde_json::Value {
            let tmp = std::env::temp_dir().join(format!(
                "cca_js_patch_arch_{}_{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            std::fs::create_dir_all(&tmp).unwrap();
            for (rel, body) in files {
                let p = tmp.join(rel);
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(&p, body).unwrap();
            }
            let out = std::process::Command::new("node")
                .arg(tmp.join(entry))
                .output()
                .expect("node executable must be available");
            let _ = std::fs::remove_dir_all(&tmp);
            assert!(
                out.status.success(),
                "node {entry} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            serde_json::from_slice(&out.stdout).expect("parse node JSON")
        };

        // 1. Directory package.json "main", extension priority (`cfg.js` before `cfg/index.js`,
        //    `onlydir/index.js` ignoring `onlydir.cjs`), `#imports`, ESM `?query#hash`, and
        //    CJS-to-ESM namespace/default interop when `module.exports` defines its own `.default`.
        let pkg_jsons = BTreeMap::from([
            (
                "package.json".to_owned(),
                r##"{"name":"app","imports":{"#cfg":"./sub/cfg-imp.cjs"}}"##.to_owned(),
            ),
            (
                "pkg/package.json".to_owned(),
                r#"{"main":"entry.cjs"}"#.to_owned(),
            ),
            (
                "node_modules/ext-cfg/package.json".to_owned(),
                r#"{"name":"ext-cfg","exports":{".":"./lib.cjs"}}"#.to_owned(),
            ),
        ]);
        let modules = vec![
            ArchiveJsModule {
                relative_path: "pkg/entry.cjs".into(),
                source: r#"module.exports = { label: "Quit Claude", default: { label: "dummy" } };"#.into(),
                read_only: false,
            },
            ArchiveJsModule {
                relative_path: "pkg/index.js".into(),
                source: r#"module.exports = { label: "decoy" };"#.into(),
                read_only: false,
            },
            ArchiveJsModule {
                relative_path: "sub/cfg-imp.cjs".into(),
                source: r#"module.exports = { label: "Quit Claude" };"#.into(),
                read_only: false,
            },
            ArchiveJsModule {
                relative_path: "node_modules/ext-cfg/lib.cjs".into(),
                source: r#"module.exports = { readKey(c) { return c.label; } };"#.into(),
                read_only: true,
            },
            ArchiveJsModule {
                relative_path: "esm-target.mjs".into(),
                source: r#"export const cfg = { label: "Quit Claude" };"#.into(),
                read_only: false,
            },
            ArchiveJsModule {
                relative_path: "barrel.mjs".into(),
                source: r#"export { default as reexported } from "./pkg/entry.cjs";"#.into(),
                read_only: false,
            },
            ArchiveJsModule {
                relative_path: "use.mjs".into(),
                source: r##"
import * as ns from "./pkg/entry.cjs";
import { reexported } from "./barrel.mjs";
import { cfg as qCfg } from "./esm-target.mjs?v=1#frag";
import { createRequire } from "node:module";
const req = createRequire(import.meta.url);
const fromPkg = req("./pkg");
const fromSubpath = req("#cfg");
const ext = req("ext-cfg");
const local = { label: "Quit Claude" };
const dyn = await import("./pkg/entry.cjs");
const items = { "Quit Claude": 17 };
const keys = [ns.default.label, reexported.label, dyn.default.label, qCfg.label, fromPkg.label, fromSubpath.label, ext.readKey(local)];
const ok = keys.every((k) => items[k] === 17 && Object.hasOwn(items, k));
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([ok ? 17 : null, ok, menu.label, menu.title]));
"##
                .into(),
                read_only: false,
            },
            // Disconnected module must still translate its own menu even when another component has an
            // unresolved external package require (`require("missing-third-party")`).
            ArchiveJsModule {
                relative_path: "isolated-ui.cjs".into(),
                source: r#"const menu = { label: "New Conversation", title: "New Conversation" }; console.log(JSON.stringify([menu.label, menu.title]));"#.into(),
                read_only: false,
            },
            ArchiveJsModule {
                relative_path: "external-side.cjs".into(),
                source: r#"const x = require("missing-third-party"); const items = { "Quit Claude": 17 }; void items[x.label];"#.into(),
                read_only: false,
            },
        ];

        let results = patch_js_modules_with_archive_context(
            &modules,
            &pkg_jsons,
            &dict,
            &JsPatchOptions::default(),
        );
        assert_eq!(results.len(), modules.len());
        // Read-only `node_modules` entry must remain unmodified.
        assert_eq!(results[3].1, modules[3].source);
        // Disconnected `isolated-ui.cjs` must translate both menu fields!
        assert_eq!(results[7].0.replaced_count, 2);

        let mut disk_files: Vec<(&str, String)> = pkg_jsons
            .iter()
            .map(|(p, s)| (p.as_str(), s.clone()))
            .collect();
        for (m, (_, patched)) in modules.iter().zip(results.iter()) {
            disk_files.push((m.relative_path.as_str(), patched.clone()));
        }
        assert_eq!(
            run_node_case(&disk_files, "use.mjs"),
            serde_json::json!([17, true, "新建对话", "新建对话"])
        );
        assert_eq!(
            run_node_case(&disk_files, "isolated-ui.cjs"),
            serde_json::json!(["新建对话", "新建对话"])
        );

        // 2. Single-file `.js` under ancestor `package.json` `"type": "module"` is strict ESM
        //    (so `arguments[0] = cfg` does NOT mutate `x`, and independent menus stay translated).
        let strict_pkgs =
            BTreeMap::from([("package.json".to_owned(), r#"{"type":"module"}"#.to_owned())]);
        let strict_mods = vec![ArchiveJsModule {
            relative_path: "single.js".into(),
            source: r#"
const items = { "Quit Claude": 17 };
const cfg = { label: "Quit Claude" };
function f(x) { arguments[0] = { label: "other" }; return x.label; }
const k = f(cfg);
const menu = { label: "New Conversation", title: "New Conversation" };
console.log(JSON.stringify([items[k] ?? null, Object.hasOwn(items, k), menu.label, menu.title]));
"#
            .into(),
            read_only: false,
        }];
        let strict_res = patch_js_modules_with_archive_context(
            &strict_mods,
            &strict_pkgs,
            &dict,
            &JsPatchOptions::default(),
        );
        assert_eq!(strict_res[0].0.replaced_count, 2);
        let strict_files = vec![
            ("package.json", strict_pkgs["package.json"].clone()),
            ("single.js", strict_res[0].1.clone()),
        ];
        assert_eq!(
            run_node_case(&strict_files, "single.js"),
            serde_json::json!([17, true, "新建对话", "新建对话"])
        );

        // 3. Node.js-exact resolver rules: condition declaration order (`default`/`node` before
        //    `require`/`import`), `*` longest-prefix precedence, `PACKAGE_SELF_RESOLVE`, CJS
        //    trailing-slash directory resolution, ESM `%20` URL percent-decoding, `createRequire`
        //    custom base URL (`new URL('./sub/stub.cjs', import.meta.url)`), local ESM `require`/
        //    `module`, and CJS reassigned `require = (name) => real`.
        for (case_name, entry, pkg_entries, mod_entries) in [
            (
                "defaultfirst_cjs",
                "main.cjs",
                vec![(
                    "package.json",
                    r##"{"imports":{"#cfg":{"default":"./ok.cjs","require":"./decoy.cjs","import":"./decoy.cjs"}}}"##,
                )],
                vec![
                    ("ok.cjs", r#"module.exports={label:"Quit Claude"};"#),
                    ("decoy.cjs", r#"module.exports={label:"decoy"};"#),
                    (
                        "main.cjs",
                        r##"const cfg=require("#cfg");const items={"Quit Claude":17},menu={label:"New Conversation",title:"New Conversation"};const k=cfg.label;console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"##,
                    ),
                ],
            ),
            (
                "nodefirst_cjs",
                "main.cjs",
                vec![(
                    "package.json",
                    r##"{"imports":{"#cfg":{"node":"./ok.cjs","require":"./decoy.cjs","import":"./decoy.cjs"}}}"##,
                )],
                vec![
                    ("ok.cjs", r#"module.exports={label:"Quit Claude"};"#),
                    ("decoy.cjs", r#"module.exports={label:"decoy"};"#),
                    (
                        "main.cjs",
                        r##"const cfg=require("#cfg");const items={"Quit Claude":17},menu={label:"New Conversation",title:"New Conversation"};const k=cfg.label;console.log(JSON.stringify([items[k]??null,Object.hasOwn(items,k),menu.label,menu.title]));"##,
                    ),
                ],
            ),
            (
                "star_precedence_and_self_ref",
                "main.cjs",
                vec![(
                    "package.json",
                    r##"{"name":"app-self","exports":"./self.cjs","imports":{"#x/*":"./lib/*/decoy.cjs","#x/special/*":"./lib/*/ok.cjs"}}"##,
                )],
                vec![
                    (
                        "lib/special/a/decoy.cjs",
                        r#"module.exports={label:"decoy"};"#,
                    ),
                    ("lib/a/ok.cjs", r#"module.exports={label:"Quit Claude"};"#),
                    ("self.cjs", r#"module.exports={label:"Quit Claude"};"#),
                    (
                        "node_modules/app-self/index.js",
                        r#"module.exports={label:"decoy"};"#,
                    ),
                    (
                        "main.cjs",
                        r##"const a=require("#x/special/a"),b=require("app-self");const items={"Quit Claude":17},menu={label:"New Conversation",title:"New Conversation"};const ok=items[a.label]===17&&Object.hasOwn(items,a.label)&&items[b.label]===17&&Object.hasOwn(items,b.label);console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"##,
                    ),
                ],
            ),
            (
                "slash_cjs_and_url_space_and_create_require_base",
                "main.mjs",
                vec![("package.json", r#"{"type":"commonjs"}"#)],
                vec![
                    ("lib.js", r#"module.exports={label:"decoy"};"#),
                    ("lib/index.js", r#"module.exports={label:"Quit Claude"};"#),
                    ("file space.cjs", r#"module.exports={label:"Quit Claude"};"#),
                    ("file%20space.cjs", r#"module.exports={label:"decoy"};"#),
                    ("cfg.cjs", r#"module.exports={label:"decoy"};"#),
                    ("sub/cfg.cjs", r#"module.exports={label:"Quit Claude"};"#),
                    ("sub/stub.cjs", r#""#),
                    (
                        "main.mjs",
                        r#"import sp from "./file%20space.cjs";import {createRequire} from "node:module";const rootReq=createRequire(import.meta.url);const subReq=createRequire(new URL("./sub/stub.cjs",import.meta.url));const dirCfg=rootReq("./lib/");const subCfg=subReq("./cfg.cjs");const items={"Quit Claude":17},menu={label:"New Conversation",title:"New Conversation"};const ok=[sp.label,dirCfg.label,subCfg.label].every(k=>items[k]===17&&Object.hasOwn(items,k));console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"#,
                    ),
                ],
            ),
            (
                "local_require_and_module_in_esm_and_rebound_cjs",
                "main.mjs",
                vec![("package.json", r#"{"type":"commonjs"}"#)],
                vec![
                    ("actual.cjs", r#"module.exports={label:"Quit Claude"};"#),
                    ("other.cjs", r#"module.exports={label:"decoy"};"#),
                    (
                        "rebound.cjs",
                        r#"const real=require("./actual.cjs");require=(name)=>real;module.exports=require("./other.cjs");"#,
                    ),
                    (
                        "main.mjs",
                        r#"import real from "./actual.cjs";import reb from "./rebound.cjs";const require=(name)=>real;const module={require(){return real;}};const a=require("./other.cjs"),b=module.require("./other.cjs");const items={"Quit Claude":17},menu={label:"New Conversation",title:"New Conversation"};const ok=[a.label,b.label,reb.label].every(k=>items[k]===17&&Object.hasOwn(items,k));console.log(JSON.stringify([ok?17:null,ok,menu.label,menu.title]));"#,
                    ),
                ],
            ),
        ] {
            let pkgs: BTreeMap<String, String> = pkg_entries
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v.to_owned()))
                .collect();
            let mods: Vec<ArchiveJsModule> = mod_entries
                .into_iter()
                .map(|(p, s)| ArchiveJsModule {
                    relative_path: p.to_owned(),
                    source: s.to_owned(),
                    read_only: p.starts_with("node_modules/"),
                })
                .collect();
            let res = patch_js_modules_with_archive_context(
                &mods,
                &pkgs,
                &dict,
                &JsPatchOptions::default(),
            );
            let mut files: Vec<(&str, String)> =
                pkgs.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
            for (m, (_, patched)) in mods.iter().zip(res.iter()) {
                files.push((m.relative_path.as_str(), patched.clone()));
            }
            assert_eq!(
                run_node_case(&files, entry),
                serde_json::json!([17, true, "新建对话", "新建对话"]),
                "Node resolver edge case '{case_name}' failed"
            );
        }
    }
}
