//! Compare placeholders against the actual message, including nested ICU branches.
// SPDX-License-Identifier: AGPL-3.0-only

use regex::Regex;
use std::{collections::BTreeSet, sync::OnceLock};

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part<'a> {
    Token(&'a str, &'a str),
    Choice(&'a str, &'a str, Vec<(&'a str, Vec<Part<'a>>)>),
}

fn signature<'a>(text: &mut &'a str, depth: u8, plural: bool) -> Option<Vec<Part<'a>>> {
    if depth > 32 {
        return None;
    }
    static TOKEN: OnceLock<Regex> = OnceLock::new();
    let token = TOKEN.get_or_init(|| Regex::new(
        r"'<[a-zA-Z0-9_-]+>'|'\{'|'\}'|'#'|[{}#]|%(?:\d+\$)?[sdifuxXo]|\$\d+|</?[a-zA-Z][a-zA-Z0-9_-]*>"
    ).unwrap());
    let mut parts = vec![];
    let mut tags = vec![];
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
            "{" => {
                let end = text.find([',', '}', '{'])?;
                let name = text[..end].trim();
                if name.is_empty() || name.contains(char::is_whitespace) {
                    return None;
                }
                let separator = text.as_bytes()[end];
                *text = &text[end + 1..];
                match separator {
                    b'}' => {
                        parts.push(Part::Token(name, ""));
                        continue;
                    }
                    b',' => (),
                    _ => return None,
                }
                let end = text.find([',', '}', '{'])?;
                let kind = text[..end].trim();
                if !matches!(kind, "plural" | "select" | "selectordinal") {
                    let end = text.find(['{', '}'])?;
                    if text.as_bytes()[end] != b'}' {
                        return None;
                    }
                    // Claude's two token thresholds use a literal K with a 1/1000
                    // scale in Chinese. Keep all other number skeletons strict.
                    let style = text[..end].trim();
                    let style = if matches!(name, "cacheMissTokens" | "longContextTokens")
                        && style == "number, ::scale/0.001"
                        && text[end + 1..].starts_with('K')
                    {
                        "number, ::compact-short"
                    } else {
                        style
                    };
                    parts.push(Part::Token(name, style));
                    *text = &text[end + 1..];
                    continue;
                }
                if text.as_bytes()[end] != b',' {
                    return None;
                }
                *text = &text[end + 1..];
                let mut arms = vec![];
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
                    if label.is_empty() {
                        return None;
                    }
                    arms.push((
                        label,
                        signature(text, depth + 1, plural || kind != "select")?,
                    ));
                }
                arms.sort_unstable();
                if !arms.iter().any(|(k, _)| *k == "other")
                    || arms.windows(2).any(|w| w[0].0 == w[1].0)
                {
                    return None;
                }
                parts.push(Part::Choice(name, kind, arms));
            }
            "#" if !plural => (),
            s if s.starts_with("'<") => parts.push(Part::Token(s, "literal")),
            s if s.starts_with('\'') => (),
            s if s.starts_with("</") => {
                if tags.pop() != Some(&s[2..s.len() - 1]) {
                    return None;
                }
            }
            s if s.starts_with('<') => {
                tags.push(&s[1..s.len() - 1]);
                parts.push(Part::Token(s, "tag"));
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
    fn names<'a>(items: &[Part<'a>], out: &mut BTreeSet<&'a str>) {
        for item in items {
            match item {
                Part::Token("#", _) => (),
                Part::Token(k, _) => {
                    out.insert(k);
                }
                Part::Choice(k, _, arms) => {
                    out.insert(k);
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
