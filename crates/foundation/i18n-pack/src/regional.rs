// SPDX-License-Identifier: AGPL-3.0-only
//! Hong Kong conversion for legacy Taiwan-only overrides and client-owned
//! shell resources. Compiled Hong Kong translations are used verbatim.
use super::{LocalizationPack, PackLocale};
use regex::{Captures, Regex};
use std::{borrow::Cow, collections::HashMap, sync::LazyLock};

// Longest match first, one pass. Only match Chinese phrases, never identifiers,
// ICU arguments, HTML tags, JS source, regexes or capture references.
static TERMS: LazyLock<HashMap<&str, &str>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../regions/zh-HK.json")).expect("valid HK glossary")
});
static MATCHER: LazyLock<Regex> = LazyLock::new(|| {
    let mut keys: Vec<_> = TERMS.keys().copied().collect();
    keys.sort_unstable_by_key(|key| std::cmp::Reverse(key.len()));
    Regex::new(&keys.join("|")).expect("valid HK terms")
});

pub fn hong_kong_text(text: &str) -> Cow<'_, str> {
    MATCHER.replace_all(text, |m: &Captures<'_>| TERMS[&m[0]])
}

pub(super) fn convert_legacy_taiwan_pack(pack: &mut LocalizationPack) {
    debug_assert_eq!(pack.locale, PackLocale::ZhTw);
    pack.locale = PackLocale::ZhHk;
    fn convert(text: &mut String) {
        if let Cow::Owned(new) = hong_kong_text(text) {
            *text = new;
        }
    }
    convert(&mut pack.description);
    for entry in &mut pack.entries {
        convert(&mut entry.target);
    }
    for rule in &mut pack.dynamic_patterns {
        convert(&mut rule.replacement);
    }
    for text in pack.json_catalog.values_mut() {
        convert(text);
    }
    for plugin in pack.plugin_metadata.values_mut() {
        for text in [
            &mut plugin.display_name,
            &mut plugin.short_description,
            &mut plugin.long_description,
            &mut plugin.category,
        ]
        .into_iter()
        .flatten()
        .chain(&mut plugin.default_prompt)
        {
            convert(text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terms_are_literal_and_stable() {
        for (key, value) in TERMS.iter() {
            assert!(key.chars().all(|c| ('一'..='鿿').contains(&c)));
            assert_eq!(hong_kong_text(key), *value);
            assert_eq!(hong_kong_text(value), *value);
        }
        assert_eq!(
            hong_kong_text("<link>網際網路</link> {name} 的隱私權設定 $1"),
            "<link>互聯網</link> {name} 的私隱設定 $1"
        );
    }
}
