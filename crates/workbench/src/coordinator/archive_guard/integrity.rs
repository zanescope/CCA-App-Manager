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
    path: String,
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
            path: path.into(),
            hashes,
        }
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
        tags.push(Tag { name, attributes });
    }
    tags
}

fn attribute_value(raw: &str) -> String {
    let mut rest = raw;
    let mut out = String::with_capacity(raw.len());
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        rest = after;
        let Some((name, suffix)) = after.split_once(';').filter(|(s, _)| s.len() <= 12) else {
            out.push('&');
            continue;
        };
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

fn csp_matches(text: &str, scripts: &[Script]) -> bool {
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
    policy.split('\'').any(|token| {
        let Some((algorithm, data)) = token.split_once('-') else {
            return false;
        };
        if algorithm.len() != 6 || data.len() > 90 {
            return false;
        }
        let hash = format!(
            "{}-{}",
            algorithm.to_ascii_lowercase(),
            data.replace('-', "+").replace('_', "/")
        );
        scripts
            .iter()
            .flat_map(|s| s.hashes.iter())
            .any(|(old, _)| old.trim_end_matches('=') == hash.trim_end_matches('='))
    })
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
) -> Result<Option<Vec<u8>>, WorkbenchError> {
    let tags = tags(html);
    for tag in tags.iter().filter(|t| t.name.eq_ignore_ascii_case("meta")) {
        if tag.value("http-equiv").is_some_and(|r| {
            html[r]
                .trim()
                .eq_ignore_ascii_case("content-security-policy")
        }) && tag
            .value("content")
            .is_some_and(|r| csp_matches(&html[r], scripts))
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
        let Some(script) = scripts.iter().find(|s| Some(&s.path) == path.as_ref()) else {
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
) -> Result<(), WorkbenchError> {
    if scripts.is_empty() {
        return Ok(());
    }
    for entry in view
        .entries()
        .iter()
        .filter(|e| !e.unpacked && !e.is_symlink && e.offset.is_some())
    {
        let path = &entry.relative_path;
        let is_html = path.rsplit_once('.').is_some_and(|(_, ext)| {
            ext.eq_ignore_ascii_case("html") || ext.eq_ignore_ascii_case("htm")
        });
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
            if let Some(bytes) = patch_html(path, &text, scripts)? {
                if matches!(text, std::borrow::Cow::Owned(_)) {
                    return Err(locked());
                }
                spec.replace(path, bytes);
            }
        } else if csp_matches(&text, scripts) {
            return Err(locked());
        }
    }
    Ok(())
}
