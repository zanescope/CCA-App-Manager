// SPDX-License-Identifier: AGPL-3.0-only
//! Resolve the compact token preset via its ES module binding and restrict
//! edits to display calls. Locale, percentages, currency and view counts do
//! not share the injected formatter.
use super::JsLiteralPatchStats;
use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, Expression, ImportDeclarationSpecifier, ObjectPropertyKind, Statement,
};
use oxc_parser::Parser;
use oxc_span::{GetSpan, SourceType};
use std::collections::{BTreeMap, BTreeSet};
pub(super) const FORMATTER: &str = include_str!("token_count.js");
const MARKER: &str = "/*CCA_CLAUDE_TOKEN_COUNT_V1*/";

#[derive(Default)]
pub(super) struct Presets(BTreeMap<String, BTreeSet<String>>);

impl Presets {
    pub(super) fn observe(&mut self, path: &str, source: &str) {
        if !source.contains("maximumFractionDigits")
            || !source.contains("compact")
            || !source.contains("useGrouping")
        {
            return;
        }
        let arena = Allocator::default();
        let Some(script) = crate::syntax::script(&arena, source) else {
            return;
        };
        let mut locals = BTreeSet::new();
        for statement in &script.program.body {
            let Statement::VariableDeclaration(declaration) = statement else {
                continue;
            };
            for declarator in &declaration.declarations {
                let Some(Expression::ObjectExpression(object)) = &declarator.init else {
                    continue;
                };
                if object.properties.len() != 3 {
                    continue;
                }
                let mut fields = 0;
                for property in &object.properties {
                    let ObjectPropertyKind::ObjectProperty(property) = property else {
                        continue;
                    };
                    if property.key.is_computed() {
                        continue;
                    }
                    fields |= match (
                        property
                            .key
                            .static_name()
                            .as_ref()
                            .and_then(|name| name.as_str()),
                        &property.value,
                    ) {
                        (Some("notation"), Expression::StringLiteral(literal))
                            if literal.value.as_str() == Some("compact") =>
                        {
                            1
                        }
                        (Some("maximumFractionDigits"), Expression::NumericLiteral(number))
                            if number.value == 1.0 =>
                        {
                            2
                        }
                        (Some("useGrouping"), Expression::BooleanLiteral(boolean))
                            if boolean.value =>
                        {
                            4
                        }
                        (Some("useGrouping"), Expression::UnaryExpression(unary))
                            if unary.span.source_text(source).starts_with('!')
                                && matches!(&unary.argument,Expression::NumericLiteral(n) if n.value==0.0) =>
                        {
                            4
                        }
                        _ => 0,
                    };
                }
                if fields == 7 {
                    if let Some(id) = declarator.id.get_identifier_name() {
                        locals.insert(id.to_string());
                    }
                }
            }
        }
        if locals.len() != 1 {
            return;
        }
        let mut names = BTreeSet::new();
        for statement in &script.program.body {
            let Statement::ExportNamedDeclaration(export) = statement else {
                continue;
            };
            for item in &export.specifiers {
                if locals.contains(item.local.span().source_text(source)) {
                    names.insert(item.exported.span().source_text(source).to_owned());
                }
            }
        }
        if !names.is_empty() {
            self.0.insert(path.into(), names);
        }
    }
}

pub(super) fn retain(path: &str, source: &str) -> bool {
    path.starts_with("ion-dist.asar/assets/")
        && source.contains("formatNumber")
        && source.contains("import")
}

