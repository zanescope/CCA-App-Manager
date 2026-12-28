//! Resolve the single desktop preload and its nearest package scope.
// SPDX-License-Identifier: AGPL-3.0-only
use asar_core::ParsedAsar;
use oxc_allocator::Allocator;
use oxc_parser::{config::TokensParserConfig, Parser};
use oxc_span::SourceType;

#[derive(Clone, Copy)]
pub(crate) struct Preload {
    pub path: &'static str,
    pub esm: bool,
}

impl Preload {
    pub fn resolve(app: &ParsedAsar) -> Option<Self> {
        let mut choices = [
            crate::account_portal::CODEX_SIDEBAR_PRELOAD_ENTRY,
            ".vite/build/preload.mjs",
            ".vite/build/preload.cjs",
        ]
        .into_iter()
        .filter(|path| app.entry(path).is_some());
        let path = choices.next()?;
        let entry = app.entry(path)?;
        if choices.next().is_some()
            || entry.is_symlink
            || entry.unpacked
            || entry.offset.is_none()
            || entry.size > 4 * 1024 * 1024
        {
            return None;
        }
        let mut esm = path.ends_with(".mjs");
        if path.ends_with(".js") {
            for scope in [
                ".vite/build/package.json",
                ".vite/package.json",
                "package.json",
            ] {
                let Some(entry) = app.entry(scope) else {
                    continue;
                };
                if entry.is_symlink || entry.unpacked || entry.size > 2 * 1024 * 1024 {
                    return None;
                }
                let value: serde_json::Value =
                    serde_json::from_slice(&app.read_entry_bytes(scope).ok()?).ok()?;
                esm = value.get("type").and_then(|v| v.as_str()) == Some("module");
                break;
            }
        }
        Some(Self { path, esm })
    }

    pub fn bridge(&self, source: &str) -> bool {
        let arena = Allocator::default();
        let js = Parser::new(
            &arena,
            source,
            if self.esm {
                SourceType::mjs()
            } else {
                SourceType::cjs()
            },
        )
        .with_config(TokensParserConfig)
        .parse();
        if js.fatal_error || !js.diagnostics.is_empty() {
            return false;
        }
        use oxc_ast::ast::{ImportDeclarationSpecifier, ModuleExportName, Statement};
        let mut aliases = vec!["contextBridge"];
        for statement in &js.program.body {
            let Statement::ImportDeclaration(import) = statement else {
                continue;
            };
            if !matches!(
                import.source.value.as_str(),
                Some("electron" | "electron/renderer")
            ) {
                continue;
            }
            if let Some(specifiers) = &import.specifiers {
                for specifier in specifiers {
                    let ImportDeclarationSpecifier::ImportSpecifier(named) = specifier else {
                        continue;
                    };
                    if matches!(&named.imported, ModuleExportName::IdentifierName(id) if id.name.as_str()=="contextBridge")
                    {
                        aliases.push(named.local.name.as_str());
                    }
                }
            }
        }
        ["electronBridge", "codexWindowType"]
            .iter()
            .all(|property| {
                js.tokens.windows(6).any(|words| {
                    let word = |i: usize| words[i].span().source_text(source);
                    aliases.contains(&word(0))
                        && word(1) == "."
                        && word(2) == "exposeInMainWorld"
                        && word(3) == "("
                        && word(4).trim_matches(['\'', '"']) == *property
                        && word(5) == ","
                })
            })
    }

    pub fn hook(&self, block: String, member: &str, alias: &str) -> String {
        if !self.esm {
            return block;
        }
        let import = format!("import {{ {member} as {alias} }} from \"electron\";\n");
        let body = block.replace(
            "require(\"electron\")",
            &format!("({{ {member}: {alias} }})"),
        );
        format!("{import}{body}")
    }
}
