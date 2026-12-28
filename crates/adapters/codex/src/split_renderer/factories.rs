//! Rspack exports are data. Walk only the selected factory's AST and parser
//! tokens; never instantiate user modules in the manager.
// SPDX-License-Identifier: AGPL-3.0-only
use oxc_allocator::Allocator;
use oxc_ast::ast::{Declaration, Expression, ObjectPropertyKind, Statement};
use oxc_parser::{config::TokensParserConfig, Parser};
use oxc_span::{GetSpan, SourceType};
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
pub(super) struct Provider {
    pub id: String,
    pub dependency: String,
    pub selector: String,
    pub getter: String,
}

#[derive(Default, Debug)]
pub(super) struct Modules {
    pub providers: Vec<Provider>,
    pub loaders: Vec<(String, String, String, String)>,
    pub tokens: Vec<serde_json::Value>,
}

fn literal(token: &str) -> Option<&str> {
    let quote = token.as_bytes().first()?;
    if !matches!(quote, b'\'' | b'"') || token.len() < 2 || token.as_bytes().last() != Some(quote) {
        return None;
    }
    let value = &token[1..token.len() - 1];
    (!value.contains('\\')).then_some(value)
}

fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
}

fn only<T>(mut it: impl Iterator<Item = T>) -> Option<T> {
    let value = it.next()?;
    it.next().is_none().then_some(value)
}

struct Factory<'a> {
    id: &'a str,
    load: &'a str,
    words: Vec<&'a str>,
}

// Rspack may emit an unbound call to avoid passing the exports object as
// the receiver. A local alias, getter and complete call prefix are required.
fn export_call<'a>(expr: &[&'a str]) -> Option<(&'a str, &'a str)> {
    let (binding, key) = match expr {
        [binding, ".", key, "(", ..] | ["(", "0", ",", binding, ".", key, ")", "(", ..] => {
            (*binding, *key)
        }
        _ => return None,
    };
    (identifier(binding)
        && identifier(key)
        && !matches!(key, "__proto__" | "constructor" | "prototype"))
    .then_some((binding, key))
}

