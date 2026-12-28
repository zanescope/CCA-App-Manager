//! Structural main-window preload resolver for standalone Antigravity App archives.
//!
//! Unlike the legacy single-window shell, the standalone Antigravity App spawns multiple helper
//! windows (`wizardPreload.js`, `catcherPreload.js`, `sshPromptPreload.js`, `capturePreload.js`,
//! `mcpAppViewPreload.js`, etc.) alongside the primary Hub window (`dist/preload.js`).
//!
//! Resolution order in `asar_patch::plan_antigravity`:
//! 1. Exact `(clientVersion, asarSha256)` pin in `pack.preload_anchors` (fast path).
//! 2. This structural resolver: walks the local module graph reachable from `package.json`'s
//!    `main` entry using `oxc_parser`, verifies an embedded (non-unpacked, non-symlink)
//!    `preload.{js,cjs,mjs}` entry is uniquely wired into `webPreferences.preload` in a
//!    main-process module that constructs a non-modal `BrowserWindow`, and fails
//!    closed with `AntigravityError::UnverifiedAppBuild` if absent, dynamic-only, or ambiguous.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::collections::{HashMap, HashSet, VecDeque};

use oxc_allocator::Allocator;
use oxc_ast::ast::*;

use crate::preload_resolver::{
    expr_is_import_meta_url, normalize_archive_rel_path, parse_js, resolve_main_js_entry,
    static_string_expr, unwrap_paren,
};
use crate::{AntigravityError, Result};

const MAX_VISITED_MODULES: usize = 256;

pub(crate) fn is_main_preload_basename(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or_default();
    let Some((stem, "js" | "cjs" | "mjs")) = name.rsplit_once('.') else {
        return false;
    };
    stem == "preload"
        || stem
            .strip_prefix("preload")
            .and_then(|s| s.strip_prefix(['.', '-', '_']))
            .is_some_and(|tag| {
                !tag.is_empty()
                    && tag
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            })
}

