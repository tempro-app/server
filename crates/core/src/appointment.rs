//! [`Appointment`]: the time a booking keeps a professional busy.
//!
//! An appointment snapshots the values applied when it was booked: the
//! service range `[start, service_end)` and the end of the time it blocks,
//! `blocked_until` (service plus the service's buffer). All three are whole
//! minutes. Later changes to the service duration, its buffer or the business
//! policy never change existing appointments.
//!
//! [`Appointment::conflicts_with`] is **the** double-booking rule: two active
//! appointments of the same professional conflict when their blocked ranges
//! overlap. Storage adapters enforce exactly this predicate transactionally
//! (see `docs/ARCHITECTURE.md`); it does not depend on any slot grid.

use jiff::{SignedDuration, Timestamp};

use crate::time_range::TimeRange;

/// Errors raised when constructing an [`Appointment`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AppointmentError {
    /// The blocked range would end before the service does.
    #[error(
        "blocked range end ({blocked_until}) must not be before the service end ({service_end})"
    )]
    BlockedUntilBeforeServiceEnd {
        /// End of the service.
        service_end: Timestamp,
        /// Requested end of the blocked range.
        blocked_until: Timestamp,
    },
    /// A bound (start, service end or blocked range end) has seconds or
    /// sub-second digits.
    #[error("appointment bounds must be whole minutes, got {0}")]
    NotWholeMinute(Timestamp),
}

/// A booked service and the time it keeps the professional busy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Appointment {
    service: TimeRange,
    blocked: TimeRange,
}

impl Appointment {
    /// Rebuilds an appointment from its persisted snapshot: the service range
    /// and the end of the blocked range.
    ///
    /// # Errors
    /// - [`AppointmentError::BlockedUntilBeforeServiceEnd`] when
    ///   `blocked_until < service.end()`.
    /// - [`AppointmentError::NotWholeMinute`] naming the first bound that is
    ///   not a whole minute. Bounds must be whole minutes, as every instant
    ///   the availability engine produces is.
    pub fn new(service: TimeRange, blocked_until: Timestamp) -> Result<Self, AppointmentError> {
        if blocked_until < service.end() {
            return Err(AppointmentError::BlockedUntilBeforeServiceEnd {
                service_end: service.end(),
                blocked_until,
            });
        }
        if let Some(&bound) = [service.start(), service.end(), blocked_until]
            .iter()
            .find(|bound| !is_whole_minute(**bound))
        {
            return Err(AppointmentError::NotWholeMinute(bound));
        }
        Ok(Self::from_parts(service, blocked_until))
    }

    /// Builds an appointment whose `blocked_until` is already known to be at
    /// or after the service end.
    ///
    /// Skips the whole-minute check of [`Appointment::new`]: the engine's
    /// bounds are whole minutes because the grid anchor is a wall-clock
    /// minute resolved with a whole-minute UTC offset (every current IANA
    /// offset). A time zone with a seconds offset would break that.
    pub(crate) fn from_parts(service: TimeRange, blocked_until: Timestamp) -> Self {
        Self {
            service,
            blocked: service.extend_to(blocked_until),
        }
    }

    /// Start of the service.
    #[must_use]
    pub const fn start(&self) -> Timestamp {
        self.service.start()
    }

    /// `[start, service_end)`: when the service takes place.
    #[must_use]
    pub const fn service_range(&self) -> TimeRange {
        self.service
    }

    /// `[start, blocked_until)`: the service plus the buffer reserved after it.
    #[must_use]
    pub const fn blocked_range(&self) -> TimeRange {
        self.blocked
    }

    /// Buffer reserved after the service.
    #[must_use]
    pub fn buffer_after(&self) -> SignedDuration {
        self.blocked.end().duration_since(self.service.end())
    }

    /// Whether both appointments cannot coexist for the same professional:
    /// their blocked ranges overlap. Back-to-back appointments (one blocked
    /// range ending exactly when the other starts) do not conflict.
    #[must_use]
    pub fn conflicts_with(&self, other: &Self) -> bool {
        self.blocked.overlaps(&other.blocked)
    }
}

