//! Cross-route session continuity helpers for Claude Code (`~/.claude/projects/*.jsonl`)
//! and Claude Desktop Code Tab (`claude-code-sessions/<acct>/<org>/local_*.json`).
//!
//! - When switching between Official Anthropic OAuth (`1p`) and a third-party API gateway (`3p`),
//!   Anthropic Messages API rejects historical `thinking` / `redacted_thinking` blocks whose
//!   cryptographic `signature` was issued by a different upstream backend.
//! - Stripping those thinking blocks while keeping `uuid`, `parentUuid`, `text`, `tool_use`, and
//!   `tool_result` intact allows `--resume` and Claude Desktop Code sessions to continue cleanly
//!   across `Official ⇄ Gateway ⇄ Official` cycles.

use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
};

use serde_json::{json, Value};

const MAX_JSONL_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CODE_SESSION_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct ClaudeCodeSyncReport {
    pub synced_sessions: usize,
    pub sanitized_files: usize,
}

fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| fs_guard::metadata_is_link(&m))
}

fn is_uuid_dir(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    bytes.iter().enumerate().all(|(i, b)| match i {
        8 | 13 | 18 | 23 => *b == b'-',
        _ => b.is_ascii_hexdigit(),
    })
}

fn extract_local_session_uuid(file_name: &str) -> Option<&str> {
    let inner = file_name.strip_prefix("local_")?.strip_suffix(".json")?;
    (inner.len() >= 8 && inner.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')).then_some(inner)
}

fn is_thinking_block(block: &Value) -> bool {
    matches!(
        block.get("type").and_then(Value::as_str),
        Some("thinking" | "redacted_thinking")
    )
}

/// Strip cross-provider `thinking` / `redacted_thinking` blocks from a single Claude Code JSONL
/// transcript file atomically, preserving `uuid`/`parentUuid` chains and all non-thinking blocks.
/// Returns `Ok(true)` if the file was updated, `Ok(false)` if unchanged or safely skipped.
pub fn sanitize_claude_code_jsonl_file(path: &Path, tx: &str) -> io::Result<bool> {
    if is_link(path) {
        return Ok(false);
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_JSONL_BYTES {
        return Ok(false);
    }
    let raw = fs::read_to_string(path)?;
    if !raw.contains("\"thinking\"") && !raw.contains("\"redacted_thinking\"") {
        return Ok(false);
    }
    let had_trailing_newline = raw.ends_with('\n');
    let mut raw_lines: Vec<&str> = raw.split('\n').collect();
    if had_trailing_newline && raw_lines.last() == Some(&"") {
        raw_lines.pop();
    }

    let mut parsed: Vec<(&str, Option<Value>)> = Vec::with_capacity(raw_lines.len());
    let mut non_thinking_msg_ids: HashSet<String> = HashSet::new();

    for line in &raw_lines {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            parsed.push((*line, None));
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            // Fail closed: never rewrite a transcript containing an unparseable line.
            return Ok(false);
        };
        if let Some(msg) = val.get("message").and_then(Value::as_object) {
            if let (Some(id), Some(content)) = (
                msg.get("id").and_then(Value::as_str),
                msg.get("content").and_then(Value::as_array),
            ) {
                if content.iter().any(|b| !is_thinking_block(b)) {
                    non_thinking_msg_ids.insert(id.to_owned());
                }
            }
        }
        parsed.push((*line, Some(val)));
    }

    let mut changed = false;
    let mut out_lines: Vec<String> = Vec::with_capacity(parsed.len());

    for (orig, maybe_val) in parsed {
        let Some(mut val) = maybe_val else {
            out_lines.push(orig.to_owned());
            continue;
        };
        let has_thinking = val
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.iter().any(is_thinking_block));
        if !has_thinking {
            out_lines.push(orig.trim_end_matches('\r').to_owned());
            continue;
        }
        changed = true;
        let msg_id = val
            .get("message")
            .and_then(|m| m.get("id"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned();
        if let Some(content) = val
            .get_mut("message")
            .and_then(Value::as_object_mut)
            .and_then(|m| m.get_mut("content"))
            .and_then(Value::as_array_mut)
        {
            content.retain(|b| !is_thinking_block(b));
            if content.is_empty() && (msg_id.is_empty() || !non_thinking_msg_ids.contains(&msg_id))
            {
                content.push(json!({ "type": "text", "text": "…" }));
            }
        }
        let encoded = serde_json::to_string(&val)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        out_lines.push(encoded);
    }

    if !changed {
        return Ok(false);
    }

    let mut next_text = out_lines.join("\n");
    if had_trailing_newline {
        next_text.push('\n');
    }

    let tmp = tx_engine::tx_scoped_sibling_path(path, tx, "thinking.tmp");
    let _ = fs::remove_file(&tmp);
    tx_engine::write_synced_bytes(&tmp, next_text.as_bytes()).map_err(io::Error::other)?;
    // A session can receive an append while the transformed file is staged.
    if is_link(path) || !fs::read(path).is_ok_and(|bytes| bytes == raw.as_bytes()) {
        let _ = fs::remove_file(&tmp);
        return Ok(false);
    }
    #[cfg(unix)]
    {
        fs::rename(&tmp, path)?;
        let _ = tx_engine::sync_parent(path);
    }
    #[cfg(not(unix))]
    tx_engine::atomic_replace_file_with_tx_id(&tmp, path, tx).map_err(io::Error::other)?;
    Ok(true)
}

/// Sanitize cross-route `thinking` signatures across `<claude_home>/projects/**/*.jsonl`.
/// When `session_ids` is `Some`, only matching `<id>.jsonl` files are processed.
pub fn sanitize_claude_code_thinking_signatures(
    claude_home: &Path,
    session_ids: Option<&HashSet<String>>,
    tx: &str,
) -> io::Result<usize> {
    let projects_dir = claude_home.join("projects");
    if !projects_dir.exists() || is_link(&projects_dir) {
        return Ok(0);
    }
    let id_files: Option<HashSet<String>> = session_ids.map(|ids| {
        ids.iter()
            .map(|id| format!("{}.jsonl", id.trim()))
            .collect()
    });
    let mut updated = 0usize;
    let mut stack = vec![projects_dir];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if is_link(&path) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() && path.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                if let Some(filter) = &id_files {
                    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                        continue;
                    };
                    if !filter.contains(name) {
                        continue;
                    }
                }
                if sanitize_claude_code_jsonl_file(&path, tx).unwrap_or(false) {
                    updated += 1;
                }
            }
        }
    }
    Ok(updated)
}

