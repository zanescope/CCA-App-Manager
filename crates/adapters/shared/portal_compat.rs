//! Shared, read-only checks for the desktop adapters' embedded plugins.
// SPDX-License-Identifier: AGPL-3.0-only

use oxc_allocator::Allocator;
use oxc_parser::{config::TokensParserConfig, Parser, ParserReturn};
use oxc_span::SourceType;

/// A successful probe only describes the archive. The caller still has to
/// verify the installation, executable, policy and live hashes before writing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PluginProbe {
    pub installed: bool,
    pub outdated: bool,
}

pub(super) fn embedded(parsed: &asar_core::ParsedAsar, path: &str) -> bool {
    parsed
        .entry(path)
        .is_some_and(|entry| entry.offset.is_some() && !entry.unpacked && !entry.is_symlink)
}

// Use parser tokens so comments and string contents cannot masquerade as
// executable anchors. Never plan a write from a recovered parse.
pub(super) fn parsed_js<'a>(arena: &'a Allocator, source: &'a str) -> Option<ParserReturn<'a>> {
    let parsed = Parser::new(arena, source, SourceType::unambiguous())
        .with_config(TokensParserConfig)
        .parse();
    (!parsed.fatal_error && parsed.diagnostics.is_empty()).then_some(parsed)
}

/// Match executable tokens across formatting changes. Do not count text in a
/// comment, string, template literal or another identifier as a host feature.
pub(super) fn has_tokens(tokens: &[oxc_parser::Token], source: &str, expected: &[&str]) -> bool {
    tokens.windows(expected.len()).any(|window| {
        window
            .iter()
            .map(|t| t.span().source_text(source))
            .eq(expected.iter().copied())
    })
}

/// Some builds export a bundled CommonJS preload instead of exposing the
/// bridge directly. Require the bridge only when it identifies the renderer.
pub(super) fn valid_preload(source: &str, require_bridge: bool) -> bool {
    let arena = Allocator::default();
    let Some(js) = parsed_js(&arena, source) else {
        return false;
    };
    if !require_bridge {
        return !js.program.body.is_empty();
    }
    has_tokens(&js.tokens, source, &[".", "exposeInMainWorld", "("])
        && i18n_pack::js_patch::calls_module_export(
            &js.program,
            &["electron", "electron/renderer"],
            "contextBridge",
            "exposeInMainWorld",
        )
}

pub(super) fn unique<T>(mut matches: impl Iterator<Item = T>) -> Option<T> {
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

/// Main-process hooks use the CommonJS wrapper. Do not infer its presence
/// from the spelling of a call to require in a module.
pub(super) fn commonjs_host(archive: &asar_core::ParsedAsar, path: &str, source: &str) -> bool {
    if path.ends_with(".cjs") {
        return true;
    }
    if !path.ends_with(".js") {
        return false;
    }
    let mut dir = path;
    loop {
        let parent = dir.rsplit_once('/').map(|(dir, _)| dir);
        let manifest = parent.map_or_else(
            || "package.json".to_owned(),
            |dir| format!("{dir}/package.json"),
        );
        if let Some(entry) = archive.entry(&manifest) {
            if !embedded(archive, &manifest) || entry.size > 2 * 1024 * 1024 {
                return false;
            }
            let Ok(bytes) = archive.read_entry_bytes(&manifest) else {
                return false;
            };
            let Ok(package) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
                return false;
            };
            match package["type"].as_str() {
                Some("module") => return false,
                Some("commonjs") => return true,
                _ => break,
            }
        }
        let Some(parent) = parent else {
            break;
        };
        dir = parent;
    }
    if !source.contains("import") && !source.contains("export") {
        return true;
    }
    parsed_js(&Allocator::default(), source).is_some_and(|p| !p.program.source_type.is_module())
}