fn resolve_local_js_module(
    parsed: &asar_core::ParsedAsar,
    base_dir: &str,
    raw_spec: &str,
) -> Option<String> {
    let cleaned = raw_spec.trim().replace('\\', "/");
    if !(cleaned == "."
        || cleaned == ".."
        || cleaned.starts_with("./")
        || cleaned.starts_with("../"))
    {
        return None;
    }
    let norm = if cleaned == "." {
        base_dir.to_owned()
    } else {
        normalize_archive_rel_path(base_dir, &cleaned)?
    };
    let is_embedded = |path: &str| {
        let lower = path.to_ascii_lowercase();
        !lower.starts_with("node_modules/")
            && !lower.contains("/node_modules/")
            && parsed
                .entry(path)
                .is_some_and(|e| e.offset.is_some() && !e.unpacked && !e.is_symlink)
    };
    if !norm.is_empty() {
        if is_embedded(&norm) {
            return Some(norm);
        }
        for ext in [".js", ".cjs", ".mjs"] {
            let with_ext = format!("{norm}{ext}");
            if is_embedded(&with_ext) {
                return Some(with_ext);
            }
        }
    }
    for idx in ["index.js", "index.cjs", "index.mjs"] {
        let candidate = if norm.is_empty() {
            idx.to_owned()
        } else {
            format!("{norm}/{idx}")
        };
        if is_embedded(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_dirname_expr(expr: &Expression<'_>) -> bool {
    match unwrap_paren(expr) {
        Expression::Identifier(id) => id.name.as_str() == "__dirname",
        Expression::StaticMemberExpression(m) if m.property.name.as_str() == "dirname" => {
            matches!(unwrap_paren(&m.object), Expression::ImportMeta(_))
        }
        _ => false,
    }
}

fn is_path_join_or_resolve_callee(callee: &Expression<'_>) -> bool {
    let Expression::StaticMemberExpression(member) = unwrap_paren(callee) else {
        return false;
    };
    if !matches!(member.property.name.as_str(), "join" | "resolve") {
        return false;
    }
    match unwrap_paren(&member.object) {
        // `path.join(...)`, `path_1.join(...)`
        Expression::Identifier(id) => {
            let lower = id.name.as_str().to_ascii_lowercase();
            lower == "path" || lower.starts_with("path_") || lower.ends_with("path")
        }
        // `path_1.default.join(...)`, `path.posix.join(...)`, `path.win32.join(...)`
        Expression::StaticMemberExpression(inner) => {
            matches!(inner.property.name.as_str(), "default" | "posix" | "win32")
        }
        // `require('path').join(...)`, `require('node:path').resolve(...)`
        Expression::CallExpression(call) => {
            matches!(unwrap_paren(&call.callee), Expression::Identifier(id) if id.name.as_str() == "require")
                && call
                    .arguments
                    .first()
                    .and_then(|arg| arg.as_expression())
                    .and_then(static_string_expr)
                    .is_some_and(|s| {
                        matches!(
                            s.as_str(),
                            "path" | "node:path" | "path/posix" | "node:path/posix"
                        )
                    })
        }
        _ => false,
    }
}

fn resolve_static_preload_expr(
    expr: &Expression<'_>,
    mod_dir: &str,
    local_paths: &HashMap<String, Option<String>>,
) -> Option<String> {
    match unwrap_paren(expr) {
        Expression::Identifier(id) => local_paths.get(id.name.as_str()).cloned().flatten(),
        Expression::CallExpression(call) => {
            // `path.join(__dirname, 'preload.js')` / `path_1.default.join(__dirname, 'preload.js')`
            if is_path_join_or_resolve_callee(&call.callee) {
                let first = call.arguments.first()?.as_expression()?;
                if !is_dirname_expr(first) {
                    return None;
                }
                let mut rel_parts = Vec::new();
                for arg in call.arguments.iter().skip(1) {
                    let seg = static_string_expr(arg.as_expression()?)?;
                    rel_parts.push(seg);
                }
                if rel_parts.is_empty() {
                    return None;
                }
                return normalize_archive_rel_path(mod_dir, &rel_parts.join("/"));
            }
            // `fileURLToPath(new URL('./preload.js', import.meta.url))`
            let is_file_url_to_path = match unwrap_paren(&call.callee) {
                Expression::Identifier(id) => id.name.as_str() == "fileURLToPath",
                Expression::StaticMemberExpression(m) => {
                    m.property.name.as_str() == "fileURLToPath"
                }
                _ => false,
            };
            if is_file_url_to_path {
                let first = call.arguments.first()?.as_expression()?;
                return resolve_static_preload_expr(first, mod_dir, local_paths);
            }
            None
        }
        Expression::NewExpression(new_expr) => {
            let is_url = matches!(
                unwrap_paren(&new_expr.callee),
                Expression::Identifier(id) if id.name.as_str() == "URL"
            );
            if is_url && new_expr.arguments.len() >= 2 {
                let rel = static_string_expr(new_expr.arguments[0].as_expression()?)?;
                let base = new_expr.arguments[1].as_expression()?;
                if expr_is_import_meta_url(base) {
                    return normalize_archive_rel_path(mod_dir, &rel);
                }
            }
            None
        }
        Expression::StaticMemberExpression(m) if m.property.name.as_str() == "pathname" => {
            resolve_static_preload_expr(&m.object, mod_dir, local_paths)
        }
        Expression::BinaryExpression(bin)
            if bin.operator == oxc_syntax::operator::BinaryOperator::Addition =>
        {
            if is_dirname_expr(&bin.left) {
                let suffix = static_string_expr(&bin.right)?;
                let trimmed = suffix.trim_start_matches(['/', '\\']);
                if !trimmed.is_empty() {
                    return normalize_archive_rel_path(mod_dir, trimmed);
                }
            }
            None
        }
        Expression::TemplateLiteral(tpl)
            if tpl.expressions.len() == 1
                && tpl.quasis.len() == 2
                && tpl.quasis[0].value.raw.is_empty()
                && is_dirname_expr(&tpl.expressions[0]) =>
        {
            let tail = tpl.quasis[1]
                .value
                .cooked
                .as_ref()
                .and_then(|c| c.as_str())?;
            let trimmed = tail.trim_start_matches(['/', '\\']);
            if !trimmed.is_empty() {
                normalize_archive_rel_path(mod_dir, trimmed)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn property_key_name(key: &PropertyKey<'_>) -> Option<String> {
    key.static_name()
        .and_then(|n| n.as_str().map(str::to_owned))
        .or_else(|| key.as_expression().and_then(static_string_expr))
}

fn is_window_ctor_callee(callee: &Expression<'_>) -> bool {
    match unwrap_paren(callee) {
        // A WebContentsView is a child surface, never the owning Hub window.
        Expression::Identifier(id) => id.name == "BrowserWindow",
        Expression::StaticMemberExpression(m) => m.property.name == "BrowserWindow",
        Expression::ComputedMemberExpression(m) => {
            static_string_expr(&m.expression).is_some_and(|s| s == "BrowserWindow")
        }
        _ => false,
    }
}

// A later spread can override the field. Accept only plain object literals
// (including both arms of a conditional) with known, unrelated keys.
fn spread_excludes_field(expr: &Expression<'_>, name: &str) -> bool {
    let excludes = |value: &Expression<'_>| {
        let Expression::ObjectExpression(obj) = unwrap_paren(value) else {
            return false;
        };
        obj.properties.iter().all(|prop| {
            matches!(prop, ObjectPropertyKind::ObjectProperty(p)
                if p.key.as_expression().is_none() && p.kind == PropertyKind::Init
                    && property_key_name(&p.key).is_some_and(|key| key != name))
        })
    };
    match unwrap_paren(expr) {
        Expression::ConditionalExpression(cond) => {
            excludes(&cond.consequent) && excludes(&cond.alternate)
        }
        other => excludes(other),
    }
}

// Only extract a preload through the actual constructor argument. Unrelated
// configuration objects in the same bundle must not influence the patch target.
fn object_field<'a, 'b>(expr: &'b Expression<'a>, name: &str) -> Option<&'b Expression<'a>> {
    let Expression::ObjectExpression(obj) = unwrap_paren(expr) else {
        return None;
    };
    for prop in obj.properties.iter().rev() {
        match prop {
            ObjectPropertyKind::SpreadProperty(spread) => {
                if !spread_excludes_field(&spread.argument, name) {
                    return None;
                }
            }
            ObjectPropertyKind::ObjectProperty(p) => {
                if property_key_name(&p.key)? == name {
                    return Some(&p.value);
                }
            }
        }
    }
    None
}

type PropertyVisitor<'a> = dyn FnMut(&str, &Expression<'_>) + 'a;

/// Share the standalone shell's structural JS walk with the native display-field pass.
pub(super) fn visit_display_properties(
    source: &str,
    esm: bool,
    visit: &mut PropertyVisitor<'_>,
) -> bool {
    let allocator = Allocator::default();
    let kind = if esm {
        oxc_span::SourceType::mjs()
    } else {
        oxc_span::SourceType::cjs()
    };
    let parsed = oxc_parser::Parser::new(&allocator, source, kind).parse();
    if parsed.fatal_error || !parsed.diagnostics.is_empty() {
        return false;
    }
    let mut scan = ModuleScan::new("");
    scan.property_visitor = Some(visit);
    scan.walk_program(&parsed.program);
    true
}

#[derive(Clone)]
enum WindowRole {
    Auxiliary,
    Primary(String),
}

struct ModuleScan<'a> {
    property_visitor: Option<&'a mut PropertyVisitor<'a>>,
    mod_dir: &'a str,
    local_specs: Vec<String>,
    has_window_ctor: bool,
    local_paths: HashMap<String, Option<String>>,
    window_options: HashMap<String, Option<WindowRole>>,
    resolved_preloads: Vec<String>,
    saw_unresolvable_preload: bool,
}

impl<'a> ModuleScan<'a> {
    fn new(mod_dir: &'a str) -> Self {
        Self {
            mod_dir,
            local_specs: Vec::new(),
            has_window_ctor: false,
            local_paths: HashMap::new(),
            window_options: HashMap::new(),
            resolved_preloads: Vec::new(),
            saw_unresolvable_preload: false,
            property_visitor: None,
        }
    }

    fn record_local_binding(&mut self, name: &str, init: Option<&Expression<'_>>) {
        let resolved =
            init.and_then(|e| resolve_static_preload_expr(e, self.mod_dir, &self.local_paths));
        match self.local_paths.get_mut(name) {
            Some(existing) => {
                // Multiple declarations/assignments invalidate static single-value assumption.
                *existing = None;
            }
            None => {
                self.local_paths.insert(name.to_owned(), resolved);
            }
        }
    }

    fn window_preload(&self, arg: &Expression<'_>) -> Option<WindowRole> {
        if let Expression::Identifier(id) = unwrap_paren(arg) {
            return self.window_options.get(id.name.as_str()).cloned().flatten();
        }
        if matches!(object_field(arg,"modal"),Some(Expression::BooleanLiteral(value)) if value.value)
            && object_field(arg, "parent")
                .is_some_and(|owner| !matches!(owner, Expression::NullLiteral(_)))
        {
            return Some(WindowRole::Auxiliary);
        }
        let preferences = object_field(arg, "webPreferences")?;
        let value = object_field(preferences, "preload")?;
        resolve_static_preload_expr(value, self.mod_dir, &self.local_paths).map(WindowRole::Primary)
    }

    fn invalidate_binding(&mut self, name: &str) {
        self.window_options.insert(name.to_owned(), None);
        self.local_paths.insert(name.to_owned(), None);
    }

    fn walk_program(&mut self, program: &Program<'_>) {
        // First pass: collect single-assignment module-level path bindings so forward refs work.
        for stmt in &program.body {
            if let Statement::VariableDeclaration(decl) = stmt {
                for d in &decl.declarations {
                    if let BindingPattern::BindingIdentifier(id) = &d.id {
                        self.record_local_binding(id.name.as_str(), d.init.as_ref());
                    }
                }
            }
        }
        for stmt in &program.body {
            self.walk_stmt(stmt);
        }
    }

    fn walk_stmt(&mut self, stmt: &Statement<'_>) {
        match stmt {
            Statement::ImportDeclaration(imp) => {
                if let Some(spec) = imp.source.value.as_str() {
                    self.local_specs.push(spec.to_owned());
                }
            }
            Statement::ExportAllDeclaration(exp) => {
                if let Some(spec) = exp.source.value.as_str() {
                    self.local_specs.push(spec.to_owned());
                }
            }
            Statement::ExportFromDeclaration(exp) => {
                if let Some(spec) = exp.source.value.as_str() {
                    self.local_specs.push(spec.to_owned());
                }
            }
            Statement::ExportDeclaration(exp) => {
                self.walk_decl(&exp.declaration);
            }
            Statement::ExportDefaultDeclaration(exp) => match &exp.declaration {
                ExportDefaultDeclarationKind::FunctionDeclaration(f) => self.walk_function(f),
                ExportDefaultDeclarationKind::ClassDeclaration(c) => self.walk_class(c),
                other => {
                    if let Some(e) = other.as_expression() {
                        self.walk_expr(e);
                    }
                }
            },
            Statement::BlockStatement(b) => {
                for s in &b.body {
                    self.walk_stmt(s);
                }
            }
            Statement::ExpressionStatement(e) => self.walk_expr(&e.expression),
            Statement::ReturnStatement(r) => {
                if let Some(arg) = &r.argument {
                    self.walk_expr(arg);
                }
            }
            Statement::ThrowStatement(t) => self.walk_expr(&t.argument),
            Statement::IfStatement(i) => {
                self.walk_expr(&i.test);
                self.walk_stmt(&i.consequent);
                if let Some(alt) = &i.alternate {
                    self.walk_stmt(alt);
                }
            }
            Statement::WhileStatement(w) => {
                self.walk_expr(&w.test);
                self.walk_stmt(&w.body);
            }
            Statement::DoWhileStatement(d) => {
                self.walk_stmt(&d.body);
                self.walk_expr(&d.test);
            }
            Statement::ForStatement(f) => {
                if let Some(init) = &f.init {
                    match init {
                        ForStatementInit::VariableDeclaration(v) => self.walk_var_decl(v),
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.walk_expr(e);
                            }
                        }
                    }
                }
                if let Some(test) = &f.test {
                    self.walk_expr(test);
                }
                if let Some(upd) = &f.update {
                    self.walk_expr(upd);
                }
                self.walk_stmt(&f.body);
            }
            Statement::ForInStatement(f) => {
                self.walk_expr(&f.right);
                self.walk_stmt(&f.body);
            }
            Statement::ForOfStatement(f) => {
                self.walk_expr(&f.right);
                self.walk_stmt(&f.body);
            }
            Statement::SwitchStatement(s) => {
                self.walk_expr(&s.discriminant);
                for c in &s.cases {
                    if let Some(test) = &c.test {
                        self.walk_expr(test);
                    }
                    for st in &c.consequent {
                        self.walk_stmt(st);
                    }
                }
            }
            Statement::TryStatement(t) => {
                for st in &t.block.body {
                    self.walk_stmt(st);
                }
                if let Some(h) = &t.handler {
                    for st in &h.body.body {
                        self.walk_stmt(st);
                    }
                }
                if let Some(f) = &t.finalizer {
                    for st in &f.body {
                        self.walk_stmt(st);
                    }
                }
            }
            Statement::LabeledStatement(l) => self.walk_stmt(&l.body),
            Statement::WithStatement(w) => {
                self.walk_expr(&w.object);
                self.walk_stmt(&w.body);
            }
            Statement::VariableDeclaration(v) => self.walk_var_decl(v),
            Statement::FunctionDeclaration(f) => self.walk_function(f),
            Statement::ClassDeclaration(c) => self.walk_class(c),
            _ => {}
        }
    }

    fn walk_decl(&mut self, decl: &Declaration<'_>) {
        match decl {
            Declaration::VariableDeclaration(v) => self.walk_var_decl(v),
            Declaration::FunctionDeclaration(f) => self.walk_function(f),
            Declaration::ClassDeclaration(c) => self.walk_class(c),
            _ => {}
        }
    }

    fn walk_var_decl(&mut self, decl: &VariableDeclaration<'_>) {
        for d in &decl.declarations {
            if let Some(init) = &d.init {
                if let BindingPattern::BindingIdentifier(id) = &d.id {
                    let preload = self.window_preload(init);
                    self.window_options
                        .entry(id.name.to_string())
                        .and_modify(|bound| *bound = None)
                        .or_insert(preload);
                    if !self.local_paths.contains_key(id.name.as_str()) {
                        let resolved =
                            resolve_static_preload_expr(init, self.mod_dir, &self.local_paths);
                        self.local_paths
                            .insert(id.name.as_str().to_owned(), resolved);
                    }
                }
                self.walk_expr(init);
            }
        }
    }

    fn walk_function(&mut self, func: &Function<'_>) {
        if let Some(body) = &func.body {
            for stmt in &body.statements {
                self.walk_stmt(stmt);
            }
        }
    }

    fn walk_class(&mut self, class: &Class<'_>) {
        for elem in &class.body.body {
            match elem {
                ClassElement::MethodDefinition(m) => self.walk_function(&m.value),
                ClassElement::PropertyDefinition(p) => {
                    if let Some(v) = &p.value {
                        self.walk_expr(v);
                    }
                }
                ClassElement::StaticBlock(b) => {
                    for st in &b.body {
                        self.walk_stmt(st);
                    }
                }
                _ => {}
            }
        }
    }

    fn walk_expr(&mut self, expr: &Expression<'_>) {
        match expr {
            Expression::ParenthesizedExpression(p) => self.walk_expr(&p.expression),
            Expression::TSAsExpression(t) => self.walk_expr(&t.expression),
            Expression::TSSatisfiesExpression(t) => self.walk_expr(&t.expression),
            Expression::TSNonNullExpression(t) => self.walk_expr(&t.expression),
            Expression::TSTypeAssertion(t) => self.walk_expr(&t.expression),
            Expression::TSInstantiationExpression(t) => self.walk_expr(&t.expression),
            Expression::SequenceExpression(seq) => {
                for e in &seq.expressions {
                    self.walk_expr(e);
                }
            }
            Expression::ArrayExpression(arr) => {
                for elem in &arr.elements {
                    match elem {
                        ArrayExpressionElement::SpreadElement(s) => self.walk_expr(&s.argument),
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.walk_expr(e);
                            }
                        }
                    }
                }
            }
            Expression::ObjectExpression(obj) => {
                for prop in &obj.properties {
                    match prop {
                        ObjectPropertyKind::ObjectProperty(p) => {
                            if let (Some(visitor), PropertyKey::StaticIdentifier(id)) =
                                (&mut self.property_visitor, &p.key)
                            {
                                if !p.method && p.kind == PropertyKind::Init {
                                    visitor(id.name.as_str(), &p.value);
                                }
                            }
                            self.walk_expr(&p.value);
                        }
                        ObjectPropertyKind::SpreadProperty(s) => self.walk_expr(&s.argument),
                    }
                }
            }
            Expression::CallExpression(call) => {
                let is_require = match unwrap_paren(&call.callee) {
                    Expression::Identifier(id) => id.name.as_str() == "require",
                    Expression::StaticMemberExpression(m) => m.property.name.as_str() == "require",
                    _ => false,
                };
                if is_require {
                    if let Some(spec) = call
                        .arguments
                        .first()
                        .and_then(|a| a.as_expression())
                        .and_then(static_string_expr)
                    {
                        self.local_specs.push(spec);
                    }
                }
                self.walk_expr(&call.callee);
                for arg in &call.arguments {
                    match arg {
                        Argument::SpreadElement(s) => self.walk_expr(&s.argument),
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.walk_expr(e);
                            }
                        }
                    }
                }
            }
            Expression::NewExpression(new_expr) => {
                if is_window_ctor_callee(&new_expr.callee) {
                    self.has_window_ctor = true;
                    if let Some(arg) = new_expr
                        .arguments
                        .first()
                        .and_then(|arg| arg.as_expression())
                    {
                        match self.window_preload(arg) {
                            Some(WindowRole::Primary(path)) => self.resolved_preloads.push(path),
                            Some(WindowRole::Auxiliary) => (),
                            None => self.saw_unresolvable_preload = true,
                        }
                    }
                }
                self.walk_expr(&new_expr.callee);
                for arg in &new_expr.arguments {
                    match arg {
                        Argument::SpreadElement(s) => self.walk_expr(&s.argument),
                        other => {
                            if let Some(e) = other.as_expression() {
                                self.walk_expr(e);
                            }
                        }
                    }
                }
            }
            Expression::ImportExpression(imp) => {
                if let Some(spec) = static_string_expr(&imp.source) {
                    self.local_specs.push(spec);
                }
                self.walk_expr(&imp.source);
            }
            Expression::FunctionExpression(f) => self.walk_function(f),
            Expression::ArrowFunctionExpression(f) => match &f.body {
                ArrowFunctionBody::FunctionBody(b) => {
                    for st in &b.statements {
                        self.walk_stmt(st);
                    }
                }
                other => {
                    if let Some(e) = other.as_expression() {
                        self.walk_expr(e);
                    }
                }
            },
            Expression::ClassExpression(c) => self.walk_class(c),
            Expression::AssignmentExpression(a) => {
                if let AssignmentTarget::AssignmentTargetIdentifier(id) = &a.left {
                    self.invalidate_binding(id.name.as_str());
                } else if let AssignmentTarget::StaticMemberExpression(m) = &a.left {
                    let mut base = &m.object;
                    while let Expression::StaticMemberExpression(member) = unwrap_paren(base) {
                        base = &member.object;
                    }
                    if let Expression::Identifier(id) = unwrap_paren(base) {
                        self.invalidate_binding(id.name.as_str());
                    }
                }
                self.walk_expr(&a.right);
            }
            Expression::ConditionalExpression(c) => {
                self.walk_expr(&c.test);
                self.walk_expr(&c.consequent);
                self.walk_expr(&c.alternate);
            }
            Expression::LogicalExpression(l) => {
                self.walk_expr(&l.left);
                self.walk_expr(&l.right);
            }
            Expression::BinaryExpression(b) => {
                self.walk_expr(&b.left);
                self.walk_expr(&b.right);
            }
            Expression::UnaryExpression(u) => self.walk_expr(&u.argument),
            Expression::AwaitExpression(a) => self.walk_expr(&a.argument),
            Expression::YieldExpression(y) => {
                if let Some(arg) = &y.argument {
                    self.walk_expr(arg);
                }
            }
            Expression::StaticMemberExpression(m) => self.walk_expr(&m.object),
            Expression::ComputedMemberExpression(m) => {
                self.walk_expr(&m.object);
                self.walk_expr(&m.expression);
            }
            Expression::ChainExpression(c) => match &c.expression {
                ChainElement::CallExpression(call) => {
                    self.walk_expr(&call.callee);
                    for arg in &call.arguments {
                        if let Some(e) = arg.as_expression() {
                            self.walk_expr(e);
                        }
                    }
                }
                ChainElement::StaticMemberExpression(m) => self.walk_expr(&m.object),
                ChainElement::ComputedMemberExpression(m) => {
                    self.walk_expr(&m.object);
                    self.walk_expr(&m.expression);
                }
                ChainElement::TSNonNullExpression(t) => self.walk_expr(&t.expression),
                _ => {}
            },
            Expression::TemplateLiteral(t) => {
                for e in &t.expressions {
                    self.walk_expr(e);
                }
            }
            Expression::TaggedTemplateExpression(t) => {
                self.walk_expr(&t.tag);
                for e in &t.quasi.expressions {
                    self.walk_expr(e);
                }
            }
            _ => {}
        }
    }
}

