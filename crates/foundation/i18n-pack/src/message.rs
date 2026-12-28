//! Compare placeholders against the actual message, including nested ICU branches.
// SPDX-License-Identifier: AGPL-3.0-only

use regex::Regex;
use std::{collections::BTreeSet, sync::OnceLock};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part<'a> {
    Token(&'a str, &'a str),
    Tag(&'a str, Vec<Part<'a>>),
    Choice(&'a str, &'a str, u64, Vec<(&'a str, Vec<Part<'a>>)>),
}

// The AST discards prose but retains scope, multiplicity, and formatting.
// The renderer uses the same matching rules in its isolated main-world hook.
fn identifier(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c == '_' || c.is_alphanumeric())
}

fn argument<'a>(text: &mut &'a str, depth: u8, plural: bool) -> Option<Part<'a>> {
    let end = text.find([',', '}', '{'])?;
    let name = text[..end].trim();
    if !identifier(name) {
        return None;
    }
    let separator = text.as_bytes()[end];
    *text = &text[end + 1..];
    match separator {
        b'}' => return Some(Part::Token(name, "")),
        b',' => (),
        _ => return None,
    }
    let end = text.find([',', '}', '{'])?;
    let kind = text[..end].trim();
    if matches!(kind, "number" | "date" | "time") {
        let end = text.find(['{', '}'])?;
        if text.as_bytes()[end] != b'}' {
            return None;
        }
        let style = text[..end].trim();
        if style
            .split_once(',')
            .is_some_and(|(_, style)| matches!(style.trim(), "" | "::"))
        {
            return None;
        }
        *text = &text[end + 1..];
        // Preserve the existing Claude compact threshold exception.
        let style = if matches!(name, "cacheMissTokens" | "longContextTokens")
            && style == "number, ::scale/0.001"
            && text.starts_with('K')
        {
            "number, ::compact-short"
        } else {
            style
        };
        return Some(Part::Token(name, style));
    }
    if !matches!(kind, "select" | "plural" | "selectordinal") || text.as_bytes()[end] != b',' {
        return None;
    }
    *text = text[end + 1..].trim_start();
    let mut offset = 0;
    if kind != "select" {
        if let Some(rest) = text.strip_prefix("offset:") {
            let rest = rest.trim_start();
            let end = rest.find(|c: char| !c.is_ascii_digit())?;
            offset = rest[..end].parse().ok()?;
            *text = &rest[end..];
        }
    }
    let mut arms = Vec::new();
    loop {
        let end = text.find(['{', '}'])?;
        let label = text[..end].trim();
        let open = text.as_bytes()[end] == b'{';
        *text = &text[end + 1..];
        if !open {
            if !label.is_empty() {
                return None;
            }
            break;
        }
        let numbered = kind != "select"
            && label
                .strip_prefix('=')
                .is_some_and(|n| n.parse::<i64>().is_ok());
        if !(identifier(label) || numbered) {
            return None;
        }
        arms.push((
            label,
            signature(text, depth + 1, plural || kind != "select")?,
        ));
    }
    arms.sort_unstable();
    if !arms.iter().any(|(key, _)| *key == "other") || arms.windows(2).any(|w| w[0].0 == w[1].0) {
        return None;
    }
    Some(Part::Choice(name, kind, offset, arms))
}

// ICU only starts a quoted run before syntax characters. Doubled apostrophes
// are literal, including inside a run. A trailing quoted run extends to EOF.
fn apostrophe(text: &mut &str, plural: bool) {
    if let Some(next) = text.strip_prefix('\'') {
        *text = next;
        return;
    }
    if !(text.starts_with(['{', '}', '<', '>']) || plural && text.starts_with('#')) {
        return;
    }
    while let Some(pos) = text.find('\'') {
        *text = &text[pos + 1..];
        if let Some(rest) = text.strip_prefix('\'') {
            *text = rest;
        } else {
            return;
        }
    }
    *text = "";
}

fn signature<'a>(text: &mut &'a str, depth: u8, plural: bool) -> Option<Vec<Part<'a>>> {
    if depth > 32 {
        return None;
    }
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    let token = TOKEN.get_or_init(|| {
        Regex::new(
            r"['{}#]|%(?:\d+\$)?[sdifuxXo]|\$\d+|</?[a-zA-Z][a-zA-Z0-9_.-]*\s*/?>|</?[a-zA-Z]",
        )
        .unwrap()
    });
    let mut parts = Vec::new();
    let mut tags = Vec::new();
    while let Some(hit) = token.find(text) {
        let symbol = hit.as_str();
        *text = &text[hit.end()..];
        match symbol {
            "}" => {
                if depth == 0 || !tags.is_empty() {
                    return None;
                }
                parts.sort_unstable();
                return Some(parts);
            }
            "{" => parts.push(argument(text, depth, plural)?),
            "#" if !plural => (),
            "'" => apostrophe(text, plural),
            s if s.starts_with('<') && !s.ends_with('>') => return None,
            s if s.starts_with("</") => {
                let (name, mut prior): (&str, Vec<Part<'a>>) = tags.pop()?;
                if name != s[2..s.len() - 1].trim_end() {
                    return None;
                }
                parts.sort_unstable();
                prior.push(Part::Tag(name, parts));
                parts = prior;
            }
            s if s.starts_with('<') && s.ends_with("/>") => {
                parts.push(Part::Token(s[1..s.len() - 2].trim_end(), "self-closing"));
            }
            s if s.starts_with('<') => {
                if tags.len() >= 32 {
                    return None;
                }
                tags.push((s[1..s.len() - 1].trim_end(), std::mem::take(&mut parts)));
            }
            s => parts.push(Part::Token(s, "")),
        }
    }
    if depth != 0 || !tags.is_empty() {
        return None;
    }
    parts.sort_unstable();
    Some(parts)
}

