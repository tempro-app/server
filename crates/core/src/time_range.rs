//! [`TimeRange`]: a validated, half-open interval `[start, end)` between two instants.

use jiff::{SignedDuration, Timestamp};

/// Errors raised when constructing a [`TimeRange`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TimeRangeError {
    /// The end is not strictly after the start (zero or negative duration).
    #[error("time range end ({end}) must be strictly after its start ({start})")]
    EmptyOrInverted {
        /// Requested start.
        start: Timestamp,
        /// Requested end.
        end: Timestamp,
    },
}

/// A non-empty, half-open interval of time `[start, end)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TimeRange {
    start: Timestamp,
    end: Timestamp,
}

impl TimeRange {
    /// Creates a range covering `[start, end)`.
    ///
    /// # Errors
    /// Returns [`TimeRangeError::EmptyOrInverted`] when `end <= start`.
    pub fn new(start: Timestamp, end: Timestamp) -> Result<Self, TimeRangeError> {
        if end <= start {
            return Err(TimeRangeError::EmptyOrInverted { start, end });
        }
        Ok(Self { start, end })
    }

    /// Inclusive start.
    #[must_use]
    pub const fn start(&self) -> Timestamp {
        self.start
    }

    /// Exclusive end.
    #[must_use]
    pub const fn end(&self) -> Timestamp {
        self.end
    }

    /// Length of the range. Always strictly positive.
    #[must_use]
    pub fn duration(&self) -> SignedDuration {
        self.end.duration_since(self.start)
    }

    /// Whether both ranges share at least one instant.
    ///
    /// Adjacent ranges (`a.end == b.start`) do **not** overlap, so back-to-back
    /// bookings are allowed.
    #[must_use]
    pub fn overlaps(&self, other: &Self) -> bool {
        self.start < other.end && other.start < self.end
    }

    /// Whether `instant` falls inside `[start, end)`.
    #[must_use]
    pub fn contains(&self, instant: Timestamp) -> bool {
        self.start <= instant && instant < self.end
    }

    /// The instants shared by both ranges, or `None` when they do not overlap.
    ///
    /// Adjacent ranges share no instant, so their intersection is `None`.
    #[must_use]
    pub fn intersection(&self, other: &Self) -> Option<Self> {
        Self::new(self.start.max(other.start), self.end.min(other.end)).ok()
    }

    /// Whether every instant of `other` lies inside `self`.
    #[must_use]
    pub fn covers(&self, other: &Self) -> bool {
        self.start <= other.start && other.end <= self.end
    }

    /// This range, extended so that it ends no earlier than `end`.
    ///
    /// An `end` at or before the current end leaves the range unchanged.
    #[must_use]
    pub fn extend_to(&self, end: Timestamp) -> Self {
        Self {
            start: self.start,
            end: self.end.max(end),
        }
    }

    /// The union of both ranges when it is a single continuous range, or
    /// `None` when a gap separates them.
    ///
    /// Unlike [`TimeRange::overlaps`], adjacent ranges (`a.end == b.start`) do
    /// join: together they form one continuous stretch of time.
    #[must_use]
    pub fn contiguous_union(&self, other: &Self) -> Option<Self> {
        if self.start <= other.end && other.start <= self.end {
            Some(Self {
                start: self.start.min(other.start),
                end: self.end.max(other.end),
            })
        } else {
            None
        }
    }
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

    #[test]
    fn new_accepts_start_before_end() {
        let r = range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z");
        assert_eq!(r.start(), ts("2026-03-02T09:00:00Z"));
        assert_eq!(r.end(), ts("2026-03-02T09:30:00Z"));
    }

    #[test]
    fn new_rejects_zero_duration() {
        let t = ts("2026-03-02T09:00:00Z");
        assert_eq!(
            TimeRange::new(t, t),
            Err(TimeRangeError::EmptyOrInverted { start: t, end: t })
        );
    }

    #[test]
    fn new_rejects_negative_duration() {
        let start = ts("2026-03-02T10:00:00Z");
        let end = ts("2026-03-02T09:00:00Z");
        assert_eq!(
            TimeRange::new(start, end),
            Err(TimeRangeError::EmptyOrInverted { start, end })
        );
    }

    #[test]
    fn error_message_is_human_readable() {
        let t = ts("2026-03-02T09:00:00Z");
        let err = TimeRange::new(t, t).expect_err("must fail");
        assert_eq!(
            err.to_string(),
            "time range end (2026-03-02T09:00:00Z) must be strictly after its start (2026-03-02T09:00:00Z)"
        );
    }

    #[test]
    fn duration_is_end_minus_start() {
        let r = range("2026-03-02T09:00:00Z", "2026-03-02T09:45:00Z");
        assert_eq!(r.duration(), SignedDuration::from_mins(45));
    }