pub(super) fn apply(
    path: &str,
    source: &str,
    stats: &mut JsLiteralPatchStats,
    presets: &Presets,
) -> Option<String> {
    if !path.starts_with("assets/") || !source.contains("formatNumber") {
        return None;
    }
    if source.contains("ccaClaudeTokenCount") {
        if source.contains(FORMATTER) {
            stats.already_localized_count += 1;
        }
        return None;
    }
    let arena = Allocator::default();
    let parsed = crate::syntax::script(&arena, source)?;
    let mut verified = BTreeSet::new();
    let mut direct = BTreeSet::new();
    for item in &parsed.program.body {
        let Statement::ImportDeclaration(declaration) = item else {
            continue;
        };
        let Some(rel) = declaration
            .source
            .value
            .as_str()
            .and_then(|s| s.strip_prefix("./"))
        else {
            continue;
        };
        if rel.contains('/') || !(rel.ends_with(".js") || rel.ends_with(".mjs")) {
            continue;
        }
        let parent = path.rsplit_once('/')?.0;
        let exports = presets.0.get(&format!("{parent}/{rel}"));
        for spec in declaration.specifiers.iter().flatten() {
            let ImportDeclarationSpecifier::ImportSpecifier(import) = spec else {
                continue;
            };
            let name = import.imported.span().source_text(source);
            let local = import.local.name.as_str();
            if exports.is_some_and(|names| names.contains(name)) {
                verified.insert(local);
            } else if matches!(
                name,
                "compact" | "compactTokens" | "tokenFormat" | "tokenCountFormat"
            ) {
                direct.insert(local);
            }
        }
    }
    for statement in &parsed.program.body {
        let Statement::VariableDeclaration(var) = statement else {
            continue;
        };
        for decl in &var.declarations {
            if let Some(Expression::Identifier(id)) = &decl.init {
                let binding = decl.id.span().source_text(source);
                if verified.contains(id.name.as_str()) {
                    verified.insert(binding);
                }
                if direct.contains(id.name.as_str()) {
                    direct.insert(binding);
                }
            }
        }
    }
    if direct.is_empty() && verified.is_empty() {
        return None;
    }
    let tokens = &parsed.tokens;
    let at = |i: usize| tokens.get(i).map_or("", |t| t.span().source_text(source));
    let mut edits = Vec::new();
    for (i, _) in tokens.iter().enumerate().skip(2) {
        if at(i) != "formatNumber"
            || at(i - 1) != "."
            || at(i + 1) != "("
            || !tokens[i - 2].kind().is_identifier()
        {
            continue;
        }
        let mut depth = 0i32;
        let Some(end) = (i + 1..tokens.len().min(i + 55)).find(|&k| {
            match at(k) {
                "(" => depth += 1,
                ")" => depth -= 1,
                _ => {}
            };
            depth == 0
        }) else {
            continue;
        };
        let start = tokens[i - 2].start() as usize;
        let stop = tokens[end].end() as usize;
        let raw = &source[start..stop];
        let arena = Allocator::default();
        let Ok(Expression::CallExpression(call)) =
            Parser::new(&arena, raw, SourceType::mjs()).parse_expression()
        else {
            continue;
        };
        let [value, style] = call.arguments.as_slice() else {
            continue;
        };
        let preset = match style {
            Argument::Identifier(id) => id.name.as_str(),
            Argument::ObjectExpression(options) if options.properties.len() == 2 => {
                let text = options.span.source_text(raw);
                let Some(name) = text
                    .strip_prefix("{...")
                    .and_then(|s| s.strip_suffix(",maximumFractionDigits:2}"))
                else {
                    continue;
                };
                name
            }
            _ => continue,
        };
        let expression = value.span().source_text(raw);
        let metric = expression.rsplit('.').next().unwrap_or_default();
        let field = if i >= 4 && at(i - 3) == ":" {
            at(i - 4)
        } else {
            ""
        };
        let explicit = matches!(
            metric,
            "tokens"
                | "totalTokens"
                | "unlistedTokens"
                | "projectedTokens"
                | "tokenCount"
                | "inputTokens"
                | "outputTokens"
        );
        // Bare minified variables are accepted only in generated chunks
        // that import a proven preset. Handwritten modules need a token field.
        let chunk = path
            .rsplit_once('/')?
            .1
            .rsplit_once('.')?
            .0
            .split_once('-')
            .is_some_and(|(stem, hash)| {
                !stem.is_empty()
                    && hash.len() >= 6
                    && hash
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            });
        if !(verified.contains(preset) && (chunk || explicit)
            || direct.contains(preset) && explicit)
        {
            continue;
        }
        if matches!(
            metric,
            "views"
                | "price"
                | "currency"
                | "amount"
                | "money"
                | "percent"
                | "characters"
                | "duration"
        ) || matches!(
            field,
            "views" | "price" | "amount" | "currency" | "characters" | "duration"
        ) || matches!(value, Argument::SpreadElement(_))
        {
            continue;
        }
        if i >= 3 && matches!(at(i - 3), "." | "?.") {
            continue;
        }
        edits.push((start, stop, format!("ccaClaudeTokenCount({expression})")));
    }
    if edits.is_empty() || edits.windows(2).any(|w| w[0].1 > w[1].0) {
        return None;
    }
    let mut out = source.to_owned();
    for (a, b, text) in edits.iter().rev() {
        out.replace_range(*a..*b, text);
    }
    out.push('\n');
    out.push_str(FORMATTER);
    out.push_str(MARKER);
    crate::syntax::script(&Allocator::default(), &out)?;
    stats.replaced_count += edits.len();
    Some(out)
}

// The historical isolated-call fixture intentionally supplies no provider
// archive. Its import is the reviewed substitute for the actual preset proof.
#[cfg(test)]
fn patch(path: &str, source: &str, stats: &mut JsLiteralPatchStats) -> Option<String> {
    let mut preset = Presets::default();
    preset.observe(
        "assets/v1/shared-35-0YRv_4Qx.js",
        r#"var Ln={notation:"compact",maximumFractionDigits:1,useGrouping:!0};export{Ln};"#,
    );
    apply(path, source, stats, &preset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_formatter_uses_exact_static_values() {
        for (definition, valid) in [
            (
                r#"{notation:"compact",maximumFractionDigits:10,useGrouping:!0}"#,
                false,
            ),
            (
                r#"{notation:"compact",maximumFractionDigits:1+other,useGrouping:!0}"#,
                false,
            ),
            (
                r#"{notation:"compact",maximumFractionDigits:1,useGrouping:true}"#,
                true,
            ),
        ] {
            let source = format!("const style={definition};export{{style as fmt}};");
            let mut presets = Presets::default();
            presets.observe("assets/shared.js", &source);
            assert_eq!(
                presets.0.contains_key("assets/shared.js"),
                valid,
                "{source}"
            );
        }
    }

    #[test]
    fn only_reviewed_token_calls_change_and_reapplying_has_no_effect() {
        let path = "assets/v1/c47fdf9b6-BJxX-yDP.js";
        let sample = r#"import{Ln}from"./shared-35-0YRv_4Qx.js";function format(e,t){return [e.formatNumber(t,Ln),e.formatNumber(t,{style:"percent"}),e.formatNumber(t,{notation:"compact"})]}"#;
        let mut stats = JsLiteralPatchStats::default();
        assert!(patch("assets/v1/views.js", sample, &mut stats).is_none());
        assert!(patch(path, &sample.replace("shared-35", "other"), &mut stats).is_none());
        let output = patch(path, sample, &mut stats).unwrap();
        assert!(output.contains(r#"[ccaClaudeTokenCount(t),e.formatNumber(t,{style:"percent"}),e.formatNumber(t,{notation:"compact"})]"#));
        assert!(patch(path, &output, &mut stats).is_none());
        assert_eq!(stats.replaced_count, 1);
        assert_eq!(stats.already_localized_count, 1);
    }
}
