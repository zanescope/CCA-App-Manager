//! Approved display surfaces, keyed by their co-occurring object fields.
//! No offset, module basename or archive version authorizes a replacement.
use super::{ClaudeError, JsonCatalogTarget, Result};
use asar_core::ParsedAsar;
use oxc_allocator::Allocator;
use oxc_ast::ast::{Expression, ObjectPropertyKind, PropertyKey};
use oxc_parser::{Parser, Token};
use oxc_span::SourceType;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::LazyLock,
};

type Rule = (&'static str, &'static str, usize);
type Groups = [Vec<Vec<Rule>>; 2];
static GROUPS: LazyLock<Groups> = LazyLock::new(|| {
    serde_json::from_str(include_str!("groups.json")).expect("reviewed label groups")
});
static MESSAGES: LazyLock<BTreeMap<&str, String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("messages.json")).expect("reviewed gated messages")
});
const DISPLAY: &str = "/*CCA_CLAUDE_REVIEWED_V1*/";
const GATED: &str = "/*CCA_CLAUDE_GATED_V1*/";

#[derive(Clone)]
struct Edit {
    start: usize,
    end: usize,
    value: String,
}

fn replace(token: &Token, text: &str) -> Result<Edit> {
    Ok(Edit {
        start: token.start() as usize,
        end: token.end() as usize,
        value: serde_json::to_string(text).map_err(|e| ClaudeError::InvalidPack(e.to_string()))?,
    })
}

