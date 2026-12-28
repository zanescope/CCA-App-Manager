//! Zero-plugin Antigravity App (`2.38.0`+) in-process sidebar portal
//! and in-window `language_server` gateway route-switch ASAR patch planner.
//!
//! Design properties:
//! - Pure `app.asar` patch (zero modifications to `Antigravity.exe` — preserves Windows
//!   Authenticode signature because `EnableEmbeddedAsarIntegrityValidation` is disabled).
//! - Uses dedicated sentinel markers (`CCA_AG_PORTAL_BEGIN` / `CCA_AG_PORTAL_END`) completely
//!   orthogonal to localization (`CCA_I18N_BEGIN` / `CCA_I18N_END`), so localization and
//!   portal compose in either order and remove independently.
//! - Resolves the primary window preload and requires unique anchors in `dist/languageServer.js`
//!   and `dist/main.js`.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use asar_core::{AsarPatchSpec, ParsedAsar};
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrowFunctionBody, AssignmentTarget, BindingPattern, Expression, ObjectPropertyKind,
    Statement, VariableDeclarationKind,
};
use oxc_syntax::operator::AssignmentOperator;
use serde::{Deserialize, Serialize};

use crate::{AntigravityError, Result};

#[path = "../../shared/portal_compat.rs"]
mod portal_compat;
#[path = "../../shared/portal_menu.rs"]
mod portal_menu;
pub use portal_compat::PluginProbe;
use portal_compat::{embedded, parsed_js, unique};

pub const CCA_AG_PORTAL_BEGIN: &str = "/* CCA_AG_PORTAL_BEGIN */";
pub const CCA_AG_PORTAL_END: &str = "/* CCA_AG_PORTAL_END */";

pub const PORTAL_MAIN_MODULE_ENTRY: &str = "dist/cca-ag-portal.cjs";
const PRELOAD_ENTRY: &str = "dist/preload.js";
const LANGUAGE_SERVER_ENTRY: &str = "dist/languageServer.js";
const MAIN_ENTRY: &str = "dist/main.js";

pub const PORTAL_MAIN_JS: &str = concat!(
    include_str!("../../shared/portal-main-helpers.cjs"),
    "\n",
    include_str!("portal/model-gateway.cjs"),
    "\n",
    include_str!("portal/main.cjs"),
);
const MAIN_STUB: &[u8] = b"'use strict';\nmodule.exports = { install() {} };\n";
const PORTAL_WIDGET_JS: &str = include_str!("../../shared/portal-widget.js");
const PORTAL_PRELOAD_JS: &str = concat!(
    include_str!("portal/model-icons.js"),
    "\n",
    include_str!("portal/preload.js"),
);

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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub validation_protocol: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_custom_endpoints: bool,
    pub route_state_path: String,
    pub balance_endpoint_url: Option<String>,
    /// Absolute native plugin path and pinned SHA-256, never sent to the renderer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance_helper: Option<(String, String)>,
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

const PORTAL_MARKER: adapter_shared::Sentinel<'static> = adapter_shared::Sentinel {
    begin: CCA_AG_PORTAL_BEGIN,
    end: CCA_AG_PORTAL_END,
};

fn strip_portal_sentinels(source: &str) -> Result<String> {
    PORTAL_MARKER
        .strip(source, adapter_shared::Edges::Leading)
        .map_err(|_| {
            AntigravityError::CorruptSentinelBlock("检测到不完整的 CCA_AG_PORTAL 哨兵块。".into())
        })
}

fn inject(source: &mut String, pos: usize, payload: &str) {
    source.insert_str(
        pos,
        &PORTAL_MARKER.wrap(payload, adapter_shared::Edges::Leading),
    );
}

// Resolve the actual CommonJS binding instead of assuming the bundler's "_1"
// suffix. Preserve the startup compatibility check, but install immediately
// after the import. The updater runs after the first language server starts.
fn startup(source: &str) -> Result<(usize, String, bool)> {
    let missing = || AntigravityError::PortalAnchorMissing(MAIN_ENTRY.into());
    let arena = Allocator::default();
    let script = parsed_js(&arena, source).ok_or_else(missing)?;
    let (pos, binding) = unique(script.program.body.iter().filter_map(|stmt| {
        let Statement::VariableDeclaration(decl) = stmt else {
            return None;
        };
        let [var] = decl.declarations.as_slice() else {
            return None;
        };
        let BindingPattern::BindingIdentifier(id) = &var.id else {
            return None;
        };
        let Expression::CallExpression(call) = var.init.as_ref()? else {
            return None;
        };
        let [Argument::StringLiteral(path)] = call.arguments.as_slice() else {
            return None;
        };
        (decl.kind == VariableDeclarationKind::Const
            && !call.optional
            && matches!(&call.callee, Expression::Identifier(id) if id.name == "require")
            && matches!(
                path.value.as_str(),
                Some("./languageServer" | "./languageServer.js")
            ))
        .then(|| (decl.span.end as usize, id.name.to_string()))
    }))
    .ok_or_else(missing)?;
    let tokens = &script.tokens;
    let at = |i: usize| tokens[i].span().source_text(source);
    let startup_end = unique(tokens.windows(11).enumerate().filter_map(|(i, _)| {
        if at(i) != "initAutoUpdater"
            || i < 2
            || at(i - 1) != "."
            || !tokens[i - 2].kind().is_identifier_name()
        {
            return None;
        }
        let wrapped =
            i >= 5 && at(i - 5) == "(" && at(i - 4) == "0" && at(i - 3) == "," && at(i + 1) == ")";
        let first = if wrapped { i - 5 } else { i - 2 };
        if first > 0 && !matches!(at(first - 1), ";" | "{" | "}") {
            return None;
        }
        let args = i + if wrapped { 2 } else { 1 };
        let seq = tokens.get(args..args + 10)?;
        seq.iter()
            .map(|t| t.span().source_text(source))
            .eq([
                "(",
                "HEADLESS",
                ",",
                "settingsService",
                ")",
                ";",
                "hasStartedMainApplication",
                "=",
                "true",
                ";",
            ])
            .then(|| seq[9].end() as usize)
    }))
    .ok_or_else(missing)?;
    if pos >= startup_end {
        return Err(missing());
    }
    let bridge = unique(script.program.body.iter().filter(|stmt| {
        let Statement::VariableDeclaration(decl) = stmt else { return false };
        matches!(decl.declarations.as_slice(), [var] if decl.kind == VariableDeclarationKind::Let &&
            var.init.is_none() && matches!(&var.id, BindingPattern::BindingIdentifier(id) if id.name == "hostBridgeServer"))
    })).is_some() && portal_compat::has_tokens(tokens,source,
        &["hostBridgeUrl",":","hostBridgeServer","?.","url"]);
    Ok((pos, binding, bridge))
}

