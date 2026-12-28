//! Integrity metadata is tied to the final projected script bytes. Never
//! rewrite unrelated markup, external scripts, or response-header policies.
use super::*;
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::digest::{digest, SHA256, SHA384, SHA512};
use std::ops::Range;
use url::Url;

fn locked() -> WorkbenchError {
    WorkbenchError::precondition("受改脚本的完整性由外部策略锁定或无法安全重算，已停止修改。")
}

pub(super) struct Script {
    path: Option<String>,
    hashes: Vec<(String, String)>,
}

impl Script {
    pub(super) fn new(path: &str, before: &[u8], after: &[u8]) -> Self {
        let hashes = [
            ("sha256", &SHA256),
            ("sha384", &SHA384),
            ("sha512", &SHA512),
        ]
        .into_iter()
        .map(|(name, algorithm)| {
            let hash = |data: &[u8]| format!("{name}-{}", STANDARD.encode(digest(algorithm, data)));
            (hash(before), hash(after))
        })
        .collect();
        Self {
            path: Some(path.into()),
            hashes,
        }
    }

    fn references(&self, token: &str) -> bool {
        let Some((name, value)) = token.split_once('-') else {
            return false;
        };
        if name.len() != 6 || value.len() > 90 {
            return false;
        }
        let canonical = format!(
            "{}-{}",
            name.to_ascii_lowercase(),
            value.replace('-', "+").replace('_', "/")
        );
        self.hashes
            .iter()
            .any(|(old, _)| old.trim_end_matches('=') == canonical.trim_end_matches('='))
    }

    fn update(&self, raw: &str) -> Result<String, WorkbenchError> {
        if raw.trim().is_empty() {
            return Err(locked());
        }
        let mut out = String::new();
        for part in raw.split_inclusive(char::is_whitespace) {
            let hash = part.trim_end();
            if !hash.is_empty() {
                let canonical = hash
                    .split_once('-')
                    .map(|(name, value)| {
                        format!("{name}-{}", value.replace('-', "+").replace('_', "/"))
                    })
                    .ok_or_else(locked)?;
                let (_, replacement) = self
                    .hashes
                    .iter()
                    .find(|(old, _)| old.trim_end_matches('=') == canonical.trim_end_matches('='))
                    .ok_or_else(locked)?;
                out.push_str(replacement);
            }
            out.push_str(&part[hash.len()..]);
        }
        Ok(out)
    }
}

struct Tag<'a> {
    name: &'a str,
    attributes: Vec<(&'a str, Range<usize>)>,
    body: Range<usize>,
}
impl Tag<'_> {
    fn value(&self, key: &str) -> Option<Range<usize>> {
        self.attributes
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.clone())
    }
}

// Track source ranges rather than reserializing HTML. Skip comments and raw
// text elements, including strings that look like markup inside a script.
fn tags(html: &str) -> Vec<Tag<'_>> {
    let b = html.as_bytes();
    let mut i = 0;
    let mut tags = vec![];
    let skip_space = |i: &mut usize| {
        while b.get(*i).is_some_and(u8::is_ascii_whitespace) {
            *i += 1;
        }
    };
    while let Some(offset) = html[i..].find('<') {
        i += offset + 1;
        if html[i..].starts_with("!--") {
            i += html[i..].find("-->").map_or(b.len() - i, |n| n + 3);
            continue;
        }
        if !b.get(i).is_some_and(u8::is_ascii_alphabetic) {
            continue;
        }
        let start = i;
        while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'>' | b'/') {
            i += 1;
        }
        let name = &html[start..i];
        let mut attributes = vec![];
        loop {
            skip_space(&mut i);
            if i == b.len() {
                break;
            }
            if b[i] == b'>' {
                i += 1;
                break;
            }
            if matches!(b[i], b'/' | b'=') {
                i += 1;
                continue;
            }
            let start = i;
            while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'=' | b'>' | b'/')
            {
                i += 1;
            }
            let attr = &html[start..i];
            skip_space(&mut i);
            if b.get(i) != Some(&b'=') {
                attributes.push((attr, i..i));
                continue;
            }
            i += 1;
            skip_space(&mut i);
            let quote = b.get(i).copied().filter(|v| matches!(*v, b'"' | b'\''));
            if quote.is_some() {
                i += 1;
            }
            let start = i;
            while i < b.len()
                && quote.map_or(!b[i].is_ascii_whitespace() && b[i] != b'>', |q| q != b[i])
            {
                i += 1;
            }
            attributes.push((attr, start..i));
            if quote.is_some() && i < b.len() {
                i += 1;
            }
        }
        let body_start = i;
        if ["script", "style", "textarea", "title"]
            .iter()
            .any(|n| name.eq_ignore_ascii_case(n))
        {
            let closing = format!("</{name}");
            i += b[i..]
                .windows(closing.len())
                .position(|w| w.eq_ignore_ascii_case(closing.as_bytes()))
                .unwrap_or(b.len() - i);
        }
        tags.push(Tag {
            name,
            attributes,
            body: body_start..i,
        });
    }
    tags
}

