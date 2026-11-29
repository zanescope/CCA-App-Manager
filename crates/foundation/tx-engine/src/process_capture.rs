//! Deadlock-free, bounded child-process stdout/stderr capture with total & stall timeouts
//! and Windows OEM/ACP codepage fallback decoding.
//!
//! Never calls `try_wait()` before draining pipes (preventing classic >64 KiB pipe buffer
//! deadlocks on Windows and Unix). Both pipes are drained concurrently to EOF even after the
//! configured capture cap is reached, and timeout/stall expiry forcibly terminates the child
//! without hanging indefinitely if a descendant keeps pipe handles open.
//!
//! SPDX-License-Identifier: AGPL-3.0-only

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use thiserror::Error;

const DEFAULT_MAX_STDOUT_BYTES: usize = 2 * 1024 * 1024;
const DEFAULT_MAX_STDERR_BYTES: usize = 512 * 1024;
const DEFAULT_TOTAL_TIMEOUT_SECS: u64 = 30;
const READ_CHUNK_SIZE: usize = 8192;
const POST_KILL_DRAIN_GRACE_MAX_MS: u64 = 150;

#[derive(Debug, Error)]
pub enum ProcessCaptureError {
    #[error("failed to spawn child process: {0}")]
    SpawnFailed(#[source] std::io::Error),
    #[error("failed to poll child process status: {0}")]
    WaitFailed(#[source] std::io::Error),
    #[error("child process exceeded total timeout of {timeout_ms} ms")]
    TimedOut {
        timeout_ms: u64,
        stdout: String,
        stderr: String,
    },
    #[error("child process stalled with no output for {stall_ms} ms")]
    Stalled {
        stall_ms: u64,
        stdout: String,
        stderr: String,
    },
}

#[derive(Debug, Clone)]
pub struct ProcessCaptureConfig {
    pub total_timeout: Duration,
    pub stall_timeout: Option<Duration>,
    pub max_stdout_bytes: usize,
    pub max_stderr_bytes: usize,
    pub poll_interval: Duration,
}

impl Default for ProcessCaptureConfig {
    fn default() -> Self {
        Self {
            total_timeout: Duration::from_secs(DEFAULT_TOTAL_TIMEOUT_SECS),
            stall_timeout: None,
            max_stdout_bytes: DEFAULT_MAX_STDOUT_BYTES,
            max_stderr_bytes: DEFAULT_MAX_STDERR_BYTES,
            poll_interval: Duration::from_millis(20),
        }
    }
}

impl ProcessCaptureConfig {
    pub fn with_total_timeout(mut self, timeout: Duration) -> Self {
        self.total_timeout = timeout;
        self
    }

    pub fn with_stall_timeout(mut self, timeout: Duration) -> Self {
        self.stall_timeout = Some(timeout);
        self
    }

    pub fn with_max_bytes(mut self, max_stdout: usize, max_stderr: usize) -> Self {
        self.max_stdout_bytes = max_stdout;
        self.max_stderr_bytes = max_stderr;
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessCaptureOutput {
    pub exit_code: Option<i32>,
    pub success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub stdout_total_bytes: usize,
    pub stderr_total_bytes: usize,
}

impl ProcessCaptureOutput {
    pub fn stdout_text(&self) -> String {
        decode_process_output(&self.stdout)
    }

    pub fn stderr_text(&self) -> String {
        decode_process_output(&self.stderr)
    }
}

#[derive(Debug, Default, Clone)]
struct StreamCapture {
    bytes: Vec<u8>,
    truncated: bool,
    total_bytes: usize,
    eof: bool,
}

#[derive(Clone)]
struct SharedPipeState {
    inner: Arc<(Mutex<StreamCapture>, Condvar)>,
}

impl SharedPipeState {
    fn new() -> Self {
        Self {
            inner: Arc::new((Mutex::new(StreamCapture::default()), Condvar::new())),
        }
    }

    fn wait_until(&self, deadline: Instant) -> StreamCapture {
        let (lock, cvar) = &*self.inner;
        let mut guard = match lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        while !guard.eof {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let remaining = deadline.saturating_duration_since(now);
            let (next_guard, wait_res) = match cvar.wait_timeout(guard, remaining) {
                Ok(v) => v,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard = next_guard;
            if wait_res.timed_out() {
                break;
            }
        }
        guard.clone()
    }
}

fn spawn_pipe_drainer<R: Read + Send + 'static>(
    mut reader: R,
    max_bytes: usize,
    last_activity: Arc<Mutex<Instant>>,
) -> SharedPipeState {
    let state = SharedPipeState::new();
    let shared = state.clone();
    thread::spawn(move || {
        let mut chunk = [0u8; READ_CHUNK_SIZE];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    if let Ok(mut ts) = last_activity.lock() {
                        *ts = Instant::now();
                    }
                    let (lock, _) = &*shared.inner;
                    let mut capture = match lock.lock() {
                        Ok(g) => g,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    capture.total_bytes = capture.total_bytes.saturating_add(n);
                    let remaining = max_bytes.saturating_sub(capture.bytes.len());
                    if remaining > 0 {
                        let take = remaining.min(n);
                        capture.bytes.extend_from_slice(&chunk[..take]);
                        if take < n {
                            capture.truncated = true;
                        }
                    } else {
                        capture.truncated = true;
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        let (lock, cvar) = &*shared.inner;
        let mut capture = match lock.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        capture.eof = true;
        cvar.notify_all();
    });
    state
}

fn wait_for_pipes_until(
    stdout: Option<&SharedPipeState>,
    stderr: Option<&SharedPipeState>,
    deadline: Instant,
) -> (StreamCapture, StreamCapture, bool) {
    let out = stdout
        .map(|s| s.wait_until(deadline))
        .unwrap_or(StreamCapture {
            eof: true,
            ..StreamCapture::default()
        });
    let err = stderr
        .map(|s| s.wait_until(deadline))
        .unwrap_or(StreamCapture {
            eof: true,
            ..StreamCapture::default()
        });
    let all_eof = out.eof && err.eof;
    (out, err, all_eof)
}

/// Spawn `cmd` with piped stdout/stderr, continuously drain both pipes on concurrent threads
/// with bounded memory caps, and enforce total and optional stall timeouts.
pub fn run_command_captured(
    cmd: &mut Command,
    cfg: &ProcessCaptureConfig,
) -> std::result::Result<ProcessCaptureOutput, ProcessCaptureError> {
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(ProcessCaptureError::SpawnFailed)?;

    let started = Instant::now();
    let total_deadline = started + cfg.total_timeout;
    let last_activity = Arc::new(Mutex::new(started));

    let stdout_pipe = child
        .stdout
        .take()
        .map(|pipe| spawn_pipe_drainer(pipe, cfg.max_stdout_bytes, Arc::clone(&last_activity)));
    let stderr_pipe = child
        .stderr
        .take()
        .map(|pipe| spawn_pipe_drainer(pipe, cfg.max_stderr_bytes, Arc::clone(&last_activity)));

    let poll_step = cfg.poll_interval.max(Duration::from_millis(5));
    let kill_drain_grace = Duration::from_millis(
        ((cfg.total_timeout.as_millis() as u64) / 4).clamp(25, POST_KILL_DRAIN_GRACE_MAX_MS),
    );
    let exit_status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                let now = Instant::now();
                if now >= total_deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let (out, err, _) = wait_for_pipes_until(
                        stdout_pipe.as_ref(),
                        stderr_pipe.as_ref(),
                        Instant::now() + kill_drain_grace,
                    );
                    return Err(ProcessCaptureError::TimedOut {
                        timeout_ms: cfg.total_timeout.as_millis() as u64,
                        stdout: decode_process_output(&out.bytes),
                        stderr: decode_process_output(&err.bytes),
                    });
                }
                if let Some(stall) = cfg.stall_timeout {
                    let idle = last_activity
                        .lock()
                        .map(|ts| now.saturating_duration_since(*ts))
                        .unwrap_or_default();
                    if idle >= stall {
                        let _ = child.kill();
                        let _ = child.wait();
                        let (out, err, _) = wait_for_pipes_until(
                            stdout_pipe.as_ref(),
                            stderr_pipe.as_ref(),
                            Instant::now() + kill_drain_grace,
                        );
                        return Err(ProcessCaptureError::Stalled {
                            stall_ms: stall.as_millis() as u64,
                            stdout: decode_process_output(&out.bytes),
                            stderr: decode_process_output(&err.bytes),
                        });
                    }
                }
                thread::sleep(poll_step);
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(ProcessCaptureError::WaitFailed(err));
            }
        }
    };

    // Wait strictly up to the shared `total_deadline` (never extending past `cfg.total_timeout`
    // and never discarding already-captured bytes if a grandchild keeps an inherited pipe open).
    let (out, err, all_eof) =
        wait_for_pipes_until(stdout_pipe.as_ref(), stderr_pipe.as_ref(), total_deadline);
    if !all_eof {
        return Err(ProcessCaptureError::TimedOut {
            timeout_ms: cfg.total_timeout.as_millis() as u64,
            stdout: decode_process_output(&out.bytes),
            stderr: decode_process_output(&err.bytes),
        });
    }

    Ok(ProcessCaptureOutput {
        exit_code: exit_status.code(),
        success: exit_status.success(),
        stdout: out.bytes,
        stderr: err.bytes,
        stdout_truncated: out.truncated,
        stderr_truncated: err.truncated,
        stdout_total_bytes: out.total_bytes,
        stderr_total_bytes: err.total_bytes,
    })
}

/// Decode child-process output preferring strict UTF-8, then falling back on Windows to the
/// active console OEM codepage (`CP_OEMCP`) and system ANSI codepage (`CP_ACP`) before
/// lossy UTF-8 decoding (handling Chinese GBK/CP936 console tools cleanly).
pub fn decode_process_output(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if let Ok(utf8) = std::str::from_utf8(bytes) {
        return utf8.to_string();
    }
    #[cfg(windows)]
    {
        if let Some(decoded) = decode_windows_codepage(bytes, CP_OEMCP)
            .or_else(|| decode_windows_codepage(bytes, CP_ACP))
        {
            return decoded;
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(windows)]
const CP_ACP: u32 = 0;
#[cfg(windows)]
const CP_OEMCP: u32 = 1;
#[cfg(windows)]
const MB_ERR_INVALID_CHARS: u32 = 0x0000_0008;

#[cfg(windows)]
fn decode_windows_codepage(bytes: &[u8], codepage: u32) -> Option<String> {
    if bytes.is_empty() || bytes.len() > i32::MAX as usize {
        return None;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            dw_flags: u32,
            lp_multi_byte_str: *const u8,
            cb_multi_byte: i32,
            lp_wide_char_str: *mut u16,
            cch_wide_char: i32,
        ) -> i32;
    }

    let len = bytes.len() as i32;
    // Try strict conversion first (`MB_ERR_INVALID_CHARS`), then relaxed if needed.
    for flags in [MB_ERR_INVALID_CHARS, 0] {
        // SAFETY: `bytes` is a valid non-empty slice whose length fits in `i32`.
        let needed = unsafe {
            MultiByteToWideChar(
                codepage,
                flags,
                bytes.as_ptr(),
                len,
                std::ptr::null_mut(),
                0,
            )
        };
        if needed <= 0 {
            continue;
        }
        let mut wide = vec![0u16; needed as usize];
        // SAFETY: `wide` has capacity `needed` UTF-16 units as reported by the sizing call.
        let written = unsafe {
            MultiByteToWideChar(
                codepage,
                flags,
                bytes.as_ptr(),
                len,
                wide.as_mut_ptr(),
                needed,
            )
        };
        if written > 0 {
            wide.truncate(written as usize);
            return Some(String::from_utf16_lossy(&wide));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    #[ignore = "child process helper invoked by process_capture stress & timeout tests"]
    fn child_process_capture_helper() {
        let mode = std::env::var("CCA_CAPTURE_TEST_MODE").unwrap_or_default();
        match mode.as_str() {
            "flood-5mib" => {
                // Emit 5 MiB to stdout AND 256 KiB to stderr to exceed every OS pipe buffer
                // (64 KiB on Linux/macOS, 4–64 KiB on Windows) by >80x!
                let block = vec![b'A'; 64 * 1024];
                let mut stdout = std::io::stdout().lock();
                let mut stderr = std::io::stderr().lock();
                for i in 0..80 {
                    stdout.write_all(&block).unwrap();
                    if i % 20 == 0 {
                        stderr.write_all(&block).unwrap();
                    }
                }
                stdout.flush().unwrap();
                stderr.flush().unwrap();
            }
            "hang-silent" => {
                thread::sleep(Duration::from_secs(30));
            }
            "utf8-output" => {
                print!("你好 UTF-8 输出");
            }
            "exit-with-grandchild" => {
                let mut stdout = std::io::stdout().lock();
                stdout
                    .write_all(b"LINE_ONE_BEFORE_EXIT\nLINE_TWO_BEFORE_EXIT\n")
                    .unwrap();
                stdout.flush().unwrap();
                // Spawn a short-lived grandchild that inherits stdout/stderr pipes and holds them
                // open past the caller's 350ms total timeout before exiting cleanly.
                let mut grandchild =
                    Command::new(std::env::current_exe().expect("resolve current test exe"));
                grandchild
                    .args([
                        "--exact",
                        "process_capture::tests::child_process_capture_helper",
                        "--ignored",
                        "--nocapture",
                    ])
                    .env("CCA_CAPTURE_TEST_MODE", "grandchild-hold-pipe")
                    .stdin(Stdio::null())
                    .stdout(Stdio::inherit())
                    .stderr(Stdio::inherit());
                #[expect(
                    clippy::zombie_processes,
                    reason = "the fixture parent must exit while its child holds the inherited pipes"
                )]
                let _ = grandchild.spawn().expect("spawn grandchild holding pipes");
            }
            "grandchild-hold-pipe" => {
                thread::sleep(Duration::from_millis(3000));
            }
            _ => {}
        }
    }

    fn helper_command(mode: &str) -> Command {
        let mut cmd = Command::new(std::env::current_exe().expect("resolve current test exe"));
        cmd.args([
            "--exact",
            "process_capture::tests::child_process_capture_helper",
            "--ignored",
            "--nocapture",
        ])
        .env("CCA_CAPTURE_TEST_MODE", mode)
        .stdin(Stdio::null());
        cmd
    }

    #[test]
    fn five_mib_stdout_and_stderr_never_deadlocks_and_respects_bounds() {
        let cfg = ProcessCaptureConfig::default()
            .with_total_timeout(Duration::from_secs(20))
            .with_max_bytes(64 * 1024, 32 * 1024);
        let mut cmd = helper_command("flood-5mib");
        let output = run_command_captured(&mut cmd, &cfg).expect("5 MiB capture must succeed");
        assert!(output.success);
        assert!(output.stdout_truncated);
        assert!(output.stderr_truncated);
        assert_eq!(output.stdout.len(), 64 * 1024);
        assert_eq!(output.stderr.len(), 32 * 1024);
        assert!(
            output.stdout_total_bytes >= 5 * 1024 * 1024,
            "expected >=5 MiB drained from stdout, saw {}",
            output.stdout_total_bytes
        );
        assert!(
            output.stderr_total_bytes >= 256 * 1024,
            "expected >=256 KiB drained from stderr, saw {}",
            output.stderr_total_bytes
        );
    }

    #[test]
    fn total_timeout_and_stall_timeout_terminate_hung_child() {
        let mut cmd = helper_command("hang-silent");
        let cfg = ProcessCaptureConfig::default().with_total_timeout(Duration::from_millis(250));
        let err = run_command_captured(&mut cmd, &cfg).expect_err("hung child must time out");
        assert!(matches!(err, ProcessCaptureError::TimedOut { .. }));

        let mut cmd2 = helper_command("hang-silent");
        let cfg2 = ProcessCaptureConfig::default()
            .with_total_timeout(Duration::from_secs(10))
            .with_stall_timeout(Duration::from_millis(250));
        let err2 = run_command_captured(&mut cmd2, &cfg2).expect_err("silent child must stall");
        assert!(matches!(err2, ProcessCaptureError::Stalled { .. }));
    }

    #[test]
    fn parent_exit_with_grandchild_holding_pipe_respects_total_timeout_and_preserves_output() {
        let mut cmd = helper_command("exit-with-grandchild");
        let cfg = ProcessCaptureConfig::default().with_total_timeout(Duration::from_millis(650));
        let started = Instant::now();
        let err = run_command_captured(&mut cmd, &cfg)
            .expect_err("grandchild holding pipe past total_timeout must report TimedOut");
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_millis(2200),
            "total_timeout=650ms was exceeded dramatically (elapsed {:?})",
            elapsed
        );
        match err {
            ProcessCaptureError::TimedOut { stdout, .. } => {
                assert!(
                    stdout.contains("LINE_ONE_BEFORE_EXIT")
                        && stdout.contains("LINE_TWO_BEFORE_EXIT"),
                    "bytes written by exited parent must NEVER be discarded on drain timeout; got stdout={stdout:?}"
                );
            }
            other => panic!("expected TimedOut, got {other:?}"),
        }
    }

    #[test]
    fn decode_process_output_preserves_utf8_and_handles_non_utf8_gracefully() {
        assert_eq!(
            decode_process_output("中文日志 OK".as_bytes()),
            "中文日志 OK"
        );
        // Non-UTF-8 byte sequence (e.g. GBK for "中文": 0xD6 0xD0 0xCE 0xC4) never panics
        // and decodes cleanly on Windows CP936 or lossily on UTF-8-only environments.
        let decoded = decode_process_output(&[0xD6, 0xD0, 0xCE, 0xC4]);
        assert!(!decoded.is_empty());
    }
}
