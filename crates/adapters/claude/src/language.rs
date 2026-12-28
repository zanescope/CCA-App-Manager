//! Locale arrays are interpreted as syntax, never substituted inside arbitrary
//! comments, bundled source maps, regular expressions or quoted examples.
use oxc_allocator::Allocator;
use oxc_ast::ast::{ArrayExpressionElement, Expression};
use oxc_parser::{config::TokensParserConfig, Parser};
use oxc_span::SourceType;
use std::{collections::HashSet, sync::LazyLock};

pub(super) fn candidate(source: &str) -> bool {
    source.contains("en-US") && source.contains('[')
}

fn tag(value: &str) -> bool {
    let mut parts = value.split('-');
    let Some(language) = parts.next() else {
        return false;
    };
    if !(2..=3).contains(&language.len()) || !language.bytes().all(|c| c.is_ascii_lowercase()) {
        return false;
    }
    for (index, part) in parts.enumerate() {
        let region = (part.len() == 2 && part.bytes().all(|b| b.is_ascii_uppercase()))
            || (part.len() == 3 && part.bytes().all(|b| b.is_ascii_digit()));
        let script = part.len() == 4
            && part.as_bytes()[0].is_ascii_uppercase()
            && part[1..].bytes().all(|c| c.is_ascii_lowercase());
        let variant =
            (4..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric());
        if !region && !script && !(index > 0 && variant) {
            return false;
        }
    }
    true
}

fn arrays(source: &str, runtime: &str) -> (usize, usize, Option<String>) {
    if !candidate(source) {
        return (0, 0, None);
    }
    let arena = Allocator::default();
    let program = Parser::new(&arena, source, SourceType::unambiguous())
        .with_config(TokensParserConfig)
        .parse();
    if program.fatal_error || !program.diagnostics.is_empty() {
        return (0, 0, None);
    }
    let tokens = &program.tokens;
    let token = |index: usize| tokens.get(index).map(|t| t.span().source_text(source));
    let mut edits = Vec::new();
    let mut present = 0;
    for (index, start) in tokens.iter().enumerate() {
        if token(index) != Some("[")
            || !token(index + 1).is_some_and(|s| s.starts_with(['\'', '"']))
        {
            continue;
        }
        let Some(close) =
            (index + 1..tokens.len().min(index + 515)).find(|&i| token(i) == Some("]"))
        else {
            continue;
        };
        let at = start.start() as usize;
        let end = tokens[close].end() as usize;
        let raw = &source[at..end];
        if !raw.contains("en-US") || raw.len() > 16384 {
            continue;
        }
        let context = index
            .checked_sub(2)
            .and_then(token)
            .unwrap_or("")
            .to_ascii_lowercase();
        // The bundled HTML editor also publishes a lang: [...] completion list.
        // Those are tag attributes, unrelated to the host locale selector.
        if context.trim_matches(['\'', '"']) == "lang" && token(index - 1) == Some(":") {
            continue;
        }
        let named = context.contains("locale") || context.contains("lang");
        let region = Allocator::default();
        let Ok(Expression::ArrayExpression(array)) =
            Parser::new(&region, raw, SourceType::unambiguous()).parse_expression()
        else {
            continue;
        };
        let mut values = HashSet::new();
        let mut chinese = None;
        let mut valid = true;
        for item in &array.elements {
            let ArrayExpressionElement::StringLiteral(lit) = item else {
                valid = false;
                break;
            };
            let Some(value) = lit.value.as_str().filter(|v| tag(v)) else {
                valid = false;
                break;
            };
            if !values.insert(value) {
                valid = false;
                break;
            }
            if matches!(value, "zh-Hans" | "zh-Hant") {
                chinese = Some(lit.span);
            }
        }
        let ordinary = values
            .iter()
            .filter(|value| !value.starts_with("zh-"))
            .count();
        if !valid || !values.contains("en-US") || ordinary < if named { 2 } else { 5 } {
            continue;
        }
        if values.contains(runtime) {
            present += 1;
            continue;
        }
        if let Some(span) = chinese {
            edits.push((
                at + span.start as usize,
                at + span.end as usize,
                format!("\"{runtime}\""),
            ));
        } else {
            let comma = if token(close - 1) == Some(",") {
                ""
            } else {
                ","
            };
            edits.push((end - 1, end - 1, format!("{comma}\"{runtime}\"")));
        }
    }
    let count = edits.len();
    if count == 0 {
        return (0, present, None);
    }
    let mut out = source.to_owned();
    for (start, end, insert) in edits.into_iter().rev() {
        out.replace_range(start..end, &insert);
    }
    (count, present, Some(out))
}

pub(super) fn patch(source: &str, runtime: &str, html: bool) -> (usize, usize, Option<String>) {
    if !html {
        return arrays(source, runtime);
    }
    static SCRIPTS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"(?is)<!--.*?-->|<script\b([^>]*)>(.*?)</script\s*>").unwrap()
    });
    static NOT_JS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r#"(?i)(?:^|\s)src\s*=|\btype\s*=\s*['"]?(?:application/(?:json|ld\+json)|text/(?:template|plain)|importmap)"#).unwrap()
    });
    let mut output = source.to_owned();
    let mut count = 0;
    let mut seen = 0;
    let scripts = SCRIPTS.captures_iter(source).collect::<Vec<_>>();
    for captures in scripts.into_iter().rev() {
        let (Some(attrs), Some(body)) = (captures.get(1), captures.get(2)) else {
            continue;
        };
        if NOT_JS.is_match(attrs.as_str()) {
            continue;
        }
        let (replaced, present, next) = arrays(body.as_str(), runtime);
        count += replaced;
        seen += present;
        if let Some(next) = next {
            output.replace_range(body.range(), &next);
        }
    }
    (count, seen, (count > 0).then_some(output))
}
