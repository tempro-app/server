//! How often one client may ask. The counters live in the memory of the
//! process: a restart forgets them and every replica has its own.

use std::hash::{BuildHasher as _, RandomState};
use std::net::IpAddr;
use std::num::NonZeroU32;
use std::sync::{Mutex, TryLockError};
use std::time::Duration;

use governor::clock::{Clock, MonotonicClock, Reference as _};
use governor::middleware::NoOpMiddleware;
use governor::state::keyed::DashMapStateStore;
use governor::{Quota, RateLimiter};

use crate::client::subscriber;

/// The clients remembered at most, about 10 MB.
const MAX_CLIENTS: usize = 100_000;

/// The counters used while [`MAX_CLIENTS`] are remembered. Every client then
/// shares one of them, also those that already had a counter of their own.
const SHARED_COUNTERS: u64 = 4096;

/// How often the clients that are back at a full allowance are forgotten.
const SWEEP_EVERY: Duration = Duration::from_secs(10);

/// The same while [`MAX_CLIENTS`] are remembered.
const SWEEP_EVERY_WHEN_FULL: Duration = Duration::from_secs(1);

/// The largest burst and rate. Larger ones limit nothing.
const MAX: u32 = 1_000_000;

/// A limit that cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a rate limit must be between 1 and {MAX}")]
pub struct InvalidRateLimit;

/// An allowance: `burst` requests at once, regained at a constant rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimit(Quota);

impl RateLimit {
    /// `burst` requests at once and `per_minute` in the long run.
    ///
    /// # Errors
    /// [`InvalidRateLimit`] when either is zero or more than a million.
    pub fn new(burst: u32, per_minute: u32) -> Result<Self, InvalidRateLimit> {
        let valid = |n: u32| {
            NonZeroU32::new(n)
                .filter(|n| n.get() <= MAX)
                .ok_or(InvalidRateLimit)
        };
        let quota = Quota::per_minute(valid(per_minute)?).allow_burst(valid(burst)?);
        Ok(Self(quota))
    }
}

/// Whose counter it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Client(IpAddr),
    /// Requests whose origin is not known, all together.
    Unknown,
    /// One of the [`SHARED_COUNTERS`].
    Shared(u64),
}

/// The counters of one limit.
pub(crate) struct Limiter<C: Clock = MonotonicClock> {
    counters: RateLimiter<Key, DashMapStateStore<Key>, C, NoOpMiddleware<C::Instant>>,
    clock: C,
    max_clients: usize,
    swept: Mutex<C::Instant>,
    hasher: RandomState,
}

impl Limiter {
    pub(crate) fn new(limit: RateLimit) -> Self {
        Self::with(limit, MonotonicClock, MAX_CLIENTS)
    }
}

impl<C: Clock + Clone> Limiter<C> {
    fn with(limit: RateLimit, clock: C, max_clients: usize) -> Self {
        Self {
            counters: RateLimiter::dashmap_with_clock(limit.0, clock.clone()),
            swept: Mutex::new(clock.now()),
            clock,
            max_clients,
            hasher: RandomState::new(),
        }
    }

    /// Counts one request of `client`, or says how many whole seconds it has
    /// to wait (at least one).
    pub(crate) fn admit(&self, client: Option<IpAddr>) -> Result<(), u64> {
        self.sweep();
        let key = match client.map(subscriber) {
            None => Key::Unknown,
            // More clients at once than anyone real has: memory stays
            // bounded, everybody moves to the shared counters until a sweep
            // makes room, and only those sharing a counter disturb each other.
            Some(ip) if self.counters.len() >= self.max_clients => {
                Key::Shared(self.hasher.hash_one(ip) % SHARED_COUNTERS)
            }
            Some(ip) => Key::Client(ip),
        };
        self.counters.check_key(&key).map_err(|refused| {
            let wait = refused.wait_time_from(self.clock.now());
            let partial = u64::from(wait.subsec_nanos() > 0);
            (wait.as_secs() + partial).max(1)
        })
    }