impl<'a> Factory<'a> {
    fn dependency(&self, binding: &str) -> Option<&'a str> {
        only(self.words.windows(6).filter_map(|w| {
            (w[0] == binding && w[1] == "=" && w[2] == self.load && w[3] == "(" && w[5] == ")")
                .then(|| literal(w[4]))?
                .filter(|v| identifier(v))
        }))
    }

    fn configuration(&self, key: &str, flag: bool) -> Option<(&'a str, usize)> {
        only(self.words.windows(8).enumerate().filter_map(|(index, w)| {
            let enabled = match &w[6..] {
                ["!", "1"] | ["false", ")"] => flag,
                [v, ")"] if literal(v) == Some("IDE") => !flag,
                _ => false,
            };
            (enabled
                && identifier(w[0])
                && matches!(w[1], "." | "?.")
                && w[2] == "get"
                && w[3] == "("
                && literal(w[4]) == Some(key)
                && w[5] == ",")
                .then_some((w[0], index))
        }))
    }

    fn provider(&self) -> Option<Provider> {
        let t = &self.words;
        let (receiver, gate_read) = self.configuration("enable_i18n", true)?;
        let (preference, locale_read) = self.configuration("locale_source", false)?;
        if receiver != preference
            || !t
                .windows(2)
                .any(|w| literal(w[0]).unwrap_or(w[0]) == "initialMessages" && w[1] == ":")
            || !["localeOverride", "ideLocale", "systemLocale"]
                .iter()
                .all(|p| {
                    t.windows(2)
                        .any(|w| matches!(w[0], "." | "?.") && w[1] == *p)
                })
        {
            return None;
        }
        let (binding, getter, selector, assignment) =
            only(t.windows(2).enumerate().filter_map(|(i, w)| {
                if w != [receiver, "="] {
                    return None;
                }
                let args = &t[i + 2..];
                match args {
                    [binding, ".", getter, "(", selector, ")", ..]
                    | ["(", "0", ",", binding, ".", getter, ")", "(", selector, ")", ..] => {
                        Some((*binding, *getter, literal(selector)?, i))
                    }
                    _ => None,
                }
            }))?;
        // The Rspack factory owns several functions. A local variable or
        // parameter in another closure can have exactly the same spelling.
        for read in [gate_read, locale_read] {
            if read <= assignment {
                return None;
            }
            let mut nested = 0;
            for word in &t[assignment..read] {
                match *word {
                    "{" => nested += 1,
                    "}" if nested > 0 => nested -= 1,
                    "}" | "=>" if nested == 0 => return None,
                    _ => {}
                }
            }
            if nested != 0 {
                return None;
            }
        }
        if !identifier(getter)
            || matches!(getter, "constructor" | "__proto__" | "prototype")
            || selector.is_empty()
            || selector.len() > 32
            || !selector.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        Some(Provider {
            id: self.id.into(),
            dependency: self.dependency(binding)?.into(),
            getter: getter.into(),
            selector: selector.into(),
        })
    }

    fn loader(&self) -> Option<(String, String, String, String)> {
        let paths = self
            .words
            .iter()
            .filter_map(|t| literal(t))
            .filter(|v| v.starts_with("assets/locales/") && v.ends_with(".json.codex-gzip"))
            .collect::<Vec<_>>();
        if paths.len() != 2
            || !self
                .words
                .windows(5)
                .any(|w| w == ["default", "=", "Object", ".", "fromEntries"])
        {
            return None;
        }
        let keys = paths[0]
            .strip_prefix("assets/locales/")?
            .strip_suffix(".json.codex-gzip")?;
        let values = paths[1].strip_prefix("assets/locales/")?;
        let (locale, suffix) = values.split_once('.')?;
        if !matches!(locale, "zh-CN" | "zh-TW" | "zh-HK")
            || !keys.starts_with("keys.")
            || !suffix.strip_prefix(keys)?.starts_with('.')
            || paths.iter().any(|s| s.contains(".."))
        {
            return None;
        }
        Some((
            locale.to_owned(),
            self.id.into(),
            format!("webview/{}", paths[0]),
            format!("webview/{}", paths[1]),
        ))
    }

    fn scoped_token_formatter(&self, file: &str) -> Option<serde_json::Value> {
        use serde_json::json;
        let t = &self.words;
        let has = |id: &str| {
            t.windows(3)
                .any(|w| w[0] == "id" && w[1] == ":" && literal(w[2]) == Some(id))
        };
        let prop = |name: &str| {
            let bindings = t
                .windows(3)
                .filter(|w| w[1] == "." && w[2] == name)
                .map(|w| w[0])
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .filter_map(|binding| self.dependency(binding))
                .collect::<std::collections::BTreeSet<_>>();
            only(bindings.into_iter())
        };
        let chunk = file.split_once('.')?.0.parse::<u32>().ok()?;
        let mut result = json!({"chunk":chunk, "file":file, "name":self.id});
        if has("pages.personMention.profileTokensWithEmphasis") {
            let (binding, key) = only(
                t.windows(2)
                    .enumerate()
                    .filter(|(_, w)| *w == ["tokens", ":"])
                    .filter_map(|(i, _)| export_call(&t[i + 2..])),
            )?;
            result["card"] = json!([self.dependency(binding)?, key]);
        } else if has("chatgpt.profile.usage.tooltip.summary_multiline") {
            let jsx = prop("jsx")?;
            let at = t
                .iter()
                .position(|word| literal(word) == Some("profile.stats.lifetimeTokens"))?;
            let name = t[..at]
                .windows(3)
                .rev()
                .find(|w| w[0] == "function" && w[2] == "(")?[1];
            let export = only(
                t[..at]
                    .windows(6)
                    .filter(|w| w[1..5] == [":", "(", ")", "=>"] && w[5] == name),
            )?[0];
            result["stats"] = json!([jsx, export]);
        } else if has("mcp.stats.tools")
            || has("tabThumbnail.goal.tokens")
            || has("composer.contextWindowUsageTooltip")
        {
            let at = t.iter().position(|word| {
                literal(word).is_some_and(|id| {
                    matches!(
                        id,
                        "composer.contextWindowUsageTooltip"
                            | "mcp.stats.tools"
                            | "tabThumbnail.goal.tokens"
                    )
                })
            })?;
            let lo = t[..at].iter().rposition(|word| *word == "function")?;
            let hi = at
                + t[at..]
                    .iter()
                    .position(|word| *word == "function")
                    .unwrap_or(t.len() - at);
            // MCP formats the summary from a child function closing over
            // the factory's sole Intl hook. Other screens contain many hooks.
            let scope = if has("mcp.stats.tools") {
                &t[..]
            } else {
                &t[lo..hi]
            };
            let receivers = scope
                .windows(3)
                .filter(|w| w[1] == "." && w[2] == "formatNumber")
                .map(|w| w[0])
                .collect::<std::collections::BTreeSet<_>>();
            let calls = scope
                .windows(2)
                .enumerate()
                .filter(|(_, w)| w[1] == "=" && receivers.contains(w[0]))
                .filter_map(|(i, _)| {
                    let expr = &scope[i + 2..];
                    let (binding, key) = export_call(expr)?;
                    let end = if expr[0] == "(" { 8 } else { 4 };
                    (expr.get(end) == Some(&")")).then_some((self.dependency(binding)?, key))
                })
                .collect::<std::collections::BTreeSet<_>>();
            let (intl, key) = only(calls.into_iter())?;
            result["intl"] = json!([intl, key]);
            if has("composer.contextWindowUsageTooltip") {
                result["composer"] = json!([prop("jsx")?, prop("useState")?]);
            }
        } else {
            return None;
        }
        Some(result)
    }
}