fn attribute_value(raw: &str) -> String {
    let mut rest = raw;
    let mut out = String::with_capacity(raw.len());
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        rest = after;
        let Some(index) = after.as_bytes().iter().take(13).position(|v| *v == b';') else {
            out.push('&');
            continue;
        };
        let (name, suffix) = (&after[..index], &after[index + 1..]);
        let value = match name {
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "sol" => Some('/'),
            "period" => Some('.'),
            "colon" => Some(':'),
            "num" => Some('#'),
            _ => name
                .strip_prefix('#')
                .and_then(|num| {
                    if let Some(hex) = num.strip_prefix(['x', 'X']) {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        num.parse().ok()
                    }
                })
                .and_then(char::from_u32),
        };
        if let Some(c) = value {
            out.push(c);
            rest = suffix;
        } else {
            out.push('&');
        }
    }
    out.push_str(rest);
    out
}

pub(super) fn is_html(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm"))
}

fn inline_scripts(page: &str) -> Vec<(bool, &str)> {
    tags(page)
        .into_iter()
        .filter_map(|tag| {
            if !tag.name.eq_ignore_ascii_case("script") || tag.value("src").is_some() {
                return None;
            }
            let raw = tag
                .value("type")
                .map(|r| attribute_value(&page[r]))
                .unwrap_or_default();
            let kind = raw.split(';').next()?.trim().to_ascii_lowercase();
            let module = match kind.as_str() {
                "module" => true,
                ""
                | "text/javascript"
                | "application/javascript"
                | "text/ecmascript"
                | "application/ecmascript"
                | "application/x-javascript"
                | "text/jscript" => false,
                _ => return None,
            };
            Some((module, &page[tag.body]))
        })
        .collect()
}

/// A data block is not JavaScript. Compare individual executable bodies so
/// an unrelated signed block on the same page does not veto a translation.
pub(super) fn check_inline(
    before: Option<&[u8]>,
    after: &[u8],
    scripts: &mut Vec<Script>,
) -> Result<(), WorkbenchError> {
    let utf8 = |bytes| std::str::from_utf8(bytes).map_err(|_| locked());
    let old = inline_scripts(utf8(before.unwrap_or_default())?);
    let new = inline_scripts(utf8(after)?);
    for index in 0..old.len().max(new.len()) {
        let prior = old.get(index).copied();
        let next = new.get(index).copied();
        if prior == next {
            continue;
        }
        if let Some((module, body)) = next {
            let loader = if module {
                "inline.mjs"
            } else {
                "inline.classic"
            };
            if !i18n_pack::js_patch::validate_archive_script(
                loader,
                None,
                prior
                    .filter(|(esm, _)| *esm == module)
                    .map(|(_, text)| text),
                body,
            ) {
                return Err(WorkbenchError::precondition(
                    "受改 HTML 内联脚本未通过原模块制式复验，已停止修改。",
                ));
            }
        }
        if let Some((_, old_body)) = prior {
            let body = next.map_or("", |(_, text)| text);
            // HTML normalizes newlines before the browser performs CSP checks.
            let normalized = old_body.replace("\r\n", "\n").replace('\r', "\n");
            let mut script = Script::new("", old_body.as_bytes(), body.as_bytes());
            script.path = None;
            if normalized != old_body {
                script
                    .hashes
                    .extend(Script::new("", normalized.as_bytes(), body.as_bytes()).hashes);
            }
            scripts.push(script);
        }
    }
    Ok(())
}

fn csp_matches(text: &str, scripts: &[&Script]) -> bool {
    if !text.contains(['\'', '&'])
        || !["256-", "384-", "512-"]
            .iter()
            .any(|pattern| text.contains(pattern))
    {
        return false;
    }
    if !text
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '-')
        .any(|word| {
            ["script-src", "script-src-elem", "default-src"]
                .iter()
                .any(|key| word.eq_ignore_ascii_case(key))
        })
    {
        return false;
    }
    let policy = attribute_value(text);
    policy
        .split('\'')
        .any(|token| scripts.iter().any(|script| script.references(token)))
}

