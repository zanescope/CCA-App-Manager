//! Claude's bundles contain deeply nested prebundled expressions. Keep parser
//! recursion off the small Windows UI/IPC thread. A sink remains on its owner.
use crate::{ClaudeError, Result};
use asar_core::{AsarPayload, ParsedAsar, ReplacementSink};
use i18n_pack::js_patch::analysis_cache_task;
use oxc_allocator::Allocator;
use oxc_parser::{config::TokensParserConfig, Parser, ParserReturn};
use oxc_span::SourceType;
use std::sync::mpsc::{sync_channel, SyncSender};

pub(crate) fn script<'a>(arena: &'a Allocator, source: &'a str) -> Option<ParserReturn<'a>> {
    let js = Parser::new(arena, source, SourceType::unambiguous())
        .with_config(TokensParserConfig)
        .parse();
    (!js.fatal_error && js.diagnostics.is_empty()).then_some(js)
}

pub(crate) fn bytecode(archive: &ParsedAsar, path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(stem, _)| archive.entry(&format!("{stem}.jsc")).is_some())
        || archive.entry(&format!("{path}.jsc")).is_some()
}

pub(crate) fn preload_path(path: &str) -> bool {
    matches!(
        path,
        crate::CLAUDE_MAIN_VIEW_PRELOAD | ".vite/build/mainView.mjs" | ".vite/build/mainView.cjs"
    )
}

pub(crate) fn worker<T: Send>(action: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("claude-analysis".into())
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(scope, analysis_cache_task(action))
            .map_err(|e| ClaudeError::InvalidPack(format!("无法启动脚本分析线程: {e}")))?
            .join()
            .map_err(|_| ClaudeError::InvalidPack("脚本分析未能安全完成。".into()))?
    })
}

pub(crate) fn with_sink<T: Send>(
    sink: &ReplacementSink<'_>,
    action: impl FnOnce(&ReplacementSink<'_>) -> Result<T> + Send,
) -> Result<T> {
    std::thread::scope(|scope| {
        type Delivery = (Vec<u8>, SyncSender<asar_core::Result<AsarPayload>>);
        let (output, requests) = sync_channel::<Delivery>(0);
        let worker = std::thread::Builder::new()
            .name("claude-localization".into())
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(
                scope,
                analysis_cache_task(move || {
                    action(&|bytes| {
                        let (reply, result) = sync_channel(0);
                        let closed = || {
                            asar_core::AsarError::ValidationFailed("Claude 归档暂存已中断。".into())
                        };
                        output.send((bytes, reply)).map_err(|_| closed())?;
                        result.recv().map_err(|_| closed())?
                    })
                }),
            )
            .map_err(|e| ClaudeError::InvalidPack(format!("无法启动脚本分析线程: {e}")))?;
        for (bytes, reply) in requests {
            if reply.send(sink(bytes)).is_err() {
                break;
            }
        }
        worker
            .join()
            .map_err(|_| ClaudeError::InvalidPack("脚本分析未能安全完成。".into()))?
    })
}

/// Use the same module and binding resolution as the portal preflight.
/// Local variables and properties with the same spelling are not imports.
pub(crate) fn imported_bridge(tree: &ParserReturn<'_>) -> bool {
    i18n_pack::js_patch::calls_module_export(
        &tree.program,
        &["electron", "electron/renderer"],
        "contextBridge",
        "exposeInMainWorld",
    )
}

#[test]
fn electron_renderer_imports_match_the_bridge_binding_only() {
    let supports = |src: &str| {
        let arena = Allocator::default();
        imported_bridge(&script(&arena, src).unwrap())
    };
    for module in ["electron", "electron/renderer"] {
        assert!(supports(&format!(
            "import {{contextBridge as x}} from '{module}'; x.exposeInMainWorld('a', {{}});"
        )));
        assert!(supports(&format!(
            "import * as e from '{module}'; e.contextBridge.exposeInMainWorld('a', {{}});"
        )));
    }
    for src in [
        "import * as e from 'other';e.contextBridge.exposeInMainWorld('a',{});",
        "import * as e from 'electron/renderer';other.contextBridge.exposeInMainWorld('a',{});",
        "import {contextBridge as e} from 'electron';o.e.exposeInMainWorld('a',{});",
        "import * as e from 'electron';console.log('e.contextBridge.exposeInMainWorld(');",
    ] {
        assert!(!supports(src), "{src}");
    }
}