// Allow additional static environment layers while retaining the trusted
// process/shell ordering. Never move a call or re-evaluate any spread.
fn environment_declaration(statement: &Statement<'_>) -> Option<usize> {
    let Statement::VariableDeclaration(decl) = statement else {
        return None;
    };
    let [var] = decl.declarations.as_slice() else {
        return None;
    };
    let BindingPattern::BindingIdentifier(id) = &var.id else {
        return None;
    };
    let Expression::ObjectExpression(object) = var.init.as_ref()? else {
        return None;
    };
    let [ObjectPropertyKind::SpreadProperty(first), tail @ ..] = object.properties.as_slice()
    else {
        return None;
    };
    let Expression::StaticMemberExpression(member) = &first.argument else {
        return None;
    };
    let mut shell = false;
    for prop in tail {
        match prop {
            ObjectPropertyKind::SpreadProperty(spread) => {
                let Expression::Identifier(binding) = &spread.argument else {
                    return None;
                };
                if binding.name == "loginShellEnv" {
                    if shell {
                        return None;
                    }
                    shell = true;
                }
            }
            ObjectPropertyKind::ObjectProperty(p)
                if p.key.as_expression().is_none()
                    && !p.method
                    && p.kind == oxc_ast::ast::PropertyKind::Init => {}
            _ => return None,
        }
    }
    (decl.kind == VariableDeclarationKind::Const
        && id.name == "env"
        && !member.optional
        && member.property.name == "env"
        && matches!(&member.object, Expression::Identifier(id) if id.name == "process")
        && shell)
        .then_some(decl.span.end as usize)
}

// Stock builds create the child process in the executor of a returned
// Promise. Only that executor and the start function itself are valid scopes.
fn promise_executor<'a, 'b>(statement: &'a Statement<'b>) -> Option<&'a [Statement<'b>]> {
    let Statement::ReturnStatement(ret) = statement else {
        return None;
    };
    let Expression::NewExpression(new) = ret.argument.as_ref()? else {
        return None;
    };
    if !matches!(&new.callee, Expression::Identifier(id) if id.name == "Promise") {
        return None;
    }
    let [Argument::ArrowFunctionExpression(executor)] = new.arguments.as_slice() else {
        return None;
    };
    let ArrowFunctionBody::FunctionBody(body) = &executor.body else {
        return None;
    };
    Some(body.statements.as_slice())
}

struct LanguageHooks {
    env: usize,
    capture: usize,
    prepare: usize,
    finish: usize,
    cold_timer: Option<(usize, usize)>,
    options: String,
}

// A renamed monitor must prove the semantic argument positions at the
// actual direct call, not through text found in comments or nested helpers.
fn forwards_start(statement: &Statement<'_>, names: &[&str]) -> Option<bool> {
    let expr = match statement {
        Statement::ReturnStatement(r) => r.argument.as_ref()?,
        Statement::VariableDeclaration(d) if d.declarations.len() == 1 => {
            d.declarations[0].init.as_ref()?
        }
        Statement::ExpressionStatement(s) => &s.expression,
        _ => return None,
    };
    let expr = match expr {
        Expression::AwaitExpression(a) => &a.argument,
        expr => expr,
    };
    let Expression::CallExpression(call) = expr else {
        return None;
    };
    if !matches!(&call.callee,Expression::Identifier(id) if id.name=="startLanguageServer") {
        return None;
    }
    if call.arguments.is_empty() {
        return None;
    }
    Some(
        call.arguments.len() >= 3
            && call.arguments.iter().take(3).zip(names).all(
                |(arg, name)| matches!(arg,Argument::Identifier(id) if id.name.as_str()==*name),
            ),
    )
}