    #[test]
    fn overlapping_ranges_overlap() {
        let a = range("2026-03-02T09:00:00Z", "2026-03-02T10:00:00Z");
        let b = range("2026-03-02T09:30:00Z", "2026-03-02T10:30:00Z");
        assert!(a.overlaps(&b));
        assert!(b.overlaps(&a));
    }

    #[test]
    fn nested_ranges_overlap() {
        let outer = range("2026-03-02T09:00:00Z", "2026-03-02T12:00:00Z");
        let inner = range("2026-03-02T10:00:00Z", "2026-03-02T10:15:00Z");
        assert!(outer.overlaps(&inner));
        assert!(inner.overlaps(&outer));
    }

    #[test]
    fn identical_ranges_overlap() {
        let a = range("2026-03-02T09:00:00Z", "2026-03-02T10:00:00Z");
        assert!(a.overlaps(&a));
    }

    #[test]
    fn adjacent_ranges_do_not_overlap() {
        let a = range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z");
        let b = range("2026-03-02T09:30:00Z", "2026-03-02T10:00:00Z");
        assert!(!a.overlaps(&b));
        assert!(!b.overlaps(&a));
    }

    #[test]
    fn disjoint_ranges_do_not_overlap() {
        let a = range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z");
        let b = range("2026-03-02T11:00:00Z", "2026-03-02T12:00:00Z");
        assert!(!a.overlaps(&b));
        assert!(!b.overlaps(&a));
    }

    #[test]
    fn contains_start_but_not_end() {
        let r = range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z");
        assert!(r.contains(ts("2026-03-02T09:00:00Z")));
        assert!(r.contains(ts("2026-03-02T09:29:59.999999999Z")));
        assert!(!r.contains(ts("2026-03-02T09:30:00Z")));
        assert!(!r.contains(ts("2026-03-02T08:59:59Z")));
    }

    #[test]
    fn intersection_of_overlapping_ranges_is_the_shared_part() {
        let a = range("2026-03-02T09:00:00Z", "2026-03-02T10:00:00Z");
        let b = range("2026-03-02T09:30:00Z", "2026-03-02T10:30:00Z");
        let shared = range("2026-03-02T09:30:00Z", "2026-03-02T10:00:00Z");
        assert_eq!(a.intersection(&b), Some(shared));
        assert_eq!(b.intersection(&a), Some(shared));
    }

    #[test]
    fn intersection_with_a_nested_range_is_the_inner_range() {
        let outer = range("2026-03-02T09:00:00Z", "2026-03-02T12:00:00Z");
        let inner = range("2026-03-02T10:00:00Z", "2026-03-02T10:15:00Z");
        assert_eq!(outer.intersection(&inner), Some(inner));
        assert_eq!(inner.intersection(&outer), Some(inner));
    }

    #[test]
    fn adjacent_ranges_have_no_intersection() {
        let a = range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z");
        let b = range("2026-03-02T09:30:00Z", "2026-03-02T10:00:00Z");
        assert_eq!(a.intersection(&b), None);
        assert_eq!(b.intersection(&a), None);
    }

    #[test]
    fn disjoint_ranges_have_no_intersection() {
        let a = range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z");
        let b = range("2026-03-02T11:00:00Z", "2026-03-02T12:00:00Z");
        assert_eq!(a.intersection(&b), None);
    }

    #[test]
    fn contiguous_union_of_overlapping_ranges_spans_both() {
        let a = range("2026-03-02T09:00:00Z", "2026-03-02T10:00:00Z");
        let b = range("2026-03-02T09:30:00Z", "2026-03-02T10:30:00Z");
        let span = range("2026-03-02T09:00:00Z", "2026-03-02T10:30:00Z");
        assert_eq!(a.contiguous_union(&b), Some(span));
        assert_eq!(b.contiguous_union(&a), Some(span));
    }

    #[test]
    fn contiguous_union_of_adjacent_ranges_spans_both() {
        let a = range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z");
        let b = range("2026-03-02T09:30:00Z", "2026-03-02T10:00:00Z");
        let span = range("2026-03-02T09:00:00Z", "2026-03-02T10:00:00Z");
        assert_eq!(a.contiguous_union(&b), Some(span));
        assert_eq!(b.contiguous_union(&a), Some(span));
    }

    #[test]
    fn contiguous_union_with_a_nested_range_is_the_outer_range() {
        let outer = range("2026-03-02T09:00:00Z", "2026-03-02T12:00:00Z");
        let inner = range("2026-03-02T10:00:00Z", "2026-03-02T10:15:00Z");
        assert_eq!(outer.contiguous_union(&inner), Some(outer));
        assert_eq!(inner.contiguous_union(&outer), Some(outer));
    }