struct Script<'a> {
    source: &'a str,
    tokens: &'a [Token],
}
impl<'a> Script<'a> {
    fn at(&self, index: usize) -> &'a str {
        self.tokens
            .get(index)
            .map_or("", |t| t.span().source_text(self.source))
    }
    fn sibling(&self, index: usize, evidence: &str) -> bool {
        // Parse the complete enclosing literal. Neither a neighboring dialog
        // nor a nested object can provide a missing field of this one.
        let mut depth = 0;
        let Some(left) = (index.saturating_sub(2048)..index).rev().find(|&i| {
            match self.at(i) {
                "}" => depth += 1,
                "{" if depth == 0 => return true,
                "{" => depth -= 1,
                _ => {}
            }
            false
        }) else {
            return false;
        };
        let Some(right) = (index + 1..(index + 2048).min(self.tokens.len())).find(|&i| {
            match self.at(i) {
                "{" => depth += 1,
                "}" if depth == 0 => return true,
                "}" => depth -= 1,
                _ => {}
            }
            false
        }) else {
            return false;
        };
        let start = self.tokens[left].start() as usize;
        let raw = &self.source[start..self.tokens[right].end() as usize];
        let arena = Allocator::default();
        let Ok(Expression::ObjectExpression(object)) =
            Parser::new(&arena, raw, SourceType::mjs()).parse_expression()
        else {
            return false;
        };
        let mut owns = false;
        let mut companion = false;
        for item in &object.properties {
            if let ObjectPropertyKind::ObjectProperty(property) = item {
                if property.key.is_computed() {
                    continue;
                }
                owns |= matches!(&property.value,Expression::StringLiteral(s) if s.span.start as usize+start==self.tokens[index].start() as usize);
                companion |= property
                    .key
                    .static_name()
                    .as_ref()
                    .and_then(|name| name.as_str())
                    == Some(evidence);
            }
        }
        owns && companion
    }
    fn supports(&self, field: &str, label: &str, i: usize, single: bool) -> bool {
        if i < 3 {
            return false;
        }
        if field == "trace" {
            return matches!(self.at(i - 2), r#""performance""# | r#""rendering""#)
                && self.at(i - 3) == "("
                && self.at(i - 1) == ","
                && self.at(i + 1) == ")";
        }
        if field == "curated" {
            return self.at(i - 1) == "="
                && self.at(i + 1) == ","
                && self.at(i + 3) == "="
                && self.at(i + 4) == "[";
        }
        if self.at(i - 1) != ":"
            || self.at(i - 2).trim_matches(['\'', '"']) != field
            || !matches!(self.at(i - 3), "{" | ",")
            || !matches!(self.at(i + 1), "," | "}")
        {
            return false;
        }
        if single {
            // A single common label is insufficient. Require the sibling
            // property which identifies that dialog, accelerator or button.
            let evidence = match label {
                "Choose a Claude data folder" => "properties",
                "Full Screen" => "accelerator",
                "Toggle coordinator mode" => "tooltip",
                "Allowed sites" => "description",
                "Open in Slack" => "href",
                "Sharing opens here." => "data-testid",
                _ => "message",
            };
            if !self.sibling(i, evidence) {
                return false;
            }
        }
        // Require a static data property with a literal value. This rejects
        // dynamic keys, methods, spreads and expression tails.
        let fragment = format!("{{{}:{}}}", self.at(i - 2), self.at(i));
        let arena = Allocator::default();
        let Ok(Expression::ObjectExpression(object)) =
            Parser::new(&arena, &fragment, SourceType::mjs()).parse_expression()
        else {
            return false;
        };
        matches!(object.properties.as_slice(),[ObjectPropertyKind::ObjectProperty(p)]
            if !p.key.is_computed() && matches!(&p.value,Expression::StringLiteral(value) if value.value.as_str()==Some(label)))
    }

    fn display(
        &self,
        rules: &[Rule],
        dictionary: &BTreeMap<String, String>,
    ) -> Result<Option<Vec<Edit>>> {
        let mut edits = Vec::new();
        for &(field, english, required) in rules {
            let mut count = 0;
            for (index, token) in self.tokens.iter().enumerate() {
                let raw = self.at(index);
                if raw.len() != english.len() + 2
                    || !raw.starts_with(['"', '\''])
                    || raw.get(1..raw.len() - 1) != Some(english)
                    || !self.supports(field, english, index, rules.len() == 1)
                {
                    continue;
                }
                count += 1;
                if let Some(value) = dictionary.get(english).filter(|value| {
                    *value != english && i18n_pack::message_compatible(english, value)
                }) {
                    edits.push(replace(token, value)?);
                }
            }
            if count != required {
                return Ok(None);
            }
        }
        Ok(Some(edits))
    }

    fn gated(&self, catalog: &BTreeMap<String, String>) -> Result<Option<Vec<Edit>>> {
        let feature = |word: &str| {
            self.tokens
                .iter()
                .any(|t| t.span().source_text(self.source) == word)
        };
        if !["gatedMessagesFor", "messages", "gates"]
            .iter()
            .all(|word| feature(word))
        {
            return Ok(None);
        }
        let mut edits = Vec::new();
        let mut ids = BTreeSet::new();
        for (i, start) in self.tokens.iter().enumerate() {
            if self.at(i) != "{"
                || !(self.at(i + 1).starts_with("\"secret:")
                    || self.at(i + 1).starts_with("'secret:"))
            {
                continue;
            }
            let Some(stop) = (i + 1..self.tokens.len()).find(|&k| matches!(self.at(k), "}" | "{"))
            else {
                continue;
            };
            if self.at(stop) != "}" {
                continue;
            }
            let offset = start.start() as usize;
            let raw = &self.source[offset..self.tokens[stop].end() as usize];
            let arena = Allocator::default();
            let Ok(Expression::ObjectExpression(map)) =
                Parser::new(&arena, raw, SourceType::mjs()).parse_expression()
            else {
                continue;
            };
            for property in &map.properties {
                let ObjectPropertyKind::ObjectProperty(pair) = property else {
                    continue;
                };
                let (PropertyKey::StaticStringLiteral(key), Expression::StringLiteral(literal)) =
                    (&pair.key, &pair.value)
                else {
                    continue;
                };
                let Some(id) = key.value.as_str().filter(|id| id.starts_with("secret:")) else {
                    continue;
                };
                let (Some(english), Some(value)) = (MESSAGES.get(id), catalog.get(id)) else {
                    continue;
                };
                let old = literal.span.source_text(raw);
                if old.get(1..old.len() - 1) != Some(english.as_str())
                    || value == english
                    || !i18n_pack::message_compatible(english, value)
                {
                    continue;
                }
                if !ids.insert(id.to_owned()) {
                    return Ok(None);
                }
                edits.push(Edit {
                    start: offset + literal.span.start as usize,
                    end: offset + literal.span.end as usize,
                    value: serde_json::to_string(value)
                        .map_err(|e| ClaudeError::InvalidPack(e.to_string()))?,
                });
            }
        }
        Ok((!edits.is_empty()).then_some(edits))
    }
}

// The offsets of every candidate belong to this view. Re-open the same
// staged bytes for application, including file-backed replacements.
fn current(archive: &ParsedAsar, spec: &asar_core::AsarPatchSpec, name: &str) -> Result<String> {
    if let Some(payload) = spec.replacements.get(name) {
        return String::from_utf8(payload.read_bytes()?)
            .map_err(|_| ClaudeError::InvalidPack("前序改写生成的脚本编码无效。".into()));
    }
    Ok(archive.read_entry_utf8(name)?)
}

