//! One final check of the *composed* writes, shared by the in-memory probe
//! and the transactional driver. Removing a patch by restoring exact stock
//! does not parse or rewrite any executable code.
use super::*;
use asar_core::{AsarOverlay, ParsedAsar};
mod integrity;

fn is_script(path: &str) -> bool {
    matches!(path.rsplit('.').next(), Some("js" | "mjs" | "cjs"))
}
fn package_module(stock: &ParsedAsar, path: &str) -> Result<Option<bool>, WorkbenchError> {
    if !path.ends_with(".js") {
        return Ok(None);
    }
    let mut dir = path;
    loop {
        let parent = dir.rsplit_once('/').map(|(p, _)| p);
        let package = parent.map_or_else(
            || "package.json".to_string(),
            |p| format!("{p}/package.json"),
        );
        if stock.entry(&package).is_some() {
            let value: serde_json::Value =
                serde_json::from_slice(&stock.read_entry_bytes(&package)?)
                    .map_err(|_| WorkbenchError::precondition("无法确定脚本的模块制式。"))?;
            return Ok(match value.get("type").and_then(|s| s.as_str()) {
                Some("module") => Some(true),
                Some("commonjs") => Some(false),
                _ => None,
            });
        }
        let Some(p) = parent else {
            return Ok(None);
        };
        dir = p;
    }
}

pub(crate) fn on_parser_stack<T: Send>(
    task: impl FnOnce() -> Result<T, WorkbenchError> + Send,
) -> Result<T, WorkbenchError> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("archive-analysis".into())
            .stack_size(64 * 1024 * 1024)
            .spawn_scoped(scope, task)?
            .join()
            .map_err(|_| WorkbenchError::precondition("归档分析未能完成，已停止修改。"))?
    })
}

pub(crate) fn checked_overlay(
    stock: ParsedAsar,
    spec: AsarPatchSpec,
) -> Result<AsarOverlay, WorkbenchError> {
    if spec.is_empty() {
        return Ok(AsarOverlay::new(stock).apply(spec)?);
    }
    on_parser_stack(move || {
        let mut scripts = Vec::new();
        for (path, payload) in spec.replacements.iter().chain(&spec.insertions) {
            if !is_script(path) {
                continue;
            }
            let invalid =
                || WorkbenchError::precondition("受改脚本未通过原模块制式语法复验，已停止修改。");
            let old = stock
                .entry(path)
                .map(|_| stock.read_entry_bytes(path))
                .transpose()?;
            let bytes = payload.read_bytes()?;
            if old.as_ref() == Some(&bytes) {
                continue;
            }
            let stem = path.rsplit_once('.').ok_or_else(invalid)?.0;
            if [format!("{stem}.jsc"), format!("{path}.jsc")]
                .iter()
                .any(|p| stock.entry(p).is_some())
            {
                return Err(WorkbenchError::precondition(
                    "受改入口存在同名编译字节码，已停止修改。",
                ));
            }
            let original = old
                .as_deref()
                .map(std::str::from_utf8)
                .transpose()
                .map_err(|_| invalid())?;
            let emitted = std::str::from_utf8(&bytes).map_err(|_| invalid())?;
            if !i18n_pack::js_patch::validate_archive_script(
                path,
                package_module(&stock, path)?,
                original,
                emitted,
            ) {
                return Err(invalid());
            }
            scripts.push(integrity::Script::new(
                path,
                old.as_deref().unwrap_or_default(),
                &bytes,
            ));
        }
        let projected = AsarOverlay::new(stock).apply(spec)?;
        let mut html = AsarPatchSpec::for_archive(projected.view());
        integrity::bind(projected.view(), &mut html, &scripts)?;
        Ok(projected.apply(html)?)
    })
}