fn local_path(url: &Url) -> Option<String> {
    let raw = match (url.scheme(), url.host_str()) {
        ("https", Some("archive.invalid")) | ("app", Some("-")) => url.path().strip_prefix('/')?,
        ("file", None) => url.path().rsplit_once(".asar/")?.1,
        _ => return None,
    };
    url::form_urlencoded::parse(
        format!("path={}", raw.replace('+', "%2B").replace('&', "%26")).as_bytes(),
    )
    .next()
    .map(|(_, s)| s.into_owned())
}
fn patch_html(
    path: &str,
    html: &str,
    scripts: &[Script],
    policies: &[&Script],
) -> Result<Option<Vec<u8>>, WorkbenchError> {
    let tags = tags(html);
    for tag in tags.iter().filter(|t| t.name.eq_ignore_ascii_case("meta")) {
        if tag.value("http-equiv").is_some_and(|r| {
            html[r]
                .trim()
                .eq_ignore_ascii_case("content-security-policy")
        }) && tag
            .value("content")
            .is_some_and(|r| csp_matches(&html[r], policies))
        {
            return Err(locked());
        }
    }
    if !tags.iter().any(|tag| tag.value("integrity").is_some()) {
        return Ok(None);
    }
    let mut base = Url::parse("https://archive.invalid/").map_err(|_| locked())?;
    base.set_path(path);
    if let Some(range) = tags
        .iter()
        .filter(|t| t.name.eq_ignore_ascii_case("base"))
        .find_map(|t| t.value("href"))
    {
        // A malformed base URL is ignored by the browser.
        if let Ok(resolved) = base.join(&attribute_value(&html[range])) {
            base = resolved;
        }
    }
    let mut edits = vec![];
    for tag in tags {
        let key = if tag.name.eq_ignore_ascii_case("script") {
            "src"
        } else if tag.name.eq_ignore_ascii_case("link") {
            "href"
        } else {
            continue;
        };
        let (Some(attr), Some(range)) = (tag.value(key), tag.value("integrity")) else {
            continue;
        };
        let raw = attribute_value(&html[attr]);
        let path = base.join(raw.trim()).ok().and_then(|u| local_path(&u));
        let Some(script) = path
            .as_ref()
            .and_then(|p| scripts.iter().find(|s| s.path.as_ref() == Some(p)))
        else {
            // Unknown mounts may still refer to a changed local bundle.
            // The old digest is evidence of a binding, not permission to
            // rewrite a tag whose physical source cannot be established.
            if attribute_value(&html[range])
                .split_ascii_whitespace()
                .any(|token| {
                    policies
                        .iter()
                        .any(|s| s.path.is_some() && s.references(token))
                })
            {
                return Err(locked());
            }
            continue;
        };
        if tag
            .attributes
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("integrity") || k.eq_ignore_ascii_case(key))
            .count()
            != 2
        {
            return Err(locked());
        }
        edits.push((
            range.clone(),
            script.update(&attribute_value(&html[range]))?,
        ));
    }
    if edits.is_empty() {
        return Ok(None);
    }
    let mut updated = html.to_owned();
    for (range, value) in edits.into_iter().rev() {
        updated.replace_range(range, &value);
    }
    Ok(Some(updated.into_bytes()))
}

pub(super) fn bind(
    view: &ParsedAsar,
    spec: &mut AsarPatchSpec,
    scripts: &[Script],
    sibling: &[Script],
) -> Result<(), WorkbenchError> {
    if scripts.is_empty() && sibling.is_empty() {
        return Ok(());
    }
    let policies = scripts.iter().chain(sibling).collect::<Vec<_>>();
    for entry in view
        .entries()
        .iter()
        .filter(|e| !e.unpacked && !e.is_symlink && e.offset.is_some())
    {
        let path = &entry.relative_path;
        let is_html = is_html(path);
        if !is_html
            && !is_script(path)
            && !path.ends_with(".json")
            && !path.ends_with("headers")
            && !path.ends_with(".conf")
            && !path.ends_with(".csp")
        {
            continue;
        }
        let data = view.read_entry_bytes(path)?;
        let text = String::from_utf8_lossy(&data);
        if is_html {
            if let Some(bytes) = patch_html(path, &text, scripts, &policies)? {
                if matches!(text, std::borrow::Cow::Owned(_)) {
                    return Err(locked());
                }
                spec.replace(path, bytes);
            }
        } else if csp_matches(&text, &policies) {
            return Err(locked());
        }
    }
    Ok(())
}
