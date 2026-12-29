//! Bounded admission for platform trust tools. No verdicts are cached or
//! shared. A retry launches the complete command with new output pipes.
use std::collections::VecDeque;
use std::io;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use tx_engine::{
    ProcessCaptureConfig as Config, ProcessCaptureError as Failure, ProcessCaptureOutput as Output,
};

const LIMIT: usize = 2;
const TOTAL: Duration = Duration::from_secs(90);

#[derive(Default)]
struct State {
    running: usize,
    waiting: VecDeque<std::thread::ThreadId>,
}

struct Gate {
    state: Mutex<State>,
    available: Condvar,
}

struct Permit<'a>(&'a Gate);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(|p| p.into_inner());
        state.running -= 1;
        self.0.available.notify_all();
    }
}

#[derive(Clone, Copy)]
enum Budget {
    Platform,
    #[cfg(any(test, windows))]
    Caller,
}

impl Gate {
    const fn new() -> Self {
        Self {
            state: Mutex::new(State {
                running: 0,
                waiting: VecDeque::new(),
            }),
            available: Condvar::new(),
        }
    }

    fn enter(&self, start: Instant, total: Duration) -> io::Result<Permit<'_>> {
        let id = std::thread::current().id();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.waiting.push_back(id);
        self.wait_for_slot(state, start, total)
    }

    fn wait_for_slot(
        &self,
        mut state: std::sync::MutexGuard<'_, State>,
        start: Instant,
        total: Duration,
    ) -> io::Result<Permit<'_>> {
        let id = std::thread::current().id();
        loop {
            let remaining = total.saturating_sub(start.elapsed());
            if remaining.is_zero() {
                state.waiting.retain(|item| *item != id);
                self.available.notify_all();
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!(
                        "系统验证器排队超时，已等待 {} 毫秒",
                        start.elapsed().as_millis()
                    ),
                ));
            }
            if state.running < LIMIT && state.waiting.front() == Some(&id) {
                state.waiting.pop_front();
                state.running += 1;
                // If two slots were released together, the next waiter may
                // have gone back to sleep before the head acquired this one.
                if state.running < LIMIT && !state.waiting.is_empty() {
                    self.available.notify_all();
                }
                return Ok(Permit(self));
            }
            (state, _) = self
                .available
                .wait_timeout(state, remaining)
                .unwrap_or_else(|p| p.into_inner());
        }
    }

    fn run(
        &self,
        cfg: &Config,
        budget: Budget,
        mut invoke: impl FnMut(&Config) -> Result<Output, Failure>,
    ) -> io::Result<Output> {
        let start = Instant::now();
        let total = match budget {
            Budget::Platform => TOTAL,
            #[cfg(any(test, windows))]
            Budget::Caller => cfg.total_timeout,
        };
        let _permit = self.enter(start, total)?;
        let waited = start.elapsed();
        let mut attempt = 1;
        loop {
            let remaining = total.saturating_sub(start.elapsed());
            let limit = if attempt == 1 {
                cfg.total_timeout.min(remaining)
            } else {
                remaining
            };
            let diagnostic = |summary: &str| {
                format!(
                    "系统验证器{summary}，排队 {} 毫秒，第 {attempt} 次，累计 {} 毫秒",
                    waited.as_millis(),
                    start.elapsed().as_millis()
                )
            };
            if limit.is_zero() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, diagnostic("超时")));
            }
            let limits = cfg.clone().with_total_timeout(limit);
            match invoke(&limits) {
                // Process capture begins timing after spawn. Account for
                // startup and scheduling delays in the end-to-end deadline.
                Ok(_) if start.elapsed() > total => {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, diagnostic("超时")));
                }
                Ok(out) if out.stdout_truncated || out.stderr_truncated => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        diagnostic("输出不完整"),
                    ))
                }
                Ok(out) => return Ok(out),
                Err(Failure::TimedOut { .. } | Failure::Stalled { .. }) => {
                    if attempt == 1
                        && matches!(budget, Budget::Platform)
                        && total.saturating_sub(start.elapsed()) >= cfg.total_timeout
                    {
                        attempt += 1;
                        continue;
                    }
                    return Err(io::Error::new(io::ErrorKind::TimedOut, diagnostic("超时")));
                }
                Err(Failure::SpawnFailed(e) | Failure::WaitFailed(e)) => {
                    return Err(io::Error::new(e.kind(), diagnostic("执行中断")))
                }
            }
        }
    }
}