/// Structurally locate the unique main Hub window `preload.{js,cjs,mjs}` entry inside a
/// standalone Antigravity App `app.asar` when no exact `(clientVersion, asarSha256)` anchor matches.
pub(crate) fn resolve_standalone_preload_entry(
    parsed: &asar_core::ParsedAsar,
) -> Result<(String, String)> {
    let main_preload_candidates: HashSet<String> = parsed
        .list_entries()?
        .into_iter()
        .filter(|e| e.offset.is_some() && !e.unpacked && !e.is_symlink)
        .map(|e| e.relative_path)
        .filter(|rel| {
            let lower = rel.to_ascii_lowercase();
            !lower.starts_with("node_modules/")
                && !lower.contains("/node_modules/")
                && is_main_preload_basename(rel)
        })
        .collect();

    if main_preload_candidates.is_empty() {
        return Err(AntigravityError::UnverifiedAppBuild);
    }

    let (_, Some((main_rel, _))) = resolve_main_js_entry(parsed) else {
        return Err(AntigravityError::UnverifiedAppBuild);
    };

    let mut queue = VecDeque::new();
    let mut visited = HashSet::new();
    queue.push_back(main_rel.clone());
    visited.insert(main_rel);

    let mut matched_main_preloads: HashSet<String> = HashSet::new();
    let mut saw_unresolvable_in_window_module = false;

    while let Some(mod_rel) = queue.pop_front() {
        if visited.len() > MAX_VISITED_MODULES {
            break;
        }
        let Ok(source) = parsed.read_entry_utf8(&mod_rel) else {
            continue;
        };
        let allocator = Allocator::default();
        let Some(program) = parse_js(&allocator, &source) else {
            continue;
        };
        let mod_dir = mod_rel.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        let mut scan = ModuleScan::new(mod_dir);
        scan.walk_program(&program);

        for spec in scan.local_specs {
            if let Some(target_mod) = resolve_local_js_module(parsed, mod_dir, &spec) {
                if visited.len() < MAX_VISITED_MODULES && visited.insert(target_mod.clone()) {
                    queue.push_back(target_mod);
                }
            }
        }

        if scan.has_window_ctor {
            if scan.saw_unresolvable_preload {
                saw_unresolvable_in_window_module = true;
            }
            for target in scan.resolved_preloads {
                if main_preload_candidates.contains(&target) {
                    matched_main_preloads.insert(target);
                }
            }
        }
    }

    // Fail closed if:
    // - No main-window `preload.{js,cjs,mjs}` was structurally proven in any window-creating module,
    // - More than one distinct `*/preload.{js,cjs,mjs}` entry is wired into main-process windows, or
    // - Multiple `*/preload.{js,cjs,mjs}` files exist in the archive AND a window module also had
    //   a dynamic/unresolvable preload expression (could select the other candidate at runtime).
    if matched_main_preloads.len() != 1
        || (main_preload_candidates.len() > 1 && saw_unresolvable_in_window_module)
    {
        return Err(AntigravityError::UnverifiedAppBuild);
    }

    let chosen = matched_main_preloads.into_iter().next().unwrap();
    let source = parsed.read_entry_utf8(&chosen)?;
    Ok((chosen, source))
}
