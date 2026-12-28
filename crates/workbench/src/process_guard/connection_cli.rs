//! Some npm installations run the client under node or bun. Query only for fixed
//! package entry points. Neither client prompts nor process command lines leave the OS query.
use super::{process_list_capture_config, ActiveProcessInfo, Command, Stdio};
use tx_engine::run_command_captured;

fn script_pattern(entry: &str) -> String {
    // POSIX ERE and .NET both accept literal space/tab character classes.
    let ws = "[ \t]";
    let start = r#"^("[^"]*[/\\]|[^" 	]*[/\\]|"?)(node|bun)(\.exe)?"?"#;
    let options = r#"(-[^ 	]+[ 	]+)*"#;
    let prefix = r#"("[^"]*[/\\]|[^" 	]*[/\\]|"?)"#;
    format!(r#"{start}{ws}+{options}{prefix}{entry}"?({ws}|$)"#)
}

const SCRIPTS: [(&str, &str); 2] = [
    ("claude", r"@anthropic-ai[/\\]claude-code[/\\]cli\.js"),
    ("codex", r"@openai[/\\]codex[/\\]bin[/\\]codex\.js"),
];

pub(super) fn include_hosted_clients(active: &mut Vec<ActiveProcessInfo>) -> Result<(), String> {
    if active.iter().any(|p| {
        matches!(
            p.name.to_ascii_lowercase().as_str(),
            "node" | "node.exe" | "bun" | "bun.exe"
        )
    }) {
        for name in hosted_clients()? {
            active.push(ActiveProcessInfo {
                name,
                executable_path: None,
            });
        }
    }
    Ok(())
}

const UNAVAILABLE: &str = "无法确认 CLI 宿主进程状态，已暂停连接配置写入。";

#[cfg(all(test, windows))]
#[test]
fn windows_host_query_recognizes_quoted_npm_launchers_and_ignores_unrelated_node_arguments() {
    let claude = script_pattern(SCRIPTS[0].1);
    let codex = script_pattern(SCRIPTS[1].1);
    let cases = [
        (
            r#""C:\Program Files\nodejs\node.exe" --no-warnings "C:\My Tools\node_modules\@anthropic-ai\claude-code\cli.js" --resume"#,
            true,
            false,
        ),
        (
            r"node.exe C:\tools\node_modules\@openai\codex\bin\codex.js resume",
            false,
            true,
        ),
        (
            r"bun /opt/node_modules/@anthropic-ai/claude-code/cli.js --model fixture",
            true,
            false,
        ),
        (
            r"node.exe app.js --example C:\tools\@anthropic-ai\claude-code\cli.js",
            false,
            false,
        ),
        (r"node.exe C:\tools\unrelated\cli.js", false, false),
    ];
    let mut script = String::new();
    for (cmd, expect_claude, expect_codex) in cases {
        // All command strings and patterns are synthetic, single-quote-free test fixtures.
        for (pattern, expected) in [(&claude, expect_claude), (&codex, expect_codex)] {
            let expected = if expected { "$true" } else { "$false" };
            script.push_str(&format!(
                "if (('{cmd}' -match '{pattern}') -ne {expected}) {{exit 1}}; "
            ));
        }
    }
    script.push_str("exit 0");
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null());
    let output = run_command_captured(&mut cmd, &process_list_capture_config()).unwrap();
    assert!(
        output.success,
        "fixed CLI query patterns must match only the intended launcher"
    );
}

#[cfg(windows)]
fn hosted_clients() -> Result<Vec<String>, String> {
    use std::os::windows::process::CommandExt;
    let mut script = String::from(
        "$ErrorActionPreference='Stop'; $procs=@(Get-CimInstance Win32_Process -Filter \"Name='node.exe' OR Name='bun.exe'\" -Property CommandLine); "
    );
    for (name, entry) in SCRIPTS {
        // Only compile-time constants enter PowerShell. Return two fixed labels at most.
        script.push_str(&format!(
            "if ($procs.CommandLine -match '{}') {{ '{name}' }}; ",
            script_pattern(entry)
        ));
    }
    script.push_str("'done'");
    let mut cmd = Command::new("powershell.exe");
    cmd.args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .stdin(Stdio::null())
        .creation_flags(0x0800_0000);
    let output =
        run_command_captured(&mut cmd, &process_list_capture_config()).map_err(|_| UNAVAILABLE)?;
    if !output.success || output.stdout_truncated {
        return Err(UNAVAILABLE.into());
    }
    let mut names = Vec::new();
    let stdout = output.stdout_text();
    let mut lines = stdout.lines().map(str::trim);
    while let Some(item) = lines.next() {
        match item {
            "claude" | "codex" => names.push(item.into()),
            "done" if lines.next().is_none() => return Ok(names),
            _ => return Err(UNAVAILABLE.into()),
        }
    }
    Err(UNAVAILABLE.into())
}

#[cfg(not(windows))]
fn hosted_clients() -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for (name, entry) in SCRIPTS {
        let mut cmd = Command::new("pgrep");
        #[cfg(target_os = "linux")]
        cmd.arg("-u")
            .arg(rustix::process::geteuid().as_raw().to_string());
        cmd.args(["-if", &script_pattern(entry)])
            .stdin(Stdio::null());
        let output = run_command_captured(&mut cmd, &process_list_capture_config())
            .map_err(|_| UNAVAILABLE)?;
        match output.exit_code {
            Some(0) => names.push(name.into()),
            Some(1) => (),
            _ => return Err(UNAVAILABLE.into()),
        }
    }
    Ok(names)
}