pub(super) fn apply(
    archive: &ParsedAsar,
    secondary: bool,
    dictionary: &BTreeMap<String, String>,
    catalog: &BTreeMap<String, String>,
    target: &mut JsonCatalogTarget<'_>,
) -> Result<()> {
    let groups = &GROUPS[usize::from(secondary)];
    let mut candidates: BTreeMap<usize, Vec<(&str, Vec<Edit>)>> = BTreeMap::new();
    let gated = groups.len();
    for entry in archive.entries() {
        let name = entry.relative_path.as_str();
        if entry.unpacked
            || entry.is_symlink
            || entry.size > 32 * 1024 * 1024
            || !(name.ends_with(".js") || name.ends_with(".mjs") || name.ends_with(".cjs"))
            || !(if secondary {
                name.starts_with("assets/")
            } else {
                name.starts_with(".vite/")
            })
        {
            continue;
        }
        let source = match current(archive, target.spec, name) {
            Ok(source) => source,
            // Preserve the original optional scan for unreadable stock.
            Err(_) if !target.spec.replacements.contains_key(name) => continue,
            Err(error) => return Err(error),
        };
        let secrets = !secondary
            && !source.contains(GATED)
            && source.contains("gatedMessagesFor")
            && source.contains("secret:");
        let display = !source.contains(DISPLAY);
        let possible = groups
            .iter()
            .enumerate()
            .filter(|(_, group)| display && group.iter().all(|(_, text, _)| source.contains(text)))
            .collect::<Vec<_>>();
        if !secrets && possible.is_empty() {
            continue;
        }
        let arena = Allocator::default();
        let Some(parsed) = crate::syntax::script(&arena, &source) else {
            continue;
        };
        let script = Script {
            source: &source,
            tokens: &parsed.tokens,
        };
        if secrets {
            if let Some(edits) = script.gated(catalog)? {
                candidates.entry(gated).or_default().push((name, edits));
            }
        }
        for (index, group) in possible {
            if let Some(edits) = script.display(group, dictionary)? {
                if !edits.is_empty() {
                    candidates.entry(index).or_default().push((name, edits));
                }
            }
        }
    }
    let mut selected: BTreeMap<&str, (Vec<Edit>, BTreeSet<&str>)> = BTreeMap::new();
    for (index, mut matches) in candidates {
        if matches.len() != 1 {
            target
                .diagnostics
                .push(format!("reviewed:{index}:ambiguous"));
            continue;
        }
        let (name, edits) = matches.pop().expect("unique candidate");
        if crate::syntax::bytecode(archive, name) {
            target
                .diagnostics
                .push(format!("reviewed:{index}:bytecode"));
            continue;
        }
        let (replacements, tags) = selected.entry(name).or_default();
        replacements.extend(edits);
        tags.insert(if index == gated { GATED } else { DISPLAY });
    }
    if !selected.is_empty() {
        target.spec.source_archive_sha256 = Some(archive.archive_sha256()?);
    }
    for (name, (mut edits, tags)) in selected {
        edits.sort_by_key(|e| e.start);
        if edits.windows(2).any(|w| w[0].end > w[1].start) {
            target.diagnostics.push("reviewed:overlap".into());
            continue;
        }
        let mut source = current(archive, target.spec, name)?;
        for edit in edits.iter().rev() {
            source.replace_range(edit.start..edit.end, &edit.value);
        }
        for tag in tags {
            source.push('\n');
            source.push_str(tag);
        }
        if crate::syntax::script(&Allocator::default(), &source).is_none() {
            target.diagnostics.push("reviewed:syntax".into());
            continue;
        }
        target
            .spec
            .replace_output(name, source.into_bytes(), target.sink)?;
        if !target.patched_entries.iter().any(|p| p == name) {
            target.patched_entries.push(name.into());
        }
        target.stats.replaced_count += edits.len();
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn every_pre_semantic_reviewed_site_still_has_an_explicit_surface() {
    for (index, raw) in [include_str!("app.json"), include_str!("ion.json")]
        .into_iter()
        .enumerate()
    {
        let old: BTreeMap<&str, Vec<(usize, &str)>> = serde_json::from_str(raw).unwrap();
        let mut previous = old
            .into_values()
            .flatten()
            .map(|(_, text)| text)
            .collect::<Vec<_>>();
        let mut current = GROUPS[index]
            .iter()
            .flatten()
            .flat_map(|(_, text, n)| std::iter::repeat_n(*text, *n))
            .collect::<Vec<_>>();
        previous.sort();
        current.sort();
        assert_eq!(previous, current);
    }
    let old: Vec<(usize, &str, String)> = serde_json::from_str(include_str!("gated.json")).unwrap();
    let mapped: BTreeMap<_, _> = old.into_iter().map(|(_, k, v)| (k, v)).collect();
    assert_eq!(&mapped, &*MESSAGES);
}

#[cfg(test)]
#[test]
fn adjacent_objects_are_not_dialog_evidence() {
    for (source, count) in [
        (
            r#"const adjacent=[{title:"File Access Request"},{message:"unrelated"}];"#,
            false,
        ),
        (
            r#"show({title:"File Access Request",nested:{message:"unrelated"}});"#,
            false,
        ),
        (
            r#"show({message:format(name),title:"File Access Request"});"#,
            true,
        ),
    ] {
        let arena = Allocator::default();
        let parsed = crate::syntax::script(&arena, source).unwrap();
        let script = Script {
            source,
            tokens: &parsed.tokens,
        };
        let dictionary = BTreeMap::from([("File Access Request".into(), "文件访问请求".into())]);
        assert_eq!(
            script
                .display(&[("title", "File Access Request", 1)], &dictionary)
                .unwrap()
                .is_some(),
            count,
            "{source}"
        );
    }
}

#[cfg(test)]
#[test]
fn agy_review_display_group_composes_at_shifted_offsets_and_requires_uniqueness() {
    let path = ".vite/build/merged.js";
    let body = r#"show({title:"File Access Request",message:format(name)});"#;
    let staged = format!("const label='已改写且长度不同';{body}");
    let words = BTreeMap::from([("File Access Request".to_owned(), "文件访问请求".to_owned())]);
    for duplicate in [false, true] {
        let mut fixture = asar_core::fixture::AsarFixtureBuilder::new();
        fixture.add_text(path, format!("const label='A';{body}"));
        if duplicate {
            fixture.add_text(".vite/build/other.js", body);
        }
        let archive = asar_core::parse_asar_bytes(fixture.build_bytes().unwrap().0).unwrap();
        let mut spec = asar_core::AsarPatchSpec::for_archive(&archive);
        spec.replace(path, staged.as_bytes().to_vec());
        let mut edited = vec![path.to_string()];
        let mut stats = Default::default();
        let mut diagnostics = Vec::new();
        apply(
            &archive,
            false,
            &words,
            &BTreeMap::new(),
            &mut JsonCatalogTarget {
                spec: &mut spec,
                stats: &mut stats,
                patched_entries: &mut edited,
                diagnostics: &mut diagnostics,
                sink: &asar_core::memory_replacement,
            },
        )
        .unwrap();
        let updated = String::from_utf8(spec.replacements[path].read_bytes().unwrap()).unwrap();
        assert_eq!(edited, vec![path]);
        assert_eq!(spec.replacements.len(), 1);
        if duplicate {
            assert_eq!(updated, staged);
            assert!(diagnostics.iter().any(|v| v == "reviewed:0:ambiguous"));
        } else {
            assert!(updated.contains("文件访问请求") && updated.contains("已改写且长度不同"));
            assert_eq!(updated.matches(DISPLAY).count(), 1);
            assert!(diagnostics.is_empty());
        }
    }
}

#[test]
fn reviewed_groups_can_be_applied_in_either_order_without_duplicate_sentinels() {
    let path = ".vite/build/shared-labels.js";
    let stock = r#"show({title:"File Access Request",message:format(name)});const gates={}, messages={"secret:1kqsptd":"Reconnect"};function gatedMessagesFor(){return messages;}"#;
    for first_display in [true, false] {
        let mut fixture = asar_core::fixture::AsarFixtureBuilder::new();
        fixture.add_text(path, stock);
        let archive = asar_core::parse_asar_bytes(fixture.build_bytes().unwrap().0).unwrap();
        let mut spec = asar_core::AsarPatchSpec::for_archive(&archive);
        let words = BTreeMap::from([("File Access Request".to_owned(), "文件访问请求".to_owned())]);
        let catalog = BTreeMap::from([("secret:1kqsptd".to_owned(), "重新连接".to_owned())]);
        let empty = BTreeMap::new();
        let mut final_source = String::new();
        for pass in 0..3 {
            let mut diagnostics = Vec::new();
            apply(
                &archive,
                false,
                if pass > 0 || first_display {
                    &words
                } else {
                    &empty
                },
                if pass > 0 || !first_display {
                    &catalog
                } else {
                    &empty
                },
                &mut JsonCatalogTarget {
                    spec: &mut spec,
                    stats: &mut Default::default(),
                    patched_entries: &mut Vec::new(),
                    diagnostics: &mut diagnostics,
                    sink: &asar_core::memory_replacement,
                },
            )
            .unwrap();
            assert!(diagnostics.is_empty());
            let source = current(&archive, &spec, path).unwrap();
            assert_eq!(
                source.matches(DISPLAY).count(),
                usize::from(pass > 0 || first_display)
            );
            assert_eq!(
                source.matches(GATED).count(),
                usize::from(pass > 0 || !first_display)
            );
            if pass > 0 {
                assert!(source.contains("文件访问请求") && source.contains("重新连接"));
            }
            if pass == 2 {
                assert_eq!(source, final_source);
            }
            final_source = source;
        }
    }
}
