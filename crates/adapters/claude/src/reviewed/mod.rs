//! Direct display literals in Claude Desktop 19.9903.1 whose enclosing
//! modules also expose structural values. Keep the generic graph conservative.
// SPDX-License-Identifier: AGPL-3.0-only
use super::{ClaudeError, JsonCatalogTarget, Result};
use asar_core::ParsedAsar;
use std::collections::BTreeMap;

const APP: &str = "85c7ed7770a4ccd6fe24ce6f4daffc78106717f267ad9fd986f5862fa4162201";
const ION: &str = "1677f0f5732ab8b874d5631f8e207e721f4c9b6ccc7e194fa963851dc42fb86a";
// A subsequent CCA operation can promote a previously localized 19.9903.1
// to the active backup. All 12 app and 17 ion modules in this pair were
// compared byte-for-byte with the original archives. Keep the whole-file gate.
const APP_CCA: &str = "a9cda915640555594a487a41ec711950c17102e1cf0800e617c729fbd49ecb09";
const ION_CCA: &str = "5760eb3c524f9b7aded6eb7d82561c45af7386e7f5f50af18f0ce4e68722f681";

// Offsets are UTF-8 byte positions at the opening quote of the exact English
// literal. Only these reviewed sites may bypass whole-module protection.
type Sites<'a> = BTreeMap<&'a str, Vec<(usize, &'a str)>>;

pub(super) struct VerifiedSites<'a> {
    archive: &'a ParsedAsar,
    secondary: bool,
    digest: String,
    sites: Sites<'static>,
}

fn verify(archive: &ParsedAsar, secondary: bool) -> Result<Option<VerifiedSites<'_>>> {
    let (accepted, raw) = if secondary {
        ([ION, ION_CCA], include_str!("ion.json"))
    } else {
        ([APP, APP_CCA], include_str!("app.json"))
    };
    let sites: Sites =
        serde_json::from_str(raw).map_err(|e| ClaudeError::InvalidPack(e.to_string()))?;
    if !sites.keys().all(|name| archive.entry(name).is_some()) {
        return Ok(None);
    }
    let digest = archive.archive_sha256()?;
    if !accepted.contains(&digest.as_str()) {
        return Ok(None);
    }
    Ok(Some(VerifiedSites {
        archive,
        secondary,
        digest,
        sites,
    }))
}

// The two whole-archive checks use independent handles. Never reuse an analysis
// cache key as an archive digest, even if every JS entry was a cache hit.
pub(super) fn verify_pair<'a>(
    primary: &'a ParsedAsar,
    secondary: Option<&'a ParsedAsar>,
) -> Result<(Option<VerifiedSites<'a>>, Option<VerifiedSites<'a>>)> {
    let Some(secondary) = secondary else {
        return Ok((verify(primary, false)?, None));
    };
    std::thread::scope(|scope| {
        let worker = std::thread::Builder::new().spawn_scoped(scope, || verify(secondary, true));
        let app = verify(primary, false)?;
        let ion = match worker {
            Ok(handle) => handle
                .join()
                .unwrap_or_else(|e| std::panic::resume_unwind(e)),
            Err(_) => verify(secondary, true),
        };
        Ok((app, ion?))
    })
}

pub(super) fn apply(
    verified: Option<VerifiedSites<'_>>,
    dictionary: &BTreeMap<String, String>,
    catalog: &BTreeMap<String, String>,
    target: &mut JsonCatalogTarget<'_>,
) -> Result<()> {
    let Some(VerifiedSites {
        archive,
        secondary,
        digest,
        sites,
    }) = verified
    else {
        return Ok(());
    };
    if !secondary {
        apply_gated_messages(archive, &digest, catalog, target)?;
    }
    for (name, labels) in sites {
        // Never apply original offsets to the result of another edit.
        if target.spec.replacements.contains_key(name) {
            continue;
        }
        let mut source = archive.read_entry_utf8(name)?;
        let mut changed = 0;
        for (offset, english) in labels.into_iter().rev() {
            let Some(value) = dictionary.get(english) else {
                continue;
            };
            let end = offset + english.len() + 2;
            if source.get(offset..end) != Some(format!("\"{english}\"").as_str()) {
                return Err(ClaudeError::InvalidPack(format!(
                    "Claude label {name}@{offset}"
                )));
            }
            if value != english && i18n_pack::message_compatible(english, value) {
                let encoded = serde_json::to_string(value)
                    .map_err(|e| ClaudeError::InvalidPack(e.to_string()))?;
                source.replace_range(offset..end, &encoded);
                changed += 1;
            }
        }
        if changed > 0 {
            target.spec.source_archive_sha256 = Some(digest.clone());
            target
                .spec
                .replace_output(name, source.into_bytes(), target.sink)?;
            target.patched_entries.push(name.into());
            target.stats.replaced_count += changed;
        }
    }
    Ok(())
}

// gatedMessagesFor serves a separate English fallback for locales without a
// specific chunk. Its short IDs are independent of the frontend's long IDs.
// Only touch reviewed UI values, never prompts, gates or the locale resolver.
fn apply_gated_messages(
    archive: &ParsedAsar,
    digest: &str,
    catalog: &BTreeMap<String, String>,
    target: &mut JsonCatalogTarget<'_>,
) -> Result<()> {
    const FILE: &str = ".vite/build/index.chunk-K_OoaTDe.js";
    let sites: Vec<(usize, &str, String)> = serde_json::from_str(include_str!("gated.json"))
        .map_err(|e| ClaudeError::InvalidPack(e.to_string()))?;
    if target.spec.replacements.contains_key(FILE) {
        return Ok(());
    }
    let mut source = archive.read_entry_utf8(FILE)?;
    let mut changed = 0;
    for (offset, key, english) in sites.into_iter().rev() {
        let Some(text) = catalog.get(key) else {
            continue;
        };
        if text == &english || !i18n_pack::message_compatible(&english, text) {
            continue;
        }
        // Match the original JS spelling, including its \\x and \\u escapes.
        let original = format!("\"{key}\":\"{english}\"");
        let invalid = || ClaudeError::InvalidPack(format!("Claude message {key}@{offset}"));
        let end = offset + original.len();
        if source.get(offset..end) != Some(original.as_str()) {
            return Err(invalid());
        }
        let start = end - english.len() - 2;
        let encoded = serde_json::to_string(text).map_err(|_| invalid())?;
        source.replace_range(start..end, &encoded);
        changed += 1;
    }
    if changed > 0 {
        target.spec.source_archive_sha256 = Some(digest.into());
        target
            .spec
            .replace_output(FILE, source.into_bytes(), target.sink)?;
        target.patched_entries.push(FILE.into());
        target.stats.replaced_count += changed;
    }
    Ok(())
}