    #[test]
    fn ranges_separated_by_a_gap_have_no_contiguous_union() {
        let a = range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z");
        let b = range("2026-03-02T09:30:00.000000001Z", "2026-03-02T10:00:00Z");
        assert_eq!(a.contiguous_union(&b), None);
        assert_eq!(b.contiguous_union(&a), None);
    }

    #[test]
    fn a_range_covers_itself_and_the_ranges_inside_it() {
        let outer = range("2026-03-02T09:00:00Z", "2026-03-02T12:00:00Z");
        assert!(outer.covers(&outer));
        assert!(outer.covers(&range("2026-03-02T09:00:00Z", "2026-03-02T09:01:00Z")));
        assert!(outer.covers(&range("2026-03-02T11:59:00Z", "2026-03-02T12:00:00Z")));
    }

    #[test]
    fn a_range_does_not_cover_ranges_sticking_out_of_it() {
        let outer = range("2026-03-02T09:00:00Z", "2026-03-02T12:00:00Z");
        assert!(!outer.covers(&range("2026-03-02T08:59:00Z", "2026-03-02T10:00:00Z")));
        assert!(!outer.covers(&range("2026-03-02T11:00:00Z", "2026-03-02T12:00:01Z")));
        assert!(!outer.covers(&range("2026-03-02T13:00:00Z", "2026-03-02T14:00:00Z")));
    }

    #[test]
    fn extend_to_a_later_instant_moves_the_end() {
        let r = range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z");
        assert_eq!(
            r.extend_to(ts("2026-03-02T09:45:00Z")),
            range("2026-03-02T09:00:00Z", "2026-03-02T09:45:00Z")
        );
    }

    #[test]
    fn extend_to_an_earlier_instant_keeps_the_range() {
        let r = range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z");
        assert_eq!(r.extend_to(ts("2026-03-02T09:30:00Z")), r);
        assert_eq!(r.extend_to(ts("2026-03-02T08:00:00Z")), r);
    }

    fn arb_range() -> impl Strategy<Value = TimeRange> {
        // Seconds around 2020..2040, positive length up to one day.
        (1_577_836_800_i64..2_208_988_800, 1_i64..86_400).prop_map(|(start, len)| {
            let start = Timestamp::from_second(start).expect("in range");
            let end = Timestamp::from_second(start.as_second() + len).expect("in range");
            TimeRange::new(start, end).expect("positive length")
        })
    }

    proptest! {

        #[test]
        fn contiguous_union_exists_iff_ranges_touch(a in arb_range(), b in arb_range()) {
            let touch = a.overlaps(&b) || a.end() == b.start() || b.end() == a.start();
            prop_assert_eq!(a.contiguous_union(&b).is_some(), touch);
        }

        #[test]
        fn contiguous_union_covers_exactly_both_ranges(a in arb_range(), b in arb_range()) {
            if let Some(span) = a.contiguous_union(&b) {
                prop_assert_eq!(span.start(), a.start().min(b.start()));
                prop_assert_eq!(span.end(), a.end().max(b.end()));
                prop_assert_eq!(a.contiguous_union(&b), b.contiguous_union(&a));
            }
        }
        #[test]
        fn overlap_is_symmetric(a in arb_range(), b in arb_range()) {
            prop_assert_eq!(a.overlaps(&b), b.overlaps(&a));
        }

        #[test]
        fn overlap_matches_shared_instant(a in arb_range(), b in arb_range()) {
            let later_start = a.start().max(b.start());
            let shares_instant = a.contains(later_start) && b.contains(later_start);
            prop_assert_eq!(a.overlaps(&b), shares_instant);
        }

        #[test]
        fn duration_is_always_positive(r in arb_range()) {
            prop_assert!(r.duration() > SignedDuration::ZERO);
        }

        #[test]
        fn covers_means_every_instant_is_contained(a in arb_range(), b in arb_range()) {
            let last = b.end().checked_sub(SignedDuration::from_nanos(1)).expect("in range");
            prop_assert_eq!(a.covers(&b), a.contains(b.start()) && a.contains(last));
        }

        #[test]
        fn intersection_exists_iff_ranges_overlap(a in arb_range(), b in arb_range()) {
            prop_assert_eq!(a.intersection(&b).is_some(), a.overlaps(&b));
        }

        #[test]
        fn intersection_lies_inside_both_ranges(a in arb_range(), b in arb_range()) {
            if let Some(shared) = a.intersection(&b) {
                prop_assert!(a.start() <= shared.start() && shared.end() <= a.end());
                prop_assert!(b.start() <= shared.start() && shared.end() <= b.end());
                prop_assert_eq!(a.intersection(&b), b.intersection(&a));
            }
        }
    }
}