// Only physical in-root executables contribute to the probe key. A pure
// archive target never gains an executable write slot through discovery.
pub(crate) fn check_host(target: &InstallTargetFiles) -> Result<(), WorkbenchError> {
    inspect_host(target, false).map(|_| ())
}
pub(crate) fn host_fingerprint(target: &InstallTargetFiles) -> Result<String, WorkbenchError> {
    inspect_host(target, true)
}
fn inspect_host(target: &InstallTargetFiles, fingerprint: bool) -> Result<String, WorkbenchError> {
    use electron_state::baseline;
    let invalid =
        || WorkbenchError::precondition("无法核验客户端完整性开关和归档摘要槽，已停止修改。");
    let root = std::fs::canonicalize(&target.install_root)?;
    let mut hosts = Vec::new();
    let mac = root
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("app"));
    let mut receipts = Vec::new();
    let mut add = |path: PathBuf| -> Result<(), WorkbenchError> {
        if path.try_exists()? {
            let canonical = std::fs::canonicalize(&path)?;
            if !canonical.starts_with(&root)
                || fs_guard::is_symlink_or_reparse(&path)?
                || !canonical.is_file()
            {
                return Err(invalid());
            }
            if !hosts.contains(&canonical) {
                hosts.push(canonical);
            }
        }
        Ok(())
    };
    if let Some(host) = &target.exe_path {
        add(host.clone())?;
    }
    if mac {
        if let Some(binary) = baseline::macos_framework_binary(&root)? {
            add(binary)?;
        }
        let plist = root.join("Contents/Info.plist");
        if plist.try_exists()? {
            if !std::fs::canonicalize(&plist)?.starts_with(&root)
                || fs_guard::is_symlink_or_reparse(&plist)?
            {
                return Err(invalid());
            }
            let bytes = std::fs::read(&plist)?;
            receipts.push(tx_engine::sha256_hex(&bytes));
            if let Ok(value) = plist::Value::from_reader(std::io::Cursor::new(bytes)) {
                if let Some(exe) = value
                    .as_dictionary()
                    .and_then(|d| d.get("CFBundleExecutable"))
                    .and_then(plist::Value::as_string)
                {
                    asar_core::parser::validate_entry_name(exe)?;
                    add(root.join("Contents/MacOS").join(exe))?;
                }
            }
        }
    } else if target.exe_path.is_none() {
        let candidates: &[&str] = match target.app.as_str() {
            "antigravity" => &["Antigravity.exe", "antigravity", "Antigravity"],
            "claude" => &["Claude.exe", "claude-desktop", "claude", "Claude"],
            "codex" => &["Codex.exe", "Codex", "codex"],
            _ => &[],
        };
        for name in candidates {
            add(root.join(name))?;
            if let Some(parent) = target.primary_asar.parent().and_then(Path::parent) {
                add(parent.join(name))?;
            }
        }
    }
    let mut enforced = false;
    for path in &hosts {
        let mut file = std::fs::File::open(path)?;
        enforced |=
            binary_inspect::embedded_integrity(&mut file).map_err(|_| invalid())? == Some(true);
        if fingerprint {
            receipts.push(tx_engine::file_sha256_hex(path)?);
        }
    }
    if enforced {
        let headers = std::iter::once(("primary_asar", &target.primary_asar))
            .chain(target.secondary_asar.iter().map(|p| ("secondary_asar", p)));
        if mac {
            let plist = std::fs::read(root.join("Contents/Info.plist"))?;
            asar_core::integrity::plist_integrity_entries(&plist)?.ok_or_else(invalid)?;
            let mut hashes = std::collections::BTreeMap::new();
            for (role, archive) in headers {
                hashes.insert(
                    role.to_owned(),
                    asar_core::open_header(archive)?.header_sha256(),
                );
            }
            baseline::verify_macos_bundle_headers(target, &hashes)?;
        } else {
            let exe = target
                .exe_path
                .as_deref()
                .filter(|_| target.app != "antigravity")
                .ok_or_else(invalid)?;
            for (_, archive) in headers {
                let name = archive
                    .file_name()
                    .and_then(|n| n.to_str())
                    .ok_or_else(invalid)?;
                let hash = asar_core::integrity::read_embedded_asar_hash_file(exe, name)
                    .map_err(|_| invalid())?;
                if !hash.eq_ignore_ascii_case(&asar_core::open_header(archive)?.header_sha256()) {
                    return Err(invalid());
                }
            }
        }
    }
    Ok(tx_engine::sha256_hex(receipts.join(":").as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use asar_core::{fixture::AsarFixtureBuilder, parse_asar_bytes};
    use base64::{engine::general_purpose::STANDARD, Engine};

    fn project(
        html: &str,
        policy: &str,
        script: &str,
        replacement: &str,
        bytecode: &str,
    ) -> Result<AsarOverlay, WorkbenchError> {
        let mut b = AsarFixtureBuilder::new();
        b.with_package_version("demo", "176.501.0")
            .add_file("ui/index.html", html.as_bytes().to_vec())
            .add_file("server.cjs", policy.as_bytes().to_vec())
            .add_file(script, b"let online=0;".to_vec())
            .add_file(bytecode, b"bytecode".to_vec());
        let stock = parse_asar_bytes(b.build_bytes()?.0)?;
        let mut spec = AsarPatchSpec::for_archive(&stock);
        spec.replace(script, replacement.as_bytes().to_vec());
        checked_overlay(stock, spec)
    }
    #[test]
    fn local_sri_is_recomputed_only_for_the_projected_bytes_and_csp_stays_locked() {
        let hash = |data: &[u8]| {
            format!(
                "sha384-{}",
                STANDARD.encode(ring::digest::digest(&ring::digest::SHA384, data))
            )
        };
        let a = hash(b"let online=0;");
        let b = hash(b"let online=1;");
        let html = format!(
            r#"<!-- <script integrity="bad" src="/main.js"> -->
            <script src="https://example.invalid/library.js" integrity="unrelated"></script>
            <script integrity="bad" src="other.js"></script>
            <ScRiPt title="a>b" SRC='../main.js?t=2#x' INTEGRITY="{a}"></script>"#
        );
        let apply = |html: &str, headers: &str| {
            project(html, headers, "main.js", "let online=1;", "other.jsc")
        };
        let result = apply(&html, "").unwrap();
        assert_eq!(
            result.view().read_entry_utf8("ui/index.html").unwrap(),
            html.replace(&a, &b)
        );
        assert!(apply(&html.replace(&a, "sha384-invalid"), "").is_err());
        assert!(apply(
            &html,
            &format!("headers('Content-Security-Policy',\"script-src '{a}'\");")
        )
        .is_err());
        assert!(apply(
            &html,
            "headers('Content-Security-Policy',\"script-src 'sha384-unrelated'\");"
        )
        .is_ok());
    }
    #[test]
    fn normalized_local_urls_and_unpadded_csp_hashes_stay_bound_to_the_target() {
        let hash = |data: &[u8]| {
            format!(
                "sha256-{}",
                STANDARD.encode(ring::digest::digest(&ring::digest::SHA256, data))
            )
        };
        let old = hash(b"let online=0;");
        let after = hash(b"let online=1;");
        assert!(project("<base href='http://['><script src='https://example.invalid/remote.js' integrity='thirdparty'></script>","","main.js","let online=1;","optional.jsc").is_ok());
        for url in [
            "app://-/main.js",
            "../ma%69n.js",
            "file:///bundle/resources/app.asar/main.js",
            "../&#109;ain.js",
        ] {
            let html = format!(r#"<script src="{url}" integrity="{old}"></script>"#);
            let updated = project(&html, "", "main.js", "let online=1;", "optional.jsc").unwrap();
            assert_eq!(
                updated.view().read_entry_utf8("ui/index.html").unwrap(),
                html.replace(&old, &after)
            );
            assert!(project(
                &html,
                &format!("headers(\"SCRIPT-SRC '{}' \");", old.trim_end_matches('=')),
                "main.js",
                "let online=1;",
                "optional.jsc"
            )
            .is_err());
        }
    }

    #[test]
    fn core_bytecode_is_targeted_and_loader_kind_cannot_be_relaxed() {
        let test = |js: &str, text: &str, bytecode: &str| project("", "", js, text, bytecode);
        assert!(test("launcher.js", "require('./index.pre.js');", "index.pre.jsc").is_ok());
        assert!(test("launcher.js", "let x=0;", "launcher.jsc").is_err());
        assert!(test("main.js", "let x=0;", "main.js.jsc").is_err());
        assert!(test(
            "preload.mjs",
            "import {createRequire} from 'node:module';createRequire(import.meta.url);",
            "old.jsc"
        )
        .is_ok());
        assert!(test("preload.cjs", "import x from 'x';", "old.jsc").is_err());
        assert!(test("preload.js", "let broken = ;", "old.jsc").is_err());
        assert!(test("main.js", "let online=0;", "main.jsc").is_ok());
    }
}