    /// Forgets the clients with a full allowance: a new counter says the same.
    fn sweep(&self) {
        let mut swept = match self.swept.try_lock() {
            Ok(swept) => swept,
            // A sweep panicked: without another one the memory would fill up.
            Err(TryLockError::Poisoned(swept)) => swept.into_inner(),
            // Whoever holds the lock is sweeping already.
            Err(TryLockError::WouldBlock) => return,
        };
        let now = self.clock.now();
        let elapsed: Duration = now.duration_since(*swept).into();
        let full = elapsed >= SWEEP_EVERY_WHEN_FULL && self.counters.len() >= self.max_clients;
        if full || elapsed >= SWEEP_EVERY {
            self.counters.retain_recent();
            *swept = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use governor::clock::FakeRelativeClock;

    use super::*;

    fn limiter(burst: u32, per_minute: u32, max: usize) -> Limiter<FakeRelativeClock> {
        let limit = RateLimit::new(burst, per_minute).expect("limit");
        Limiter::with(limit, FakeRelativeClock::default(), max)
    }

    fn client(n: u32) -> IpAddr {
        std::net::Ipv4Addr::from_bits(0x0b00_0000 + n).into()
    }

    #[test]
    fn a_burst_is_followed_by_a_constant_rate() {
        let limiter = limiter(3, 10, 100);
        for _ in 0..3 {
            assert_eq!(limiter.admit(Some(client(1))), Ok(()));
        }
        // One every 6 seconds.
        assert_eq!(limiter.admit(Some(client(1))), Err(6));
        limiter.clock.advance(Duration::from_millis(5_100));
        assert_eq!(limiter.admit(Some(client(1))), Err(1), "never zero");
        limiter.clock.advance(Duration::from_millis(900));
        assert_eq!(limiter.admit(Some(client(1))), Ok(()));
        assert_eq!(limiter.admit(Some(client(1))), Err(6));
        limiter.clock.advance(Duration::from_millis(500));
        assert_eq!(limiter.admit(Some(client(1))), Err(6), "rounded up");
    }

    #[test]
    fn clients_do_not_disturb_each_other() {
        let limiter = limiter(1, 1, 100);
        assert_eq!(limiter.admit(Some(client(1))), Ok(()));
        assert_eq!(limiter.admit(Some(client(1))), Err(60));
        assert_eq!(limiter.admit(Some(client(2))), Ok(()));
        // Two addresses of one IPv6 home are one client.
        let home = |host: u16| Some(std::net::Ipv6Addr::new(0x2001, 0xdb8, 0, 1, 0, 0, 0, host));
        assert_eq!(limiter.admit(home(1).map(Into::into)), Ok(()));
        assert_eq!(limiter.admit(home(2).map(Into::into)), Err(60));
    }

    #[test]
    fn requests_of_unknown_origin_are_limited_together() {
        let limiter = limiter(2, 1, 100);
        assert_eq!(limiter.admit(None), Ok(()));
        assert_eq!(limiter.admit(None), Ok(()));
        assert_eq!(limiter.admit(None), Err(60));
        assert_eq!(limiter.admit(Some(client(1))), Ok(()));
    }

    #[test]
    fn clients_with_a_full_allowance_are_forgotten() {
        let limiter = limiter(10, 60, 1_000);
        for n in 0..500 {
            assert_eq!(limiter.admit(Some(client(n))), Ok(()));
        }
        for _ in 0..9 {
            assert_eq!(limiter.admit(Some(client(1))), Ok(()));
        }
        assert_eq!(limiter.counters.len(), 500);
        limiter.clock.advance(Duration::from_secs(9));
        assert_eq!(limiter.admit(Some(client(1))), Ok(()));
        assert_eq!(limiter.counters.len(), 500, "not yet");
        limiter.clock.advance(Duration::from_secs(1));
        assert_eq!(limiter.admit(Some(client(999))), Ok(()));
        // The one that still owes, and the new one.
        assert_eq!(limiter.counters.len(), 2);
    }

    #[test]
    fn memory_is_bounded_and_everybody_stays_limited() {
        let limiter = limiter(1, 1, 50);
        for n in 0..20_000 {
            let _ = limiter.admit(Some(client(n)));
        }
        let shared = usize::try_from(SHARED_COUNTERS).expect("small");
        assert!(limiter.counters.len() <= 50 + shared);
        // Another address of somebody who did not fit is still limited.
        assert!(limiter.admit(Some(client(19_999))).is_err());
        // Once the crowd has left, clients get a counter of their own again.
        limiter.clock.advance(Duration::from_mins(2));
        assert_eq!(limiter.admit(Some(client(1))), Ok(()));
        assert_eq!(limiter.counters.len(), 1);
    }

    #[test]
    fn a_full_table_is_swept_sooner() {
        let limiter = limiter(1, 60, 2);
        assert_eq!(limiter.admit(Some(client(1))), Ok(()));
        assert_eq!(limiter.admit(Some(client(2))), Ok(()));
        // governor keeps a counter for one more interval than it must.
        limiter.clock.advance(Duration::from_millis(2_100));
        assert_eq!(limiter.admit(Some(client(3))), Ok(()));
        assert_eq!(limiter.counters.len(), 1);
    }

    #[test]
    fn a_panic_during_a_sweep_does_not_end_the_sweeps() {
        let limiter = limiter(1, 60, 100);
        assert_eq!(limiter.admit(Some(client(1))), Ok(()));
        let sweep = std::panic::AssertUnwindSafe(|| {
            let _swept = limiter.swept.lock();
            panic!("expected by this test");
        });
        std::panic::catch_unwind(sweep).expect_err("panics");
        limiter.clock.advance(Duration::from_mins(1));
        assert_eq!(limiter.admit(Some(client(2))), Ok(()));
        assert_eq!(limiter.counters.len(), 1, "swept");
    }

    #[test]
    fn limits_are_neither_zero_nor_absurd() {
        for (burst, per_minute) in [(0, 1), (1, 0), (MAX + 1, 1), (1, u32::MAX)] {
            assert_eq!(RateLimit::new(burst, per_minute), Err(InvalidRateLimit));
        }
        // The extremes do not overflow.
        for (burst, per_minute) in [(1, 1), (MAX, 1), (1, MAX), (MAX, MAX)] {
            assert_eq!(
                limiter(burst, per_minute, 10).admit(Some(client(1))),
                Ok(())
            );
        }
    }
}