fn language_hooks(source: &str) -> Result<LanguageHooks> {
    let missing = || AntigravityError::PortalAnchorMissing(LANGUAGE_SERVER_ENTRY.into());
    let arena = Allocator::default();
    let script = parsed_js(&arena, source).ok_or_else(missing)?;
    let function = |name: &str| {
        unique(script.program.body.iter().filter_map(|stmt| {
            let Statement::FunctionDeclaration(func) = stmt else {
                return None;
            };
            (func.id.as_ref()?.name.as_str() == name).then_some(func)
        }))
        .ok_or_else(missing)
    };
    let start = function("startLanguageServer")?;
    let monitor = function("startAndMonitorLanguageServer")?;
    let stop = function("killLanguageServer")?;
    let body = monitor.body.as_ref().ok_or_else(missing)?;
    let names = monitor
        .params
        .items
        .iter()
        .take(3)
        .map(|arg| match &arg.pattern {
            BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(missing)?;
    let mut forwarded = body
        .statements
        .iter()
        .filter_map(|s| forwards_start(s, &names))
        .peekable();
    if !start.r#async
        || start.generator
        || !monitor.r#async
        || monitor.generator
        || stop.generator
        || names.len() != 3
        || (names != ["port", "csrf", "options"] && forwarded.peek().is_none())
        || !forwarded.all(|ok| ok)
    {
        return Err(missing());
    }
    let options = match start.params.items.get(2).map(|arg| &arg.pattern) {
        Some(BindingPattern::BindingIdentifier(id)) => id.name.to_string(),
        None => "arguments[2]".into(),
        _ => return Err(missing()),
    };
    let capture = body
        .directives
        .last()
        .map_or(body.span.start + 1, |d| d.span.end) as usize;
    let start_body = start.body.as_ref().ok_or_else(missing)?;
    let prepare = start_body
        .directives
        .last()
        .map_or(start_body.span.start + 1, |d| d.span.end) as usize;
    let statements = &start_body.statements;
    let executors = statements.iter().filter_map(promise_executor).flatten();
    let env = unique(
        statements
            .iter()
            .chain(executors)
            .filter_map(environment_declaration),
    )
    .ok_or_else(missing)?;
    let cold_timer = if script.program.body.iter().any(|stmt| {
        matches!(stmt, Statement::VariableDeclaration(decl)
            if decl.span.source_text(source) == "const LS_STARTUP_TIMEOUT_MS = 60000;")
    }) {
        cold_timer_hook(statements, source)
    } else {
        None
    };
    Ok(LanguageHooks {
        env,
        capture,
        prepare,
        finish: start_body.span.end as usize - 1,
        cold_timer,
        options,
    })
}

// Follow the original port/exit listeners, including the nested success
// conditions in both stock layouts. An arbitrary function with its own
// timer, or a method named clearTimeout, is not cancellation evidence.
fn cancels_launch_timer(statement: &Statement<'_>, start: u32) -> bool {
    fn clears(expr: &Expression<'_>) -> bool {
        matches!(expr, Expression::CallExpression(call)
            if matches!(&call.callee, Expression::Identifier(id) if id.name == "clearTimeout")
            && matches!(call.arguments.as_slice(), [Argument::Identifier(id)] if id.name == "timer"))
    }
    fn in_listener(statement: &Statement<'_>) -> bool {
        match statement {
            Statement::ExpressionStatement(s) => clears(&s.expression),
            Statement::BlockStatement(s) => s.body.iter().any(in_listener),
            Statement::IfStatement(s) => in_listener(&s.consequent),
            _ => false,
        }
    }
    let Statement::ExpressionStatement(stmt) = statement else {
        return false;
    };
    let Expression::CallExpression(call) = &stmt.expression else {
        return false;
    };
    let Expression::StaticMemberExpression(member) = &call.callee else {
        return false;
    };
    let Expression::Identifier(receiver) = &member.object else {
        return false;
    };
    let [Argument::StringLiteral(event), Argument::ArrowFunctionExpression(listener)] =
        call.arguments.as_slice()
    else {
        return false;
    };
    if stmt.span.start <= start
        || member.property.name != "on"
        || !matches!(
            (receiver.name.as_str(), event.value.as_str()),
            ("rl", Some("line")) | ("_lsProcess", Some("exit"))
        )
    {
        return false;
    }
    match &listener.body {
        ArrowFunctionBody::FunctionBody(body) => body.statements.iter().any(in_listener),
        other => other.as_expression().is_some_and(clears),
    }
}

// The optional extension only belongs to the launch function or its
// returned Promise executor. Commented examples and unrelated timers must
// not change the code or the number of sentinels expected on reinstallation.
fn cold_timer_hook(statements: &[Statement<'_>], source: &str) -> Option<(usize, usize)> {
    const REJECT: &str = "reject(new Error(`Timeout: language server did not report its port within ${LS_STARTUP_TIMEOUT_MS / 1000}s`))";
    let timer_position = |stmt: &Statement<'_>| {
        let Statement::VariableDeclaration(decl) = stmt else {
            return None;
        };
        let [var] = decl.declarations.as_slice() else {
            return None;
        };
        let Expression::CallExpression(call) = var.init.as_ref()? else {
            return None;
        };
        let [Argument::ArrowFunctionExpression(callback), Argument::Identifier(delay)] =
            call.arguments.as_slice()
        else {
            return None;
        };
        if delay.name != "LS_STARTUP_TIMEOUT_MS"
            || !decl
                .span
                .source_text(source)
                .starts_with("const timer = setTimeout(() => {")
        {
            return None;
        }
        let ArrowFunctionBody::FunctionBody(body) = &callback.body else {
            return None;
        };
        let Statement::IfStatement(test) = body.statements.first()? else {
            return None;
        };
        let Statement::BlockStatement(block) = &test.consequent else {
            return None;
        };
        if !test
            .span
            .source_text(source)
            .starts_with("if (!resolved) {")
            || !matches!(block.body.first(),Some(Statement::ExpressionStatement(s))
                if s.span.source_text(source) == "resolved = true;")
            || !block.body.iter().any(|s| {
                matches!(s, Statement::ExpressionStatement(s)
                if s.span.source_text(source).trim_end_matches(';') == REJECT)
            })
        {
            return None;
        }
        Some((decl.span.start, block.span.start + 1))
    };
    let scopes = std::iter::once(statements).chain(statements.iter().filter_map(promise_executor));
    let (scope, (start, guard)) = unique(scopes.flat_map(|scope| {
        scope
            .iter()
            .filter_map(timer_position)
            .map(move |pos| (scope, pos))
    }))?;
    let spawned = scope.iter().any(|stmt| {
        matches!(stmt, Statement::ExpressionStatement(s) if s.span.end <= start &&
            matches!(&s.expression, Expression::AssignmentExpression(a)
                if a.operator == AssignmentOperator::Assign
                && matches!(&a.left, AssignmentTarget::AssignmentTargetIdentifier(id) if id.name == "_lsProcess")
                && matches!(&a.right, Expression::CallExpression(_))))
    });
    let shutdown_guard = statements.iter().chain(scope).any(|stmt| {
        matches!(stmt, Statement::IfStatement(s) if s.span.end <= start &&
            matches!(&s.test, Expression::Identifier(id) if id.name == "_intentionalTermination"))
    });
    (spawned && shutdown_guard && scope.iter().any(|s| cancels_launch_timer(s, start)))
        .then_some((start as usize, guard as usize))
}

fn patch_language_server(source: &str) -> Result<String> {
    let mut out = strip_portal_sentinels(source)?;
    let LanguageHooks {
        env,
        capture,
        prepare,
        finish,
        cold_timer,
        options,
    } = language_hooks(&out)?;
    let prepare_models = format!("const ccaOptions = typeof {options} === 'object' ? {options} : null; const ccaFinishModels = typeof globalThis.__ccaAgPortalPrepareModels === 'function' ? await globalThis.__ccaAgPortalPrepareModels(ccaOptions?.wsl || ccaOptions?.headless ? undefined : ccaOptions?.hostBridgeUrl) : null; let ccaHandle; try {{ ccaHandle = await (async () => {{");
    let env_hook = "if (typeof globalThis.__ccaAgPortalApplyLsEnv === 'function') { globalThis.__ccaAgPortalApplyLsEnv(env); }";
    let mut hooks = vec![
        // env may be declared inside a synchronous Promise executor.
        (prepare, prepare_models.as_str()),
        (
            finish,
            "})(); return ccaHandle; } finally { await ccaFinishModels?.(ccaHandle); }",
        ),
        (env, env_hook),
        (
            capture,
            "globalThis.__ccaAgPortalLastLsArgs = Array.from(arguments);",
        ),
    ];
    if let Some((start, guard)) = cold_timer {
        hooks.push((start, "const ccaColdChild = !startLanguageServer.ccaStarted && !ccaOptions?.wsl && !ccaOptions?.headless ? _lsProcess : null; startLanguageServer.ccaStarted = true; let ccaExtended = false;"));
        hooks.push((guard, r#"if (ccaExtended) {
                resolved = true;
                reject(new Error('Timeout: language server did not report its port within 120s'));
                return;
            }
            if (ccaColdChild?.pid && _lsProcess === ccaColdChild && !_intentionalTermination &&
                !ccaColdChild.killed && ccaColdChild.exitCode === null && ccaColdChild.signalCode === null &&
                typeof timer.refresh === 'function') {
                ccaExtended = true;
                timer.refresh();
                return;
            }"#));
    }
    hooks.sort_unstable_by_key(|(pos, _)| std::cmp::Reverse(*pos));
    for (pos, payload) in hooks {
        inject(&mut out, pos, payload);
    }
    out.push_str(&format!(
        "\n{CCA_AG_PORTAL_BEGIN}\nexports.ccaRestartForRoute = async function ccaRestartForRoute() {{\n  const args = globalThis.__ccaAgPortalLastLsArgs;\n  if (!Array.isArray(args)) throw new Error('language_server_not_initialized');\n  await killLanguageServer();\n  return startAndMonitorLanguageServer(...args);\n}};\n{CCA_AG_PORTAL_END}"
    ));
    if parsed_js(&Allocator::default(), &out).is_none() {
        return Err(AntigravityError::PortalAnchorMissing(
            LANGUAGE_SERVER_ENTRY.into(),
        ));
    }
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
        let mut clean = strip_portal_sentinels(original)?;
        let (pos, _, _) = startup(&clean)?;
        inject(&mut clean, pos, payload.trim_matches('\n'));
        Ok(clean)
    } else {
        Ok(format!(
            "{}\n{CCA_AG_PORTAL_BEGIN}{payload}{CCA_AG_PORTAL_END}",
            strip_portal_sentinels(original)?
        ))
    }
}

fn patch_main(source: &str, config: &AntigravityPortalConfig) -> Result<String> {
    let mut clean = strip_portal_sentinels(source)?;
    let (pos, binding, has_bridge) = startup(&clean)?;
    let bridge = if has_bridge {
        ", getHostServer: () => hostBridgeServer?.server"
    } else {
        ""
    };
    let cfg_json = serde_json::to_string(config)
        .map_err(|e| AntigravityError::InvalidGatewayConfig(e.to_string()))?
        .replace('/', r"\u002f");
    let hook = format!(
        "require('./cca-ag-portal.cjs').install({{ languageServer: {binding}{bridge}, config: {cfg_json} }});"
    );
    inject(&mut clean, pos, &hook);
    Ok(clean)
}

/// The legacy resolver follows every local require, including the injected
/// helper's dynamic native loading. Only remove the exact hook we can rebuild
/// at its original startup site. Every upstream statement still participates
/// in the window proof, even for previously patched applications.
pub(crate) fn window_proof_source(entry: &str, source: String) -> Result<String> {
    if entry != MAIN_ENTRY || !source.contains(CCA_AG_PORTAL_BEGIN) {
        return Ok(source);
    }
    let config = installed_config(&source)?;
    if patch_main(&source, &config)? != source {
        return Err(AntigravityError::CorruptSentinelBlock(
            "Antigravity 门户启动代码与安装标记不符。".into(),
        ));
    }
    strip_portal_sentinels(&source)
}

fn patch_preload(source: &str, config: Option<&AntigravityPortalConfig>) -> Result<String> {
    let clean = strip_portal_sentinels(source)?;
    if !portal_compat::valid_preload(&clean, true) {
        return Err(AntigravityError::PortalAnchorMissing(PRELOAD_ENTRY.into()));
    }
    let preload = config.map(|cfg| {
        portal_menu::preload(
            PORTAL_PRELOAD_JS,
            &cfg.brand_name,
            cfg.actions
                .iter()
                .map(|a| (a.id.as_str(), a.label.as_str())),
        )
    });
    let preload = preload.as_deref().unwrap_or(PORTAL_PRELOAD_JS);
    Ok(format!(
        "{clean}\n{CCA_AG_PORTAL_BEGIN}\n{PORTAL_WIDGET_JS}\n{preload}\n{CCA_AG_PORTAL_END}"
    ))
}

fn patch_resolved_preload(
    parsed: &ParsedAsar,
    path: &str,
    source: &str,
    config: Option<&AntigravityPortalConfig>,
) -> Result<String> {
    let output = patch_preload(source, config)?;
    if !crate::esm_entry(parsed, path)? {
        return Ok(output);
    }
    let missing = || AntigravityError::PortalAnchorMissing(path.into());
    let (host, injected) = output.split_once(CCA_AG_PORTAL_BEGIN).ok_or_else(missing)?;
    if host.contains("__ccaAgPortalElectron") {
        return Err(missing());
    }
    // Adapt only our generated block. Leave the original module, including
    // its import aliases and directive prologue, byte-for-byte intact.
    let cjs = "const electron = typeof require === 'function' ? (() => { try { return require('electron'); } catch { return null; } })() : null;";
    if injected.matches(cjs).count() != 1 {
        return Err(missing());
    }
    let script = injected.replacen(cjs, "const electron = __ccaAgPortalElectron;", 1);
    let result = format!(
        "{host}{CCA_AG_PORTAL_BEGIN}\nimport * as __ccaAgPortalElectron from 'electron';{script}"
    );
    let allocator = Allocator::default();
    let checked = oxc_parser::Parser::new(&allocator, &result, oxc_span::SourceType::mjs()).parse();
    if checked.fatal_error || !checked.diagnostics.is_empty() {
        return Err(missing());
    }
    Ok(result)
}

fn read_text_entry(parsed: &ParsedAsar, rel: &str) -> Result<String> {
    if !embedded(parsed, rel) {
        return Err(AntigravityError::PortalAnchorMissing(format!(
            "归档缺少 {rel}"
        )));
    }
    parsed
        .read_entry_utf8(rel)
        .map_err(|_| AntigravityError::PortalAnchorMissing(format!("{rel} 不是有效 UTF-8 文本")))
}

/// Build an idempotent pure-ASAR patch plan adding the sidebar portal and in-window
/// `language_server` gateway reload to Antigravity App `2.38.0`+.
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

/// Plan against an immutable in-memory localization view.
pub fn plan_on_view(
    view: &ParsedAsar,
    config: &AntigravityPortalConfig,
    sink: &asar_core::ReplacementSink<'_>,
) -> Result<AntigravityPortalPatchPlan> {
    plan_antigravity_portal_with(config, sink, || Ok(view.clone()))
}

fn validate_config(config: &AntigravityPortalConfig) -> Result<()> {
    if !adapter_shared::valid_label(&config.brand_name, contains_portal_sentinel)
        || contains_portal_sentinel(&config.route_state_path)
    {
        return Err(AntigravityError::InvalidGatewayConfig(
            "门户配置包含非法品牌名、控制字符或保留哨兵标记。".into(),
        ));
    }
    if let Some(url) = &config.balance_endpoint_url {
        crate::gateway::validate_https_endpoint(url)?;
    }
    if !adapter_shared::valid_model_auth(
        config.model_endpoint.as_deref(),
        config.validation_protocol.as_deref(),
    ) {
        return Err(AntigravityError::InvalidGatewayConfig(
            "模型端点或认证协议无效。".into(),
        ));
    }
    if let Some(url) = &config.model_endpoint {
        crate::gateway::validate_https_endpoint(url)?;
    }
    if let Some((exe, digest)) = &config.balance_helper {
        if !adapter_shared::valid_helper(exe, digest) || contains_portal_sentinel(exe) {
            return Err(AntigravityError::InvalidGatewayConfig(
                "余额查询需要工作台的绝对路径和小写 SHA-256 摘要。".into(),
            ));
        }
    }
    if let Some(url) = &config.website_url {
        crate::gateway::validate_https_endpoint(url)?;
    }
    if let Some(icon) = &config.badge_icon_data_url {
        if !adapter_shared::valid_icon(icon, contains_portal_sentinel) {
            return Err(AntigravityError::InvalidGatewayConfig(
                "门户图标必须是安全的内联 SVG/PNG Data URL。".into(),
            ));
        }
    }
    if let Some(accent) = &config.theme_accent {
        if !adapter_shared::valid_color(accent) {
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
        if !adapter_shared::valid_label(&action.id, contains_portal_sentinel)
            || !adapter_shared::valid_label(&action.label, contains_portal_sentinel)
        {
            return Err(AntigravityError::InvalidGatewayConfig(
                "门户快捷链接包含非法标识、标签或保留哨兵标记。".into(),
            ));
        }
        crate::gateway::validate_https_endpoint(&action.url)?;
    }

    Ok(())
}

fn commonjs_sources(parsed: &ParsedAsar) -> Result<(String, String)> {
    let read = |path: &str| -> Result<String> {
        let source = read_text_entry(parsed, path)?;
        if !portal_compat::commonjs_host(parsed, path, &source) {
            return Err(AntigravityError::PortalAnchorMissing(path.to_string()));
        }
        Ok(source)
    };
    Ok((read(LANGUAGE_SERVER_ENTRY)?, read(MAIN_ENTRY)?))
}

fn plan_antigravity_portal_with(
    config: &AntigravityPortalConfig,
    sink: &asar_core::ReplacementSink<'_>,
    open: impl FnOnce() -> Result<ParsedAsar>,
) -> Result<AntigravityPortalPatchPlan> {
    validate_config(config)?;
    let parsed = open()?;
    let (preload_entry, preload_orig) = crate::preload_resolver::resolve_preload_entry(&parsed)?;
    let (ls_orig, main_orig) = commonjs_sources(&parsed)?;

    let preload_next =
        patch_resolved_preload(&parsed, &preload_entry, &preload_orig, Some(config))?;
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
        && main_next == main_orig
        && existing_helper.as_deref() == Some(PORTAL_MAIN_JS.as_bytes());

    let mut spec = AsarPatchSpec::for_archive(&parsed);
    if !already_up_to_date {
        spec.replace_output(&preload_entry, preload_next.into_bytes(), sink)?;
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
            preload_entry,
            LANGUAGE_SERVER_ENTRY.into(),
            MAIN_ENTRY.into(),
            PORTAL_MAIN_MODULE_ENTRY.into(),
        ],
    })
}

/// Validate the live startup and language-server sites, including when a
/// previous install has left only some of the plugin's files behind.
pub fn probe_plugin(path: &std::path::Path) -> Result<PluginProbe> {
    probe_archive(&asar_core::open_header(path)?, None)
}

/// Compare with the same route state path and helper pin used by the installer.
pub fn probe_plugin_for_config(
    path: &std::path::Path,
    expected: &AntigravityPortalConfig,
) -> Result<PluginProbe> {
    probe_archive(&asar_core::open_header(path)?, Some(expected))
}

fn probe_archive(
    parsed: &ParsedAsar,
    expected: Option<&AntigravityPortalConfig>,
) -> Result<PluginProbe> {
    if let Some(expected) = expected {
        validate_config(expected)?;
    }
    let (preload_entry, preload) = crate::preload_resolver::resolve_preload_entry(parsed)?;
    let (ls, main) = commonjs_sources(parsed)?;
    let next_ls = patch_language_server(&ls)?;
    let damaged =
        || AntigravityError::CorruptSentinelBlock("Antigravity 配置插件文件或标记不完整。".into());
    let installed = main.contains(CCA_AG_PORTAL_BEGIN);
    // Older installs have no asynchronous catalog preparation block. They
    // should be offered an update, while partial blocks still fail inspection.
    let ls_blocks = if ls.contains("const ccaColdChild =") {
        7
    } else if ls.contains("ccaFinishModels") {
        5
    } else if ls.contains("__ccaAgPortalPrepareModels") {
        4
    } else {
        3
    };
    for (source, count) in [(&main, 1), (&ls, ls_blocks), (&preload, 1)] {
        let expected = if installed { count } else { 0 };
        if source.matches(CCA_AG_PORTAL_BEGIN).count() != expected
            || source.matches(CCA_AG_PORTAL_END).count() != expected
        {
            return Err(damaged());
        }
    }
    if !installed {
        startup(&main)?;
        if parsed.entry(PORTAL_MAIN_MODULE_ENTRY).is_some()
            && parsed.read_entry_bytes(PORTAL_MAIN_MODULE_ENTRY)? != MAIN_STUB
        {
            return Err(damaged());
        }
        patch_resolved_preload(parsed, &preload_entry, &preload, None)?;
        return Ok(PluginProbe::default());
    }
    let helper = read_text_entry(parsed, PORTAL_MAIN_MODULE_ENTRY)?;
    if helper.is_empty() || helper.as_bytes() == MAIN_STUB {
        return Err(damaged());
    }
    let config = installed_config(&main)?;
    let next_preload = patch_resolved_preload(parsed, &preload_entry, &preload, Some(&config))?;
    let next_main = patch_main(&main, expected.unwrap_or(&config))?;
    Ok(PluginProbe {
        installed,
        outdated: main != next_main
            || ls != next_ls
            || preload != next_preload
            || helper != PORTAL_MAIN_JS,
    })
}

fn installed_config(main: &str) -> Result<AntigravityPortalConfig> {
    let damaged = || AntigravityError::PortalAnchorMissing("门户配置无效".into());
    let config = main
        .split_once(CCA_AG_PORTAL_BEGIN)
        .and_then(|(_, s)| s.split_once(CCA_AG_PORTAL_END))
        .and_then(|(s, _)| {
            s.trim()
                .strip_prefix("require('./cca-ag-portal.cjs').install({ languageServer: ")
        })
        .and_then(|s| s.split_once(", config: "))
        .and_then(|(_, s)| s.strip_suffix(" });"))
        .ok_or_else(damaged)?;
    let config: AntigravityPortalConfig = serde_json::from_str(config).map_err(|_| damaged())?;
    validate_config(&config).map_err(|_| damaged())?;
    Ok(config)
}

/// Detect *evidence* of an installed hook before requiring the portal
/// layout. A translation may bind another preload by archive digest. A
/// partial hook, on the other hand, must reach the strict replay probe.
pub fn has_portal_layer(parsed: &ParsedAsar) -> Result<bool> {
    if parsed.entry(PORTAL_MAIN_MODULE_ENTRY).is_some()
        && parsed.read_entry_bytes(PORTAL_MAIN_MODULE_ENTRY)? != MAIN_STUB
    {
        return Ok(true);
    }
    for name in [MAIN_ENTRY, PRELOAD_ENTRY, LANGUAGE_SERVER_ENTRY] {
        if parsed.entry(name).is_some() {
            let source = read_text_entry(parsed, name)?;
            if source.contains(CCA_AG_PORTAL_BEGIN) || source.contains(CCA_AG_PORTAL_END) {
                return Ok(true);
            }
        }
    }
    if let Ok((_, source)) = crate::preload_resolver::resolve_preload_entry(parsed) {
        return Ok(source.contains(CCA_AG_PORTAL_BEGIN) || source.contains(CCA_AG_PORTAL_END));
    }
    Ok(false)
}

/// Only the coordinator may supply a previously authenticated live archive.
pub fn reapply_on_view(
    live: &ParsedAsar,
    view: &ParsedAsar,
    sink: &asar_core::ReplacementSink<'_>,
) -> Result<AsarPatchSpec> {
    if !probe_archive(live, None)?.installed {
        return Err(AntigravityError::PortalAnchorMissing("门户未安装".into()));
    }
    let config = installed_config(&read_text_entry(live, MAIN_ENTRY)?)?;
    Ok(plan_on_view(view, &config, sink)?.spec)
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
    let (_, preload) = crate::preload_resolver::resolve_preload_entry(parsed)?;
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
    let (preload_entry, preload_orig) = crate::preload_resolver::resolve_preload_entry(&parsed)?;
    let ls_orig = read_text_entry(&parsed, LANGUAGE_SERVER_ENTRY)?;
    let main_orig = read_text_entry(&parsed, MAIN_ENTRY)?;

    let (preload_next, ls_next, main_next) =
        strip_antigravity_portal_from_sources(&preload_orig, &ls_orig, &main_orig)?;

    let helper_exists = parsed.entry(PORTAL_MAIN_MODULE_ENTRY).is_some();
    let helper_already_stub = helper_exists
        && parsed
            .read_entry_bytes(PORTAL_MAIN_MODULE_ENTRY)
            .ok()
            .as_deref()
            == Some(MAIN_STUB);

    let already_up_to_date = preload_next == preload_orig
        && ls_next == ls_orig
        && main_next == main_orig
        && (!helper_exists || helper_already_stub);

    let mut spec = AsarPatchSpec::for_archive(&parsed);
    let mut touched = Vec::new();
    if preload_next != preload_orig {
        spec.replace_output(&preload_entry, preload_next.into_bytes(), sink)?;
        touched.push(preload_entry);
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
        spec.replace_output(PORTAL_MAIN_MODULE_ENTRY, MAIN_STUB.to_vec(), sink)?;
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
    const LS_ENV_ANCHOR: &str = "const env = { ...process.env, ...loginShellEnv };";
    const LS_START_MONITOR_ANCHOR: &str =
        "async function startAndMonitorLanguageServer(port, csrf, options = {}) {";
    const MAIN_BOOT_ANCHOR: &str = "(0, updater_1.initAutoUpdater)(HEADLESS, settingsService);\n    hasStartedMainApplication = true;";

    #[test]
    fn custom_preload_needs_no_portal_layout_but_damaged_hooks_are_not_discarded() {
        let fixture = |extra: Option<(&str, &str)>| {
            let mut fixture = AsarFixtureBuilder::new();
            fixture.add_text("win/entry.cjs", "// verified localized entry");
            if let Some((path, data)) = extra {
                fixture.add_text(path, data);
            }
            asar_core::parse_asar_bytes(fixture.build_bytes().unwrap().0).unwrap()
        };
        let stock = fixture(None);
        assert!(!has_portal_layer(&stock).unwrap());
        for fragment in [
            (MAIN_ENTRY, CCA_AG_PORTAL_BEGIN),
            (LANGUAGE_SERVER_ENTRY, CCA_AG_PORTAL_END),
            (PRELOAD_ENTRY, CCA_AG_PORTAL_BEGIN),
            (PORTAL_MAIN_MODULE_ENTRY, "partial"),
        ] {
            let partial = fixture(Some(fragment));
            assert!(has_portal_layer(&partial).unwrap());
            assert!(reapply_on_view(&partial, &stock, &asar_core::memory_replacement).is_err());
        }
    }

    #[test]
    fn cold_port_timer_requires_executable_launch_and_cancellation_sites() {
        let shell = r#"const LS_STARTUP_TIMEOUT_MS = 60000;
        async function startLanguageServer(port, csrf, options = {}) {
          if (_intentionalTermination) return;
          return new Promise((resolve, reject) => {
            const env = { ...process.env, ...loginShellEnv };
            _lsProcess = spawn(env);
            let resolved = false;
            @TIMER@
            _lsProcess.on('exit', () => clearTimeout(timer));
          });
        }
        async function startAndMonitorLanguageServer(port, csrf, options = {}) {}
        async function killLanguageServer() {}"#;
        let timer = r#"const timer = setTimeout(() => { if (!resolved) { resolved = true; reject(new Error(`Timeout: language server did not report its port within ${LS_STARTUP_TIMEOUT_MS / 1000}s`)); } }, LS_STARTUP_TIMEOUT_MS);"#;
        let real = shell.replace("@TIMER@", timer);
        for decoy in [
            shell.replace("@TIMER@", &format!("/* {timer} */")),
            shell.replace("@TIMER@", &format!("const example = \"{timer}\";")),
            shell.replace("@TIMER@", &format!("function unrelated() {{ {timer} }}")),
            real.replace("clearTimeout(timer)", "noop(/* clearTimeout(timer) */)"),
            real.replace(
                "const LS_STARTUP_TIMEOUT_MS = 60000;",
                "/* const LS_STARTUP_TIMEOUT_MS = 60000; */",
            ),
            real.replace("_lsProcess = spawn(env);", "/* _lsProcess = spawn(env); */"),
            real.replace(
                "_intentionalTermination",
                "false /* _intentionalTermination */",
            ),
            real.replace("_lsProcess", "state._lsProcess"),
            real.replace("_intentionalTermination", "state._intentionalTermination"),
            real.replace("clearTimeout(timer)", "state.clearTimeout(timer)"),
            real.replace(
                "_lsProcess = spawn(env);",
                "function example() { _lsProcess = spawn(env); }",
            ),
            real.replace(
                "if (_intentionalTermination) return;",
                "function example() { if (_intentionalTermination) return; }",
            ),
            real.replace(
                "_lsProcess.on('exit', () => clearTimeout(timer));",
                "function example(timer) { clearTimeout(timer); }",
            ),
            real.replace("reject(new Error(", "/* reject(new Error(")
                .replace("s`));", "s`)); */"),
        ] {
            assert!(parsed_js(&Allocator::default(), &decoy).is_some());
            let patched = patch_language_server(&decoy).unwrap();
            assert!(!patched.contains("ccaExtended"), "{decoy}");
            assert!(parsed_js(&Allocator::default(), &patched).is_some());
            assert_eq!(strip_portal_sentinels(&patched).unwrap(), decoy);
        }
        let annotated = shell.replace("@TIMER@", &format!("/* {timer} */\n{timer}"));
        let patched = patch_language_server(&annotated).unwrap();
        assert_eq!(patched.matches("timer.refresh();").count(), 1);
        assert!(parsed_js(&Allocator::default(), &patched).is_some());
        assert_eq!(strip_portal_sentinels(&patched).unwrap(), annotated);
    }

    #[test]
    fn extends_only_the_known_port_deadline_and_strips_cleanly() {
        let ls = r#"const LS_STARTUP_TIMEOUT_MS = 60000;
        async function startLanguageServer(port, csrf, options = {}) {
          if (_intentionalTermination) return;
          return new Promise((resolve, reject) => {
            const env = { ...process.env, ...loginShellEnv };
            _lsProcess = spawn(env);
            let resolved = false;
            const timer = setTimeout(() => {
              if (!resolved) {
                resolved = true;
                reject(new Error(`Timeout: language server did not report its port within ${LS_STARTUP_TIMEOUT_MS / 1000}s`));
              }
            }, LS_STARTUP_TIMEOUT_MS);
            _lsProcess.on('exit', () => clearTimeout(timer));
          });
        }
        async function startAndMonitorLanguageServer(port, csrf, options = {}) {}
        async function killLanguageServer() {}"#;
        let patched = patch_language_server(ls).unwrap();
        assert!(parsed_js(&Allocator::default(), &patched).is_some());
        assert!(patched.contains("ccaOptions?.hostBridgeUrl"));
        assert_eq!(patched.matches("timer.refresh();").count(), 1);
        assert_eq!(patch_language_server(&patched).unwrap(), patched);
        assert_eq!(strip_portal_sentinels(&patched).unwrap(), ls);
        for changed in [
            ls.replace("60000", "90000"),
            ls.replace("clearTimeout(timer)", "noop()"),
            ls.replace("did not report its port", "failed to connect"),
        ] {
            assert!(!patch_language_server(&changed)
                .unwrap()
                .contains("ccaExtended"));
        }
    }

    fn sample_config() -> AntigravityPortalConfig {
        AntigravityPortalConfig {
            brand_name: "CCA Portal".into(),
            model_endpoint: None,
            validation_protocol: None,
            allow_custom_endpoints: false,
            route_state_path: "C:/Users/test/.cca/ag-route.json".into(),
            balance_endpoint_url: Some("https://api.example.com/v1/usage".into()),
            balance_helper: None,
            website_url: Some("https://portal.example.com".into()),
            allow_route_switch: true,
            badge_icon_data_url: None,
            theme_accent: None,
            actions: Vec::new(),
        }
    }

    #[test]
    fn model_auth_roundtrips_without_changing_legacy_config() {
        let mut json = serde_json::to_value(sample_config()).unwrap();
        assert!(json.get("validationProtocol").is_none());
        json["validationProtocol"] = "gemini".into();
        let read = |raw| serde_json::from_value::<AntigravityPortalConfig>(raw).unwrap();
        assert!(validate_config(&read(json.clone())).is_err());
        json["modelEndpoint"] = "https://api.example.com/v1/models".into();
        let config = read(json.clone());
        validate_config(&config).unwrap();
        assert_eq!(serde_json::to_value(config).unwrap(), json);
        json["validationProtocol"] = "unknown".into();
        assert!(validate_config(&read(json)).is_err());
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
    fn startup_and_language_server_survive_formatting_but_reject_decoys() {
        let cfg = sample_config();
        let boot = "(0, updater_42.initAutoUpdater)(HEADLESS,settingsService);\r\nhasStartedMainApplication=true;";
        let main = format!(
            "const server_2 = require('./languageServer.js');\r\nserver_2.startAndMonitorLanguageServer();\r\n{boot}"
        );
        let patched = patch_main(&main, &cfg).unwrap();
        assert!(patched.contains("languageServer: server_2, config:"));
        let install = patched.find(CCA_AG_PORTAL_BEGIN).unwrap();
        assert!(patched.find("require('./languageServer.js')").unwrap() < install);
        assert!(
            install
                < patched
                    .find("server_2.startAndMonitorLanguageServer")
                    .unwrap()
        );
        assert_eq!(strip_portal_sentinels(&patched).unwrap(), main);
        assert_eq!(patch_main(&patched, &cfg).unwrap(), patched);
        for (host, supported) in [
            ("let /* local */ hostBridgeServer; start({hostBridgeUrl :\n hostBridgeServer ?. url});",true),
            ("/* let hostBridgeServer; hostBridgeUrl: hostBridgeServer?.url */",false),
            ("let hostBridgeServer; start({hostBridgeUrl: future?.url});",false),
            ("function inner(){let hostBridgeServer; start({hostBridgeUrl: hostBridgeServer?.url});}",false),
        ] {
            let source = format!("{main}\n{host}");
            let output = patch_main(&source, &cfg).unwrap();
            assert_eq!(output.contains("getHostServer:"),supported);
            assert_eq!(strip_portal_sentinels(&output).unwrap(),source);
        }
        assert!(patch_main(&format!("{main}{boot}"), &cfg).is_err());
        assert!(patch_main(&main.replace(boot, &format!("/*{boot}*/")), &cfg).is_err());
        assert!(patch_main(&main.replace("'./languageServer.js'", "runtime()"), &cfg).is_err());
        let ls = "async function startLanguageServer(){const env={...process.env,/*shell*/...loginShellEnv};}
                  async function startAndMonitorLanguageServer(port,csrf,options={}){}
                  async function killLanguageServer(){}";
        let patched = patch_language_server(ls).unwrap();
        assert_eq!(strip_portal_sentinels(&patched).unwrap(), ls);
        assert!(patch_language_server(&ls.replace("csrf", "unknown")).is_err());
        assert!(patch_language_server(&ls.replace("...loginShellEnv", "...dynamic()")).is_err());
        assert!(patch_language_server(&ls.replace("killLanguageServer", "other")).is_err());
        let declaration = "const env={...process.env,/*shell*/...loginShellEnv};";
        let promise = ls.replace(
            declaration,
            "return new Promise((resolve, reject) => {const env = {...process.env, ...loginShellEnv,};});",
        );
        let patched = patch_language_server(&promise).unwrap();
        assert!(
            patched
                .find("await globalThis.__ccaAgPortalPrepareModels(")
                .unwrap()
                < patched.find("return new Promise").unwrap()
        );
        assert!(parsed_js(&Allocator::default(), &patched).is_some());
        assert_eq!(strip_portal_sentinels(&patched).unwrap(), promise);
        let decoy = ls.replace(
            declaration,
            &format!("function unrelated(){{{declaration}}}"),
        );
        assert!(patch_language_server(&decoy).is_err());
        assert!(patch_preload(
            "/* contextBridge.exposeInMainWorld('electronNative', {}) */",
            None
        )
        .is_err());
    }

    #[test]
    fn patches_idempotently_and_coexists_with_i18n_sentinel() {
        let i18n_tail = format!(
            "\n{}\nconsole.log('i18n');\n{}",
            crate::CCA_I18N_BEGIN,
            crate::CCA_I18N_END
        );
        let original = mock_antigravity_238_asar(&i18n_tail);
        assert_eq!(
            probe_archive(
                &asar_core::parse_asar_bytes(original.clone()).unwrap(),
                None
            )
            .unwrap(),
            PluginProbe::default()
        );
        let cfg = sample_config();

        let plan1 = build_antigravity_portal_patch_plan(&original, &cfg).unwrap();
        assert!(!plan1.already_up_to_date);
        let patched_bytes = asar_core::patch_asar_with_spec(original, &plan1.spec)
            .unwrap()
            .bytes;

        let parsed = asar_core::parse_asar_bytes(patched_bytes.clone()).unwrap();
        assert_eq!(
            probe_archive(&parsed, Some(&cfg)).unwrap(),
            PluginProbe {
                installed: true,
                outdated: false
            }
        );
        let preload_after = parsed.read_entry_utf8(PRELOAD_ENTRY).unwrap();
        assert!(preload_after.contains(crate::CCA_I18N_BEGIN));
        assert!(preload_after.contains(CCA_AG_PORTAL_BEGIN));
        assert!(preload_after.contains("wcv:set-portal-overlay-open"));

        let ls_after = parsed.read_entry_utf8(LANGUAGE_SERVER_ENTRY).unwrap();
        assert!(ls_after.contains("__ccaAgPortalApplyLsEnv"));
        assert!(ls_after.contains("exports.ccaRestartForRoute"));

        let mut legacy = AsarPatchSpec::for_archive(&parsed);
        let hook = ls_after.find("__ccaAgPortalPrepareModels").unwrap();
        let begin = ls_after[..hook].rfind(CCA_AG_PORTAL_BEGIN).unwrap();
        let end =
            hook + ls_after[hook..].find(CCA_AG_PORTAL_END).unwrap() + CCA_AG_PORTAL_END.len();
        let mut old_ls = ls_after.clone();
        let finish = old_ls.find("finally { await ccaFinishModels").unwrap();
        let tail = old_ls[..finish].rfind(CCA_AG_PORTAL_BEGIN).unwrap();
        let after =
            finish + old_ls[finish..].find(CCA_AG_PORTAL_END).unwrap() + CCA_AG_PORTAL_END.len();
        old_ls.replace_range(tail - 1..after, "");
        old_ls.replace_range(begin - 1..end, "");
        legacy.replace(LANGUAGE_SERVER_ENTRY, old_ls.into_bytes());
        let old = asar_core::patch_asar_with_spec(patched_bytes.clone(), &legacy).unwrap();
        assert!(
            probe_archive(&asar_core::parse_asar_bytes(old.bytes).unwrap(), Some(&cfg))
                .unwrap()
                .outdated
        );

        let main_after = parsed.read_entry_utf8(MAIN_ENTRY).unwrap();
        assert!(main_after.contains("require('./cca-ag-portal.cjs').install"));
        assert!(parsed.entry(PORTAL_MAIN_MODULE_ENTRY).is_some());

        // Re-applying is idempotent
        let plan2 = build_antigravity_portal_patch_plan(&patched_bytes, &cfg).unwrap();
        assert!(plan2.already_up_to_date);
        let mut changed = AsarPatchSpec::for_archive(&parsed);
        changed.replace(
            PORTAL_MAIN_MODULE_ENTRY,
            b"module.exports = { install() {} };".to_vec(),
        );
        let stale = asar_core::patch_asar_with_spec(patched_bytes.clone(), &changed).unwrap();
        assert!(
            probe_archive(
                &asar_core::parse_asar_bytes(stale.bytes).unwrap(),
                Some(&cfg)
            )
            .unwrap()
            .outdated
        );
        changed.replace(
            PRELOAD_ENTRY,
            strip_portal_sentinels(&preload_after).unwrap().into_bytes(),
        );
        let partial = asar_core::patch_asar_with_spec(patched_bytes, &changed).unwrap();
        assert!(probe_archive(
            &asar_core::parse_asar_bytes(partial.bytes).unwrap(),
            Some(&cfg)
        )
        .is_err());

        // Stripping portal leaves i18n intact
        let (stripped_preload, stripped_ls, stripped_main) =
            strip_antigravity_portal_from_sources(&preload_after, &ls_after, &main_after).unwrap();
        assert!(stripped_preload.contains(crate::CCA_I18N_BEGIN));
        assert!(!stripped_preload.contains(CCA_AG_PORTAL_BEGIN));
        assert!(!stripped_ls.contains(CCA_AG_PORTAL_BEGIN));
        assert!(!stripped_main.contains(CCA_AG_PORTAL_BEGIN));
    }

    #[test]
    fn probe_matches_installed_route_path_and_native_pin_without_writing() {
        let mut config = sample_config();
        config.route_state_path = r"C:\Users\test\.cca\ag-route.json".into();
        config.balance_helper = Some((
            format!("C:/fixture/portal-{}.node", "a".repeat(64)),
            "a".repeat(64),
        ));
        let original = mock_antigravity_238_asar("");
        let plan = build_antigravity_portal_patch_plan(&original, &config).unwrap();
        let patched = asar_core::patch_asar_with_spec(original, &plan.spec).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("app.asar");
        std::fs::write(&path, &patched.bytes).unwrap();
        let current = probe_plugin_for_config(&path, &config).unwrap();
        assert!(current.installed && !current.outdated);
        assert_eq!(probe_plugin(&path).unwrap(), current);
        for (exe, digest) in [
            (
                format!("C:/other/portal-{}.node", "a".repeat(64)),
                "a".repeat(64),
            ),
            (
                format!("C:/fixture/portal-{}.node", "b".repeat(64)),
                "b".repeat(64),
            ),
        ] {
            let mut wanted = config.clone();
            wanted.balance_helper = Some((exe, digest));
            assert!(probe_plugin_for_config(&path, &wanted).unwrap().outdated);
        }
        config.route_state_path = "C:/other/route.json".into();
        assert!(probe_plugin_for_config(&path, &config).unwrap().outdated);
        assert_eq!(std::fs::read(&path).unwrap(), patched.bytes);
    }

    #[test]
    fn pins_native_balance_module_in_main_only() {
        let original = mock_antigravity_238_asar("");
        let mut config = sample_config();
        for (exe, digest) in [
            ("relative.exe", "a".repeat(64)),
            ("C:/manager.exe:stream.exe", "a".repeat(64)),
            ("C:/../manager.exe", "a".repeat(64)),
            ("C:/manager.exe", "a".repeat(63)),
            ("C:/manager.exe", "F".repeat(64)),
        ] {
            config.balance_helper = Some((exe.into(), digest));
            assert!(matches!(
                build_antigravity_portal_patch_plan(&original, &config),
                Err(AntigravityError::InvalidGatewayConfig(_))
            ));
        }
        config.balance_helper = Some((
            format!("C:/fixture/portal-{}.node", "a".repeat(64)),
            "a".repeat(64),
        ));
        let plan = build_antigravity_portal_patch_plan(&original, &config).unwrap();
        let patched = asar_core::patch_asar_with_spec(original, &plan.spec).unwrap();
        let parsed = asar_core::parse_asar_bytes(patched.bytes).unwrap();
        let main = parsed.read_entry_utf8(MAIN_ENTRY).unwrap();
        assert!(main.contains("balanceHelper"));
        assert!(main.contains(&"a".repeat(64)));
        assert!(!parsed
            .read_entry_utf8(PRELOAD_ENTRY)
            .unwrap()
            .contains("C:/fixture/portal-"));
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
    #[ignore = "Reads an installed (possibly patched) CCA_TEST_ANTIGRAVITY_ASAR in memory"]
    fn real_language_server_model_hooks_roundtrip() {
        let path = std::env::var("CCA_TEST_ANTIGRAVITY_ASAR").unwrap();
        let bytes = std::fs::read(path).unwrap();
        // Backups from an earlier installation can contain a different
        // generation of the plugin. Compare the host code on both sides.
        let host_sources = |archive: &ParsedAsar| {
            strip_antigravity_portal_from_sources(
                &archive.read_entry_utf8(PRELOAD_ENTRY).unwrap(),
                &archive.read_entry_utf8(LANGUAGE_SERVER_ENTRY).unwrap(),
                &archive.read_entry_utf8(MAIN_ENTRY).unwrap(),
            )
            .unwrap()
        };
        let before = host_sources(&asar_core::parse_asar_bytes(bytes.clone()).unwrap());
        let cfg = sample_config();
        let spec = build_antigravity_portal_patch_plan(&bytes, &cfg)
            .unwrap()
            .spec;
        let patched = asar_core::patch_asar_with_spec(bytes, &spec).unwrap().bytes;
        assert!(
            build_antigravity_portal_patch_plan(&patched, &cfg)
                .unwrap()
                .already_up_to_date
        );
        let parsed = asar_core::parse_asar_bytes(patched).unwrap();
        assert!(
            host_sources(&parsed) == before,
            "reapplication changed native code"
        );
        let source = parsed.read_entry_utf8(LANGUAGE_SERVER_ENTRY).unwrap();
        assert!(parsed_js(&Allocator::default(), &source).is_some());
        if let Ok(version) = std::env::var("CCA_TEST_ANTIGRAVITY_TIMER_VERSION") {
            let package = parsed.read_entry_utf8("package.json").unwrap();
            let manifest: serde_json::Value = serde_json::from_str(&package).unwrap();
            assert_eq!(manifest["version"], version);
            assert_eq!(source.matches("timer.refresh();").count(), 1);
        }
        let start = source
            .find("await globalThis.__ccaAgPortalPrepareModels(")
            .unwrap();
        let env = source
            .find("globalThis.__ccaAgPortalApplyLsEnv(env)")
            .unwrap();
        let finish = source
            .find("finally { await ccaFinishModels?.(ccaHandle); }")
            .unwrap();
        assert!(start < env && env < finish);
        assert_eq!(
            patch_language_server(&strip_portal_sentinels(&source).unwrap()).unwrap(),
            source
        );
    }

    #[test]
    #[ignore = "Reads a real local Antigravity app.asar in memory when CCA_TEST_ANTIGRAVITY_ASAR is set"]
    fn real_stock_antigravity_asar_in_memory_roundtrip() {
        let path = std::env::var("CCA_TEST_ANTIGRAVITY_ASAR")
            .expect("set CCA_TEST_ANTIGRAVITY_ASAR to a local Antigravity app.asar");
        let original = std::fs::read(&path).expect("read stock app.asar");
        assert!(!original.windows(CCA_AG_PORTAL_BEGIN.len()).any(|w|w==CCA_AG_PORTAL_BEGIN.as_bytes()),
            "This test requires an unmodified archive. Use real_language_server_model_hooks_roundtrip for installed backups.");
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
        assert_eq!(m, orig_parsed.read_entry_utf8(MAIN_ENTRY).unwrap());
    }
}
