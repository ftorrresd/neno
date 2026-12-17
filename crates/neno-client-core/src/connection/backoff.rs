//! Exponential backoff with jitter, for reconnecting.

use std::time::Duration;

use super::ReconnectPolicy;

/// The waits between attempts to reconnect: each one twice as long as the
/// one before, from [`ReconnectPolicy::first_delay`] up to
/// [`ReconnectPolicy::max_delay`], and each picked at random from its upper
/// half, so Clients that lost the same Host don't all come back at once.
#[derive(Clone, Debug)]
pub struct Backoff {
    first: Duration,
    max: Duration,
    attempts: u32,
}

impl Backoff {
    /// Backoff by `policy`, before its first attempt.
    pub fn new(policy: &ReconnectPolicy) -> Backoff {
        Backoff {
            first: policy.first_delay,
            max: policy.max_delay.max(policy.first_delay),
            attempts: 0,
        }
    }

    /// How long to wait before the next attempt; counts it.
    pub fn next_delay(&mut self) -> Duration {
        self.attempts = self.attempts.saturating_add(1);
        let doublings = (self.attempts - 1).min(31);
        let ceiling = self
            .first
            .checked_mul(1 << doublings)
            .unwrap_or(self.max)
            .min(self.max);
        let half = ceiling / 2;
        half + half.mul_f64(random_fraction())
    }

    /// How many attempts were counted since the last reset.
    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    /// An attempt worked: the next wait starts from the first again.
    pub fn reset(&mut self) {
        self.attempts = 0;
    }
}

/// A random number in `[0, 1)`.
fn random_fraction() -> f64 {
    let mut bytes = [0u8; 8];
    let random = match rustix::rand::getrandom(&mut bytes, rustix::rand::GetRandomFlags::empty()) {
        Ok(8) => u64::from_ne_bytes(bytes),
        _ => std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
            .into(),
    };
    (random >> 11) as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(first_ms: u64, max_ms: u64) -> ReconnectPolicy {
        ReconnectPolicy {
            first_delay: Duration::from_millis(first_ms),
            max_delay: Duration::from_millis(max_ms),
            ..ReconnectPolicy::default()
        }
    }

    /// Each wait lies in the upper half of 1 s, 2 s, 4 s, … capped at 30 s.
    #[test]
    fn waits_double_up_to_the_limit_with_jitter() {
        let mut backoff = Backoff::new(&policy(1000, 30_000));
        let ceilings = [1, 2, 4, 8, 16, 30, 30, 30];
        for (attempt, ceiling) in ceilings.into_iter().enumerate() {
            let ceiling = Duration::from_secs(ceiling);
            let delay = backoff.next_delay();
            assert!(
                delay >= ceiling / 2 && delay <= ceiling,
                "attempt {}: {delay:?} outside {:?}..={ceiling:?}",
                attempt + 1,
                ceiling / 2
            );
            assert_eq!(backoff.attempts(), attempt as u32 + 1);
        }
    }

    /// The jitter spreads Clients out: waits for the same attempt differ.
    #[test]
    fn waits_are_spread_at_random() {
        let delays: std::collections::BTreeSet<Duration> = (0..20)
            .map(|_| Backoff::new(&policy(1000, 30_000)).next_delay())
            .collect();
        assert!(delays.len() > 10, "{delays:?}");
    }

    #[test]
    fn a_reset_starts_from_the_first_wait_again() {
        let mut backoff = Backoff::new(&policy(100, 10_000));
        for _ in 0..10 {
            backoff.next_delay();
        }
        backoff.reset();
        assert_eq!(backoff.attempts(), 0);
        assert!(backoff.next_delay() <= Duration::from_millis(100));
    }

    /// Thousands of failures in a row never overflow the doubling.
    #[test]
    fn many_attempts_stay_at_the_limit() {
        let mut backoff = Backoff::new(&policy(1000, 5000));
        for _ in 0..10_000 {
            assert!(backoff.next_delay() <= Duration::from_secs(5));
        }
    }
}