pub(super) fn inspect(source: &str, file: &str) -> Option<Modules> {
    let arena = Allocator::default();
    let js = Parser::new(&arena, source, SourceType::unambiguous())
        .with_config(TokensParserConfig)
        .parse();
    if js.fatal_error || !js.diagnostics.is_empty() {
        return None;
    }
    let mut result = Modules::default();
    let mut table = None;
    for stmt in &js.program.body {
        let vars = match stmt {
            Statement::VariableDeclaration(v) => v,
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::VariableDeclaration(v) => v,
                _ => continue,
            },
            _ => continue,
        };
        for item in &vars.declarations {
            if item
                .id
                .get_binding_identifier()
                .is_some_and(|i| i.name.as_str() == "__webpack_modules__")
            {
                let Expression::ObjectExpression(modules) =
                    item.init.as_ref()?.get_inner_expression()
                else {
                    return None;
                };
                if table.replace(modules).is_some() {
                    return None;
                }
            }
        }
    }
    let mut ids = BTreeMap::new();
    for kind in &table?.properties {
        let ObjectPropertyKind::ObjectProperty(prop) = kind else {
            continue;
        };
        let raw = prop.key.span().source_text(source);
        let id = literal(raw).unwrap_or(raw);
        if !identifier(id) || matches!(id, "__proto__" | "constructor" | "prototype") {
            continue;
        }
        let Expression::FunctionExpression(function) = prop.value.get_inner_expression() else {
            continue;
        };
        let Some(param) = function.params.items.get(2) else {
            continue;
        };
        let Some(load) = param.pattern.get_binding_identifier() else {
            continue;
        };
        let Some(body) = function.body.as_ref() else {
            continue;
        };
        let text = body.span.source_text(source);
        if !text.contains("enable_i18n")
            && !text.contains(".json.codex-gzip")
            && ![
                "pages.personMention.profileTokensWithEmphasis",
                "chatgpt.profile.usage.tooltip.summary_multiline",
                "mcp.stats.tools",
                "tabThumbnail.goal.tokens",
                "composer.contextWindowUsageTooltip",
            ]
            .iter()
            .any(|s| text.contains(s))
        {
            continue;
        }
        if ids.insert(id, ()).is_some() {
            return None;
        }
        let start = js
            .tokens
            .partition_point(|tok| tok.start() < body.span.start);
        let end = js.tokens.partition_point(|tok| tok.end() <= body.span.end);
        let factory = Factory {
            id,
            load: load.name.as_str(),
            words: js.tokens[start..end]
                .iter()
                .map(|tok| tok.span().source_text(source))
                .collect(),
        };
        if let Some(provider) = factory.provider() {
            result.providers.push(provider);
        }
        if let Some(loader) = factory.loader() {
            result.loaders.push(loader);
        }
        if let Some(token) = factory.scoped_token_formatter(file) {
            result.tokens.push(token);
        }
    }
    Some(result)
}

#[test]
fn scoped_formatters_follow_unbound_exports_as_well_as_direct_calls() {
    for call in ["k=hook.A()", "k=(0,hook.A)()"] {
        let code = format!(
            r#"export const __webpack_modules__={{C(e,a,n){{var hook=n("intl");function render(){{let {call};return {{id:"mcp.stats.tools",tokens:k.formatNumber(240)}}}}}}}}"#
        );
        let roles = inspect(&code, "72.rebuilt.js").unwrap().tokens;
        assert_eq!(roles.len(), 1, "{call}");
        assert_eq!(roles[0]["intl"], serde_json::json!(["intl", "A"]));
    }
    for call in ["T.eX(ctx,value)", "(0,T.eX)(ctx,value)"] {
        let code = format!(
            r#"export const __webpack_modules__={{C(e,a,n){{var T=n("formatter");return {{id:"pages.personMention.profileTokensWithEmphasis",values:{{tokens:{call}}}}}}}}}"#
        );
        let roles = inspect(&code, "72.rebuilt.js").unwrap().tokens;
        assert_eq!(roles.len(), 1, "{call}");
        assert_eq!(roles[0]["card"], serde_json::json!(["formatter", "eX"]));
    }
}