#[cfg(any(windows, target_os = "macos"))]
static SYSTEM: Gate = Gate::new();

#[cfg(any(windows, target_os = "macos"))]
pub(super) fn capture(cmd: &mut std::process::Command, cfg: &Config) -> io::Result<Output> {
    SYSTEM.run(cfg, Budget::Platform, |limits| {
        tx_engine::run_command_captured(cmd, limits)
    })
}

// Finder discovery has a separate short budget and a public typed capture
// API. Share admission without silently giving a scan a second verification.
#[cfg(target_os = "macos")]
pub(super) fn capture_seal(
    cmd: &mut std::process::Command,
    cfg: &Config,
) -> Result<Output, Failure> {
    let started = Instant::now();
    let expired = || Failure::TimedOut {
        timeout_ms: cfg.total_timeout.as_millis() as u64,
        stdout: String::new(),
        stderr: String::new(),
    };
    let _permit = SYSTEM
        .enter(started, cfg.total_timeout)
        .map_err(|_| expired())?;
    let remaining = cfg.total_timeout.saturating_sub(started.elapsed());
    if remaining.is_zero() {
        return Err(expired());
    }
    let output = tx_engine::run_command_captured(cmd, &cfg.clone().with_total_timeout(remaining))?;
    if started.elapsed() > cfg.total_timeout {
        return Err(expired());
    }
    Ok(output)
}