pub(super) fn valid_catalog_message(mut text: &str) -> bool {
    signature(&mut text, 0, false).is_some()
}

/// Catalog IDs can be reused across builds. Compare arguments per branch, allowing reordering.
pub fn message_compatible(mut source: &str, mut translation: &str) -> bool {
    source == translation
        || signature(&mut source, 0, false).is_some_and(|args| {
            signature(&mut translation, 0, false).is_some_and(|translated| args == translated)
        })
}

/// The client's own Chinese catalog may collapse a plural to a plain number.
/// Only accept that optimization for the sibling shipped in the same archive.
pub fn bundled_message_compatible(mut source: &str, mut translation: &str) -> bool {
    fn names<'a>(items: &[Part<'a>], out: &mut BTreeSet<(&'static str, &'a str)>) {
        for item in items {
            match item {
                Part::Token("#", _) => (),
                Part::Token(k, "self-closing") => {
                    out.insert(("self-closing", k));
                }
                Part::Token(k, _) => {
                    out.insert(("argument", k));
                }
                Part::Tag(k, children) => {
                    out.insert(("tag", k));
                    names(children, out);
                }
                Part::Choice(k, _, _, arms) => {
                    out.insert(("argument", k));
                    for (_, nested) in arms {
                        names(nested, out);
                    }
                }
            }
        }
    }
    if source == translation {
        return true;
    }
    let (Some(a), Some(b)) = (
        signature(&mut source, 0, false),
        signature(&mut translation, 0, false),
    ) else {
        return false;
    };
    let mut expected = BTreeSet::new();
    let mut provided = BTreeSet::new();
    names(&a, &mut expected);
    names(&b, &mut provided);
    expected == provided
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn formatjs_rich_text_apostrophes_and_scoped_plural_offsets() {
        assert!(message_compatible(
            "It''s <b>{who}</b><br/>",
            "<b>{who}</b><br /> 好"
        ));
        assert!(message_compatible("'{example}' {name}", "{name}"));
        assert!(message_compatible("''{name}''", "{name}"));
        assert!(!message_compatible("''{name}''", "姓名"));
        assert!(!message_compatible("Text<br/>", "文字"));
        assert!(!message_compatible(
            "<link>{url}</link>",
            "<link>链接</link>{url}"
        ));
        assert!(!message_compatible("{name}", "{name}<bogus"));
        assert!(!message_compatible("Click", "点<br onClick='x'/>"));
        assert!(!message_compatible("Hello", "{bad, nonsense}"));
        assert!(message_compatible(
            "{n, plural, offset:1 =0 {none} one {one} other {# items}}",
            "{n, plural, offset:1 other {# 项} one {一项} =0 {无}}"
        ));
        assert!(!message_compatible(
            "{n, plural, offset:1 =0 {none} other {# items}}",
            "{n, plural, offset:2 =0 {无} other {# 项}}"
        ));
    }
    #[test]
    fn allows_only_equivalent_scaled_token_thresholds() {
        for name in ["cacheMissTokens", "longContextTokens", "price"] {
            let src = format!("{{{name}, number, ::compact-short}}");
            let scaled = format!("{{{name}, number, ::scale/0.001}}");
            assert_eq!(
                message_compatible(&src, &format!("{scaled}K")),
                name != "price"
            );
            assert!(!message_compatible(&src, &scaled));
            assert!(!message_compatible(&src, &format!("{scaled}M")));
            assert!(!message_compatible(
                &src,
                &format!("{{{name}, number, ::scale/0.01}}K")
            ));
        }
    }

    #[test]
    fn preserves_nested_icu_branches_and_arguments() {
        let src = "{n, plural, one {# item for {who}} other {# items}}";
        assert!(message_compatible(
            src,
            "{n, plural, other {# 项} one {{who} 的 # 项}}"
        ));
        assert!(!message_compatible(
            src,
            "{n, plural, other {{who} 的 # 项} one {# 项}}"
        ));
        assert!(!message_compatible(src, "{n, plural, other {# 项}}"));
        assert!(message_compatible(
            "{type, select, group {group} other {user}}",
            "{type, select, group {群组} other {用户}}"
        ));
        assert!(!message_compatible("{n, number}", "{n, date}"));
        assert!(!message_compatible("{name}", "{name} {name}"));
        assert!(!message_compatible("{name}", "{who}"));
        assert!(!message_compatible("<a>{name}</a>", "<a>{name}"));
        assert!(message_compatible("{name} %s $1", "$1 %s {name}"));
        assert!(bundled_message_compatible(
            "{n, plural, one {# day} other {# days}}",
            "{n} 天"
        ));
        assert!(!bundled_message_compatible(
            "{n, plural, one {# day} other {# days}}",
            "天"
        ));
    }
}