fn find_active_code_session_bucket(root: &Path) -> Option<PathBuf> {
    let base = root.join("claude-code-sessions");
    if !base.exists() || is_link(&base) {
        return None;
    }
    let mut best: Option<(PathBuf, usize, std::time::SystemTime)> = None;
    for acct in fs::read_dir(&base).ok()?.flatten() {
        let acct_path = acct.path();
        if is_link(&acct_path) {
            continue;
        }
        let Some(acct_name) = acct.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if !acct_path.is_dir() || !is_uuid_dir(&acct_name) {
            continue;
        }
        for org in fs::read_dir(&acct_path).ok()?.flatten() {
            let org_path = org.path();
            if is_link(&org_path) {
                continue;
            }
            let Some(org_name) = org.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !org_path.is_dir() || !is_uuid_dir(&org_name) {
                continue;
            }
            let mut score = 0usize;
            let mut latest = std::time::UNIX_EPOCH;
            if let Ok(files) = fs::read_dir(&org_path) {
                for entry in files.flatten() {
                    let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                        continue;
                    };
                    let weight = if extract_local_session_uuid(&name).is_some() {
                        10
                    } else if name == "scheduled-tasks.json" {
                        1
                    } else {
                        0
                    };
                    if weight > 0 {
                        score += weight;
                        if let Ok(m) = entry.metadata().and_then(|m| m.modified()) {
                            if m > latest {
                                latest = m;
                            }
                        }
                    }
                }
            }
            let better = match &best {
                None => true,
                Some((_, best_score, best_time)) => {
                    score > *best_score || (score == *best_score && latest > *best_time)
                }
            };
            if better {
                best = Some((org_path, score, latest));
            }
        }
    }
    best.map(|(dir, _, _)| dir)
}