#[cfg(windows)]
pub(super) fn capture_once(cmd: &mut std::process::Command, cfg: &Config) -> io::Result<Output> {
    SYSTEM.run(cfg, Budget::Caller, |limits| {
        tx_engine::run_command_captured(cmd, limits)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn result(success: bool) -> Output {
        Output {
            success,
            exit_code: Some(i32::from(!success)),
            stdout: vec![1, 2],
            stderr: Vec::new(),
            stdout_truncated: false,
            stderr_truncated: false,
            stdout_total_bytes: 2,
            stderr_total_bytes: 0,
        }
    }

    fn timeout() -> Failure {
        Failure::TimedOut {
            timeout_ms: 20_000,
            stdout: "partial verdict".into(),
            stderr: "private diagnostic".into(),
        }
    }

    #[test]
    fn retry_only_an_interrupted_verifier_and_discard_its_entire_output() {
        let gate = Gate::new();
        let cfg = Config::default().with_total_timeout(Duration::from_secs(20));
        for success in [true, false] {
            let mut calls = 0;
            let out = gate
                .run(&cfg, Budget::Platform, |limits| {
                    calls += 1;
                    if calls == 1 {
                        assert_eq!(limits.total_timeout, cfg.total_timeout);
                        return Err(timeout());
                    }
                    assert!(
                        limits.total_timeout > cfg.total_timeout && limits.total_timeout <= TOTAL
                    );
                    Ok(result(success))
                })
                .unwrap();
            assert_eq!(calls, 2);
            assert_eq!(out, result(success));
        }
        let mut calls = 0;
        let error = gate
            .run(&cfg, Budget::Platform, |_| {
                calls += 1;
                Err(timeout())
            })
            .unwrap_err();
        assert_eq!(calls, 2);
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(!error.to_string().contains("private") && !error.to_string().contains("partial"));
        assert!(error.to_string().contains('2'));
    }

    #[test]
    fn explicit_timeout_includes_the_queue_and_does_not_buy_a_second_attempt() {
        let gate = Gate::new();
        let cfg = Config::default().with_total_timeout(Duration::from_secs(1));
        let mut calls = 0;
        let error = gate
            .run(&cfg, Budget::Caller, |limits| {
                assert!(limits.total_timeout <= cfg.total_timeout);
                calls += 1;
                Err(timeout())
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(calls, 1);
        let held: Vec<_> = (0..LIMIT)
            .map(|_| gate.enter(Instant::now(), cfg.total_timeout).unwrap())
            .collect();
        let err = gate
            .run(
                &Config::default().with_total_timeout(Duration::from_millis(5)),
                Budget::Caller,
                |_| panic!("expired waiter cannot spawn"),
            )
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        drop(held);
        assert!(gate.run(&cfg, Budget::Caller, |_| Ok(result(true))).is_ok());
    }

    #[test]
    fn rejection_incomplete_output_and_permanent_errors_are_never_retried() {
        let gate = Gate::new();
        let cfg = Config::default();
        for kind in 0..4 {
            let mut calls = 0;
            let out = gate.run(&cfg, Budget::Platform, |_| {
                calls += 1;
                let mut value = result(false);
                match kind {
                    0 => {}
                    1 => value.stdout_truncated = true,
                    2 => value.stderr_truncated = true,
                    _ => return Err(Failure::SpawnFailed(io::ErrorKind::PermissionDenied.into())),
                }
                Ok(value)
            });
            assert_eq!(calls, 1);
            if kind == 0 {
                assert!(!out.unwrap().success)
            } else {
                assert!(out.is_err());
            }
        }
    }

    #[test]
    fn simultaneous_requests_run_independent_probes_in_bounded_batches() {
        let gate = Gate::new();
        let busy = AtomicUsize::new(0);
        let high = AtomicUsize::new(0);
        let start = std::sync::Barrier::new(12);
        std::thread::scope(|s| {
            for id in 0..12 {
                let (gate, busy, high, start) = (&gate, &busy, &high, &start);
                s.spawn(move || {
                    start.wait();
                    let out = gate
                        .run(&Config::default(), Budget::Platform, |_| {
                            let n = busy.fetch_add(1, Ordering::SeqCst) + 1;
                            high.fetch_max(n, Ordering::SeqCst);
                            std::thread::sleep(Duration::from_millis(5));
                            busy.fetch_sub(1, Ordering::SeqCst);
                            let mut out = result(true);
                            out.stdout[0] = id;
                            Ok(out)
                        })
                        .unwrap();
                    assert_eq!(out.stdout[0], id);
                });
            }
        });
        assert!(high.load(Ordering::SeqCst) <= LIMIT);
        assert_eq!(busy.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn admitting_the_head_wakes_a_waiter_for_the_other_free_slot() {
        let gate = Gate::new();
        // Two permits became available, but the follower rechecked the
        // queue before its predecessor ran. Resume the head explicitly.
        gate.state
            .lock()
            .unwrap()
            .waiting
            .push_back(std::thread::current().id());
        std::thread::scope(|scope| {
            let follower =
                scope.spawn(|| gate.enter(Instant::now(), Duration::from_secs(3)).is_ok());
            let start = Instant::now();
            loop {
                let guard = gate.state.lock().unwrap();
                if guard.waiting.len() == 2 {
                    let permit = gate
                        .wait_for_slot(guard, start, Duration::from_secs(3))
                        .unwrap();
                    assert!(follower.join().unwrap());
                    drop(permit);
                    break;
                }
                drop(guard);
                assert!(start.elapsed() < Duration::from_secs(3));
                std::thread::yield_now();
            }
        });
    }

    #[test]
    fn a_late_complete_result_cannot_overrun_a_caller_deadline() {
        let gate = Gate::new();
        let cfg = Config::default().with_total_timeout(Duration::from_millis(10));
        let answer = gate.run(&cfg, Budget::Caller, |_| {
            std::thread::sleep(Duration::from_millis(20));
            Ok(result(true))
        });
        assert_eq!(answer.unwrap_err().kind(), io::ErrorKind::TimedOut);
    }
}
