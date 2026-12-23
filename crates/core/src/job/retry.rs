//! When a failed job runs again.

use std::time::Duration;

use jiff::Timestamp;

/// The bounds of a [`RetryPolicy`] make no sense.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the first retry delay must be at least one second and at most the longest one")]
pub struct RetryPolicyError;

/// Exponential backoff with a cap and jitter.
///
/// The delay doubles with each attempt up to the cap. Jitter then takes off
/// up to half of it, so jobs that failed together (a mail server that is
/// down) do not all come back together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    base: Duration,
    cap: Duration,
}

impl Default for RetryPolicy {
    /// From half a minute to an hour, before the jitter: the first retry
    /// comes after 15 to 30 seconds and the longest waits take 30 to 60 minutes.
    fn default() -> Self {
        Self {
            base: Duration::from_secs(30),
            cap: Duration::from_hours(1),
        }
    }
}

impl RetryPolicy {
    /// Waits about `base` after the first failure and never more than `cap`.
    ///
    /// # Errors
    /// [`RetryPolicyError`] when `base` is shorter than a second (storage
    /// keeps whole seconds) or longer than `cap`.
    pub fn new(base: Duration, cap: Duration) -> Result<Self, RetryPolicyError> {
        if base < Duration::from_secs(1) || base > cap {
            return Err(RetryPolicyError);
        }
        Ok(Self { base, cap })
    }

    /// How long to wait after the failure of `attempt` (the first is 1).
    /// `random` is any value from an entropy source; it only sets the jitter.
    #[must_use]
    pub fn delay(&self, attempt: u32, random: u64) -> Duration {
        let factor = 2_u32.saturating_pow(attempt.saturating_sub(1));
        let ceiling = self.base.saturating_mul(factor).min(self.cap);
        let half = (ceiling / 2).as_nanos();
        ceiling.saturating_sub(Duration::from_nanos_u128(u128::from(random) % (half + 1)))
    }

    /// The instant of the next run after the failure of `attempt` at `now`.
    #[must_use]
    pub fn next_run(&self, now: Timestamp, attempt: u32, random: u64) -> Timestamp {
        now.checked_add(self.delay(attempt, random))
            .unwrap_or(Timestamp::MAX)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    fn policy(base: u64, cap: u64) -> RetryPolicy {
        RetryPolicy::new(Duration::from_secs(base), Duration::from_secs(cap)).expect("policy")
    }

    #[test]
    fn the_bounds_must_make_sense() {
        assert!(RetryPolicy::new(SECOND, SECOND).is_ok());
        let short = Duration::from_millis(999);
        assert_eq!(RetryPolicy::new(short, SECOND), Err(RetryPolicyError));
        assert_eq!(
            RetryPolicy::new(SECOND * 3, SECOND * 2),
            Err(RetryPolicyError)
        );
        assert_eq!(
            RetryPolicyError.to_string(),
            "the first retry delay must be at least one second and at most the longest one"
        );
    }

    #[test]
    fn the_default_goes_from_half_a_minute_to_an_hour() {
        assert_eq!(RetryPolicy::default(), policy(30, 3600));
    }

    #[test]
    fn delays_double_until_the_cap() {
        let policy = policy(30, 200);
        // A random value of zero takes nothing off.
        let delays: Vec<u64> = (0..6).map(|n| policy.delay(n, 0).as_secs()).collect();
        assert_eq!(delays, [30, 30, 60, 120, 200, 200]);
        assert_eq!(policy.delay(u32::MAX, 0).as_secs(), 200);
    }

    #[test]
    fn jitter_takes_off_at_most_half() {
        let policy = policy(10, 10);
        let half = 5_000_000_000;
        assert_eq!(policy.delay(1, 1), Duration::from_nanos(9_999_999_999));
        assert_eq!(policy.delay(1, half), SECOND * 5);
        assert_eq!(policy.delay(1, half + 1), SECOND * 10);
    }

    #[test]
    fn the_next_run_is_never_past_the_last_instant() {
        let policy = policy(10, 10);
        let now = Timestamp::UNIX_EPOCH;
        assert_eq!(policy.next_run(now, 1, 0).as_second(), 10);
        assert_eq!(policy.next_run(Timestamp::MAX, 1, 0), Timestamp::MAX);
    }

    proptest! {
        #[test]
        fn a_delay_stays_between_half_and_all_of_its_ceiling(
            base in 1_u64..=u64::MAX,
            extra in any::<u64>(),
            attempt in any::<u32>(),
            random in any::<u64>(),
        ) {
            let policy = policy(base, base.saturating_add(extra));
            let ceiling = policy.delay(attempt, 0);
            let delay = policy.delay(attempt, random);
            prop_assert!(delay <= ceiling);
            prop_assert!(delay >= ceiling / 2);
            prop_assert!(ceiling >= Duration::from_secs(base));
            prop_assert!(ceiling <= Duration::from_secs(base.saturating_add(extra)));
        }

        #[test]
        fn later_attempts_never_wait_less(
            base in 1_u64..100_000,
            extra in 0_u64..10_000_000,
            attempt in any::<u32>(),
        ) {
            let policy = policy(base, base + extra);
            prop_assert!(
                policy.delay(attempt, 0) <= policy.delay(attempt.saturating_add(1), 0)
            );
        }
    }
}