fn is_whole_minute(instant: Timestamp) -> bool {
    instant.as_second() % 60 == 0 && instant.subsec_nanosecond() == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn ts(s: &str) -> Timestamp {
        s.parse().expect("valid timestamp literal")
    }

    fn range(start: &str, end: &str) -> TimeRange {
        TimeRange::new(ts(start), ts(end)).expect("valid range literal")
    }

    fn appointment(start: &str, service_end: &str, blocked_until: &str) -> Appointment {
        Appointment::new(range(start, service_end), ts(blocked_until)).expect("valid appointment")
    }

    #[test]
    fn exposes_its_snapshot() {
        let a = appointment(
            "2026-03-02T09:00:00Z",
            "2026-03-02T09:30:00Z",
            "2026-03-02T09:40:00Z",
        );
        assert_eq!(a.start(), ts("2026-03-02T09:00:00Z"));
        assert_eq!(
            a.service_range(),
            range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z")
        );
        assert_eq!(
            a.blocked_range(),
            range("2026-03-02T09:00:00Z", "2026-03-02T09:40:00Z")
        );
        assert_eq!(a.buffer_after(), SignedDuration::from_mins(10));
    }

    #[test]
    fn may_have_no_buffer() {
        let a = appointment(
            "2026-03-02T09:00:00Z",
            "2026-03-02T09:30:00Z",
            "2026-03-02T09:30:00Z",
        );
        assert_eq!(a.blocked_range(), a.service_range());
        assert_eq!(a.buffer_after(), SignedDuration::ZERO);
    }

    #[test]
    fn rejects_a_blocked_range_shorter_than_the_service() {
        let service = range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z");
        let blocked_until = ts("2026-03-02T09:29:00Z");
        let err = Appointment::new(service, blocked_until).expect_err("must fail");
        assert_eq!(
            err,
            AppointmentError::BlockedUntilBeforeServiceEnd {
                service_end: service.end(),
                blocked_until,
            }
        );
        assert_eq!(
            err.to_string(),
            "blocked range end (2026-03-02T09:29:00Z) must not be before the service end (2026-03-02T09:30:00Z)"
        );
    }

    #[test]
    fn rejects_bounds_that_are_not_whole_minutes() {
        // Regression: `[09:00:00.5, 09:00:01)` used to be accepted.
        let cases = [
            (
                range("2026-03-02T09:00:00.5Z", "2026-03-02T09:01:00Z"),
                ts("2026-03-02T09:01:00Z"),
                ts("2026-03-02T09:00:00.5Z"),
            ),
            (
                range("2026-03-02T09:00:00Z", "2026-03-02T09:00:30Z"),
                ts("2026-03-02T09:01:00Z"),
                ts("2026-03-02T09:00:30Z"),
            ),
            (
                range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z"),
                ts("2026-03-02T09:30:00.000000001Z"),
                ts("2026-03-02T09:30:00.000000001Z"),
            ),
        ];
        for (service, blocked_until, offending) in cases {
            assert_eq!(
                Appointment::new(service, blocked_until),
                Err(AppointmentError::NotWholeMinute(offending))
            );
        }
        assert_eq!(
            AppointmentError::NotWholeMinute(ts("2026-03-02T09:00:30Z")).to_string(),
            "appointment bounds must be whole minutes, got 2026-03-02T09:00:30Z"
        );
    }

    #[test]
    fn the_buffer_of_one_appointment_conflicts_with_the_next() {
        let first = appointment(
            "2026-03-02T09:00:00Z",
            "2026-03-02T09:30:00Z",
            "2026-03-02T09:40:00Z",
        );
        let next = appointment(
            "2026-03-02T09:35:00Z",
            "2026-03-02T10:00:00Z",
            "2026-03-02T10:00:00Z",
        );
        assert!(first.conflicts_with(&next));
        assert!(next.conflicts_with(&first));
    }

    #[test]
    fn back_to_back_appointments_do_not_conflict() {
        let first = appointment(
            "2026-03-02T09:00:00Z",
            "2026-03-02T09:30:00Z",
            "2026-03-02T09:40:00Z",
        );
        let next = appointment(
            "2026-03-02T09:40:00Z",
            "2026-03-02T10:00:00Z",
            "2026-03-02T10:00:00Z",
        );
        assert!(!first.conflicts_with(&next));
        assert!(!next.conflicts_with(&first));
    }

    #[test]
    fn appointments_on_different_grids_still_conflict() {
        // 30 minutes at 09:15 (15 minute grid) and 30 minutes at 09:20
        // (20 minute grid) share no grid row but do overlap.
        let a = appointment(
            "2026-03-02T09:15:00Z",
            "2026-03-02T09:45:00Z",
            "2026-03-02T09:45:00Z",
        );
        let b = appointment(
            "2026-03-02T09:20:00Z",
            "2026-03-02T09:50:00Z",
            "2026-03-02T09:50:00Z",
        );
        assert!(a.conflicts_with(&b));
    }

    /// Model of the persistence guard every storage adapter must implement:
    /// an insert is accepted iff no active appointment of the same tenant and
    /// professional has an overlapping blocked range.
    #[derive(Debug, Default)]
    struct GuardedStore {
        rows: Vec<(u8, u8, Appointment)>,
    }

    impl GuardedStore {
        fn insert(&mut self, tenant: u8, professional: u8, new: Appointment) -> bool {
            let taken = self
                .rows
                .iter()
                .any(|&(t, p, a)| t == tenant && p == professional && a.conflicts_with(&new));
            if !taken {
                self.rows.push((tenant, professional, new));
            }
            !taken
        }
    }

    /// (tenant, professional, start minute, duration, buffer): any grid, any service.
    fn arb_attempt() -> impl Strategy<Value = (u8, u8, i64, i64, i64)> {
        (0_u8..2, 0_u8..2, 0_i64..600, 1_i64..=120, 0_i64..=30)
    }

    fn at_minute(minute: i64) -> Timestamp {
        ts("2026-03-02T08:00:00Z")
            .checked_add(SignedDuration::from_mins(minute))
            .expect("in range")
    }

    fn appointment_at(start: i64, duration: i64, buffer: i64) -> Appointment {
        let service = TimeRange::new(at_minute(start), at_minute(start + duration))
            .expect("positive duration");
        Appointment::new(service, at_minute(start + duration + buffer)).expect("valid")
    }

    proptest! {
        #[test]
        fn conflict_is_overlap_of_blocked_ranges(
            a in (0_i64..600, 1_i64..=120, 0_i64..=30),
            b in (0_i64..600, 1_i64..=120, 0_i64..=30),
        ) {
            let x = appointment_at(a.0, a.1, a.2);
            let y = appointment_at(b.0, b.1, b.2);
            let overlap = a.0 < b.0 + b.1 + b.2 && b.0 < a.0 + a.1 + a.2;
            prop_assert_eq!(x.conflicts_with(&y), overlap);
            prop_assert_eq!(y.conflicts_with(&x), overlap);
        }

        #[test]
        fn the_persistence_guard_never_admits_overlapping_appointments(
            attempts in prop::collection::vec(arb_attempt(), 1..40),
        ) {
            let mut store = GuardedStore::default();
            for (tenant, professional, start, duration, buffer) in attempts {
                let new = appointment_at(start, duration, buffer);
                let others_in_tenant: Vec<_> = store
                    .rows
                    .iter()
                    .filter(|&&(t, p, _)| t == tenant && p == professional)
                    .map(|&(_, _, a)| a)
                    .collect();
                let accepted = store.insert(tenant, professional, new);
                // Only a conflict inside the same tenant and professional rejects.
                prop_assert_eq!(accepted, others_in_tenant.iter().all(|a| !a.conflicts_with(&new)));
            }
            for (i, &(t1, p1, a1)) in store.rows.iter().enumerate() {
                for &(t2, p2, a2) in &store.rows[i + 1..] {
                    if t1 == t2 && p1 == p2 {
                        prop_assert!(!a1.blocked_range().overlaps(&a2.blocked_range()));
                    }
                }
            }
        }
    }
}
