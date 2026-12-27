//! Bound the acquisition of a service-owned name. Only contention is
//! retryable. Never retry a credential operation after a transport failure.
use std::time::{Duration, Instant};

pub(crate) fn claim<T, E>(
    budget: Duration,
    mut try_once: impl FnMut() -> Result<Option<T>, E>,
) -> Result<Option<T>, E> {
    let started = Instant::now();
    let mut backoff = Duration::from_millis(5);
    loop {
        if let Some(owner) = try_once()? {
            return Ok(Some(owner));
        }
        let remaining = budget.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(backoff.min(remaining));
        if started.elapsed() >= budget {
            return Ok(None);
        }
        backoff = (backoff * 2).min(Duration::from_millis(100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, time::Duration};

    #[test]
    fn busy_owner_prevents_bank_access_and_a_later_retry_can_claim_the_name() {
        let calls = Cell::new(0);
        let attempt = || -> Result<_, &'static str> {
            calls.set(calls.get() + 1);
            Ok((calls.get() == 2).then_some(42))
        };
        assert_eq!(claim(Duration::ZERO, attempt), Ok(None));
        assert_eq!(calls.get(), 1);
        assert_eq!(claim(Duration::from_secs(2), attempt), Ok(Some(42)));
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn transport_failure_is_not_contention_and_does_not_replay_a_write() {
        let calls = Cell::new(0);
        let result = claim(Duration::from_secs(1), || -> Result<Option<()>, &str> {
            calls.set(calls.get() + 1);
            Err("disconnected")
        });
        assert_eq!(result, Err("disconnected"));
        assert_eq!(calls.get(), 1);
    }
}