fn read_session_activity(path: &Path) -> Option<(String, Option<String>, u64)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if fs_guard::metadata_is_link(&meta) || !meta.is_file() || meta.len() > MAX_CODE_SESSION_BYTES {
        return None;
    }
    let val: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let session_id = val.get("sessionId")?.as_str()?.to_owned();
    if session_id.trim().is_empty() {
        return None;
    }
    let cli_id = val
        .get("cliSessionId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let activity = val
        .get("lastActivityAt")
        .and_then(Value::as_u64)
        .or_else(|| {
            meta.modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
        })
        .unwrap_or(0);
    Some((session_id, cli_id, activity))
}

/// Bidirectionally sync Claude Desktop Code Tab `local_*.json` session indexes between
/// `first_party_root` (`%APPDATA%\Claude`) and `third_party_root` (`%LOCALAPPDATA%\Claude-3p`),
/// and sanitize cross-route `thinking` signatures in `<claude_code_home>/projects/**/*.jsonl`.
pub fn sync_claude_desktop_code_sessions(
    first_party_root: &Path,
    third_party_root: &Path,
    claude_code_home: &Path,
    to_provider: bool,
    tx: &str,
) -> io::Result<ClaudeCodeSyncReport> {
    let (source_root, target_root) = if to_provider {
        (first_party_root, third_party_root)
    } else {
        (third_party_root, first_party_root)
    };
    let mut report = ClaudeCodeSyncReport::default();
    let mut cli_ids = HashSet::new();

    if let (Some(src_dir), Some(dst_dir)) = (
        find_active_code_session_bucket(source_root),
        find_active_code_session_bucket(target_root),
    ) {
        if src_dir != dst_dir {
            if let Ok(entries) = fs::read_dir(&src_dir) {
                for entry in entries.flatten() {
                    let src_path = entry.path();
                    if is_link(&src_path) {
                        continue;
                    }
                    let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                        continue;
                    };
                    let Some(uuid) = extract_local_session_uuid(&name) else {
                        continue;
                    };
                    if dst_dir.join(format!("deleted_{uuid}")).exists() {
                        continue;
                    }
                    let Some((src_id, cli_id, src_at)) = read_session_activity(&src_path) else {
                        continue;
                    };
                    if let Some(id) = cli_id {
                        cli_ids.insert(id);
                    }
                    let dst_path = dst_dir.join(&name);
                    if is_link(&dst_path) {
                        continue;
                    }
                    let should_copy = if dst_path.exists() {
                        match read_session_activity(&dst_path) {
                            Some((dst_id, _, dst_at)) => dst_id == src_id && src_at > dst_at,
                            None => false,
                        }
                    } else {
                        true
                    };
                    if should_copy {
                        let bytes = fs::read(&src_path)?;
                        let tmp = tx_engine::tx_scoped_sibling_path(&dst_path, tx, "code-sync.tmp");
                        let _ = fs::remove_file(&tmp);
                        tx_engine::write_synced_bytes(&tmp, &bytes).map_err(io::Error::other)?;
                        #[cfg(unix)]
                        {
                            fs::rename(&tmp, &dst_path)?;
                            let _ = tx_engine::sync_parent(&dst_path);
                        }
                        #[cfg(not(unix))]
                        tx_engine::atomic_replace_file_with_tx_id(&tmp, &dst_path, tx)
                            .map_err(io::Error::other)?;
                        report.synced_sessions += 1;
                    }
                }
            }
            if let Ok(entries) = fs::read_dir(&dst_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if let Some(name) = entry.file_name().to_str() {
                        if extract_local_session_uuid(name).is_some() {
                            if let Some((_, Some(id), _)) = read_session_activity(&path) {
                                cli_ids.insert(id);
                            }
                        }
                    }
                }
            }
        }
    }

    if !cli_ids.is_empty() {
        report.sanitized_files =
            sanitize_claude_code_thinking_signatures(claude_code_home, Some(&cli_ids), tx)?;
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_cross_route_thinking_blocks_preserving_uuid_chain_and_sibling_content() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("projects").join("demo");
        fs::create_dir_all(&proj).unwrap();
        let file = proj.join("sess-1.jsonl");
        let lines = [
            r#"{"type":"user","uuid":"u1","parentUuid":null,"message":{"role":"user","content":"hi"}}"#,
            r#"{"type":"assistant","uuid":"a1","parentUuid":"u1","message":{"id":"msg_1","role":"assistant","content":[{"type":"thinking","thinking":"secret chain","signature":"sig_abc"}]}}"#,
            r#"{"type":"assistant","uuid":"a2","parentUuid":"a1","message":{"id":"msg_1","role":"assistant","content":[{"type":"tool_use","id":"tu1","name":"Read","input":{}}]}}"#,
            r#"{"type":"assistant","uuid":"a3","parentUuid":"a2","message":{"id":"msg_orphan","role":"assistant","content":[{"type":"thinking","thinking":"solo","signature":"sig_xyz"}]}}"#,
            r#"{"type":"assistant","uuid":"a4","parentUuid":"a3","message":{"id":"msg_mixed","role":"assistant","content":[{"type":"redacted_thinking","data":"zzz"},{"type":"text","text":"final answer"}]}}"#,
        ]
        .join("\n")
            + "\n";
        fs::write(&file, &lines).unwrap();

        let count =
            sanitize_claude_code_thinking_signatures(tmp.path(), None, "tx-test-1").unwrap();
        assert_eq!(count, 1);

        let updated: Vec<Value> = fs::read_to_string(&file)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(updated.len(), 5);
        // Line 1 (u1) intact
        assert_eq!(updated[0]["uuid"], "u1");
        // Line 2 (a1): thinking stripped to empty array because msg_1 has sibling tool_use in a2
        assert_eq!(updated[1]["uuid"], "a1");
        assert_eq!(updated[1]["parentUuid"], "u1");
        assert_eq!(updated[1]["message"]["content"], json!([]));
        // Line 3 (a2): tool_use intact and still linked to parentUuid a1
        assert_eq!(updated[2]["parentUuid"], "a1");
        assert_eq!(updated[2]["message"]["content"][0]["type"], "tool_use");
        // Line 4 (a3): standalone orphan thinking gets placeholder text so API never rejects empty msg
        assert_eq!(updated[3]["message"]["content"][0]["type"], "text");
        // Line 5 (a4): redacted_thinking stripped, text preserved
        assert_eq!(
            updated[4]["message"]["content"].as_array().unwrap().len(),
            1
        );
        assert_eq!(updated[4]["message"]["content"][0]["text"], "final answer");

        // Second run is a clean no-op
        assert_eq!(
            sanitize_claude_code_thinking_signatures(tmp.path(), None, "tx-test-2").unwrap(),
            0
        );
    }

    #[test]
    fn desktop_code_sessions_sync_bidirectionally_and_respect_deleted_tombstones() {
        let tmp = tempfile::tempdir().unwrap();
        let root_1p = tmp.path().join("Claude");
        let root_3p = tmp.path().join("Claude-3p");
        let claude_home = tmp.path().join(".claude");
        let bucket_1p = root_1p
            .join("claude-code-sessions")
            .join("28d92e8d-e9e5-4b3c-8308-60d4b2c7543e")
            .join("5c421e41-35bf-4325-b272-06b3af2e311f");
        let bucket_3p = root_3p
            .join("claude-code-sessions")
            .join("67cbadd3-b302-439c-b48a-82a8e099993e")
            .join("00000000-0000-4000-8000-000000000001");
        fs::create_dir_all(&bucket_1p).unwrap();
        fs::create_dir_all(&bucket_3p).unwrap();
        fs::write(bucket_1p.join("scheduled-tasks.json"), "{}").unwrap();
        fs::write(bucket_3p.join("scheduled-tasks.json"), "{}").unwrap();

        let cli_id = "20715f21-3072-4a2f-a568-d0b68beccfda";
        let sess_1p = bucket_1p.join("local_11111111-1111-4111-8111-111111111111.json");
        fs::write(
            &sess_1p,
            json!({
                "sessionId": "local_11111111-1111-4111-8111-111111111111",
                "cliSessionId": cli_id,
                "lastActivityAt": 1000
            })
            .to_string(),
        )
        .unwrap();
        // Deleted tombstone in 3P should prevent resurrecting this session
        fs::write(
            bucket_1p.join("local_22222222-2222-4222-8222-222222222222.json"),
            json!({"sessionId":"local_22222222-2222-4222-8222-222222222222","lastActivityAt":1000})
                .to_string(),
        )
        .unwrap();
        fs::write(
            bucket_3p.join("deleted_22222222-2222-4222-8222-222222222222"),
            "1",
        )
        .unwrap();

        // Backing Claude Code JSONL with a signed thinking block
        let proj = claude_home.join("projects").join("demo");
        fs::create_dir_all(&proj).unwrap();
        let jsonl = proj.join(format!("{cli_id}.jsonl"));
        fs::write(
            &jsonl,
            concat!(
                r#"{"type":"assistant","uuid":"a1","message":{"id":"m1","content":[{"type":"thinking","thinking":"x","signature":"sig1"}]}}"#,
                "\n",
                r#"{"type":"assistant","uuid":"a2","parentUuid":"a1","message":{"id":"m1","content":[{"type":"text","text":"ok"}]}}"#,
                "\n"
            ),
        )
        .unwrap();

        // 1P -> 3P sync
        let r1 =
            sync_claude_desktop_code_sessions(&root_1p, &root_3p, &claude_home, true, "tx-sync-1")
                .unwrap();
        assert_eq!(r1.synced_sessions, 1);
        assert_eq!(r1.sanitized_files, 1);
        assert!(bucket_3p
            .join("local_11111111-1111-4111-8111-111111111111.json")
            .exists());
        assert!(!bucket_3p
            .join("local_22222222-2222-4222-8222-222222222222.json")
            .exists());

        // User continues in 3P (newer lastActivityAt) and creates a new 3P session
        fs::write(
            bucket_3p.join("local_11111111-1111-4111-8111-111111111111.json"),
            json!({
                "sessionId": "local_11111111-1111-4111-8111-111111111111",
                "cliSessionId": cli_id,
                "lastActivityAt": 2000
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            bucket_3p.join("local_33333333-3333-4333-8333-333333333333.json"),
            json!({
                "sessionId": "local_33333333-3333-4333-8333-333333333333",
                "lastActivityAt": 2500
            })
            .to_string(),
        )
        .unwrap();

        // 5h later: 3P -> 1P sync brings updated + new sessions back to 1P
        let r2 =
            sync_claude_desktop_code_sessions(&root_1p, &root_3p, &claude_home, false, "tx-sync-2")
                .unwrap();
        assert_eq!(r2.synced_sessions, 2);
        let back_val: Value = serde_json::from_slice(&fs::read(&sess_1p).unwrap()).unwrap();
        assert_eq!(back_val["lastActivityAt"], 2000);
        assert!(bucket_1p
            .join("local_33333333-3333-4333-8333-333333333333.json")
            .exists());
    }
}
