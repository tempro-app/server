//! Validated inputs of the availability engine: what a service needs
//! ([`ServiceTiming`]) and how a business accepts bookings ([`BookingPolicy`]).

use jiff::SignedDuration;

/// Errors raised when constructing a [`ServiceTiming`] or a [`BookingPolicy`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RuleError {
    /// The service duration is not a positive whole number of minutes.
    #[error("service duration ({0}) must be a positive whole number of minutes")]
    InvalidDuration(SignedDuration),
    /// The buffer after the service is negative or has seconds.
    #[error("buffer after the service ({0}) must be zero or a whole number of minutes")]
    InvalidBuffer(SignedDuration),
    /// The slot step is not a whole number of minutes of at least one minute.
    #[error("slot step ({0}) must be a whole number of minutes, at least one")]
    InvalidStep(SignedDuration),
    /// The minimum advance notice is negative.
    #[error("minimum advance notice ({0}) must not be negative")]
    NegativeMinAdvance(SignedDuration),
    /// The maximum booking window ends before the minimum advance notice.
    #[error(
        "maximum advance ({max_advance}) must not be shorter than the minimum advance ({min_advance})"
    )]
    MaxAdvanceBeforeMinAdvance {
        /// Requested minimum advance notice.
        min_advance: SignedDuration,
        /// Requested maximum booking window.
        max_advance: SignedDuration,
    },
}

/// How long a service keeps a professional busy.
///
/// Both values are whole minutes, so every start and end the engine offers
/// stays on whole minutes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ServiceTiming {
    duration: SignedDuration,
    buffer_after: SignedDuration,
}

impl ServiceTiming {
    /// Creates the timing of a service.
    ///
    /// - `duration`: length of the service, a positive whole number of minutes.
    /// - `buffer_after`: free time required after the service (cleaning,
    ///   preparation), zero or a whole number of minutes.
    ///
    /// # Errors
    /// [`RuleError::InvalidDuration`] or [`RuleError::InvalidBuffer`].
    pub fn new(duration: SignedDuration, buffer_after: SignedDuration) -> Result<Self, RuleError> {
        if !duration.is_positive() || !is_whole_minutes(duration) {
            return Err(RuleError::InvalidDuration(duration));
        }
        if buffer_after.is_negative() || !is_whole_minutes(buffer_after) {
            return Err(RuleError::InvalidBuffer(buffer_after));
        }
        Ok(Self {
            duration,
            buffer_after,
        })
    }

    /// Length of the service.
    #[must_use]
    pub const fn duration(&self) -> SignedDuration {
        self.duration
    }

    /// Free time required after the service.
    #[must_use]
    pub const fn buffer_after(&self) -> SignedDuration {
        self.buffer_after
    }
}

/// Whether the buffer after a service must also fit in working time.
///
/// In both modes the **service itself** always ends within working time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BufferPolicy {
    /// The buffer must end within the working range that contains the
    /// service: the last start of the day leaves room for the buffer.
    WithinWorkingHours,
    /// The buffer may run past the end of the working range that contains
    /// the service into time nobody works (closing time, the end of a shift,
    /// a break). It is still reserved in full: the appointment's blocked
    /// range is never shortened, so the buffer must not overlap a block or
    /// another appointment.
    MayExceedClosing,
}

/// How a business accepts bookings, shared by all its services and professionals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BookingPolicy {
    step: SignedDuration,
    min_advance: SignedDuration,
    max_advance: SignedDuration,
    buffer_policy: BufferPolicy,
}

impl BookingPolicy {
    /// Creates a booking policy.
    ///
    /// - `step`: spacing of the offered starts, a whole number of minutes,
    ///   at least one.
    /// - `min_advance`: minimum notice between now and a start, zero or more.
    /// - `max_advance`: how far ahead a start may be, at least `min_advance`.
    /// - `buffer_policy`: see [`BufferPolicy`].
    ///
    /// # Errors
    /// The [`RuleError`] variant naming the first invalid parameter.
    pub fn new(
        step: SignedDuration,
        min_advance: SignedDuration,
        max_advance: SignedDuration,
        buffer_policy: BufferPolicy,
    ) -> Result<Self, RuleError> {
        if !step.is_positive() || !is_whole_minutes(step) {
            return Err(RuleError::InvalidStep(step));
        }
        if min_advance.is_negative() {
            return Err(RuleError::NegativeMinAdvance(min_advance));
        }
        if max_advance < min_advance {
            return Err(RuleError::MaxAdvanceBeforeMinAdvance {
                min_advance,
                max_advance,
            });
        }
        Ok(Self {
            step,
            min_advance,
            max_advance,
            buffer_policy,
        })
    }

    /// Spacing of the offered starts.
    #[must_use]
    pub const fn step(&self) -> SignedDuration {
        self.step
    }

    /// Minimum notice between now and a start.
    #[must_use]
    pub const fn min_advance(&self) -> SignedDuration {
        self.min_advance
    }

    /// Maximum distance between now and a start.
    #[must_use]
    pub const fn max_advance(&self) -> SignedDuration {
        self.max_advance
    }

    /// Whether the buffer must fit in working time.
    #[must_use]
    pub const fn buffer_policy(&self) -> BufferPolicy {
        self.buffer_policy
    }
}

fn is_whole_minutes(duration: SignedDuration) -> bool {
    duration.subsec_nanos() == 0 && duration.as_secs() % 60 == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mins(m: i64) -> SignedDuration {
        SignedDuration::from_mins(m)
    }

    fn policy(
        step: SignedDuration,
        min_advance: SignedDuration,
        max_advance: SignedDuration,
    ) -> Result<BookingPolicy, RuleError> {
        BookingPolicy::new(
            step,
            min_advance,
            max_advance,
            BufferPolicy::MayExceedClosing,
        )
    }

    #[test]
    fn service_timing_exposes_its_parameters() {
        let t = ServiceTiming::new(mins(30), mins(10)).expect("valid");
        assert_eq!(t.duration(), mins(30));
        assert_eq!(t.buffer_after(), mins(10));
    }

    #[test]
    fn service_timing_accepts_one_minute_and_no_buffer() {
        assert!(ServiceTiming::new(mins(1), SignedDuration::ZERO).is_ok());
    }

    #[test]
    fn service_timing_rejects_non_positive_durations() {
        for d in [mins(0), mins(-30)] {
            assert_eq!(
                ServiceTiming::new(d, mins(0)),
                Err(RuleError::InvalidDuration(d))
            );
        }
    }

    #[test]
    fn service_timing_rejects_durations_with_seconds() {
        for d in [
            SignedDuration::from_secs(90),
            SignedDuration::from_secs(59),
            SignedDuration::new(60, 1),
        ] {
            assert_eq!(
                ServiceTiming::new(d, mins(0)),
                Err(RuleError::InvalidDuration(d))
            );
        }
    }

    #[test]
    fn service_timing_rejects_negative_or_fractional_buffers() {
        for b in [
            mins(-5),
            SignedDuration::from_secs(30),
            SignedDuration::new(0, 1),
        ] {
            assert_eq!(
                ServiceTiming::new(mins(30), b),
                Err(RuleError::InvalidBuffer(b))
            );
        }
    }

    #[test]
    fn policy_exposes_its_parameters() {
        let p = BookingPolicy::new(
            mins(15),
            mins(60),
            mins(1440),
            BufferPolicy::WithinWorkingHours,
        )
        .expect("valid");
        assert_eq!(p.step(), mins(15));
        assert_eq!(p.min_advance(), mins(60));
        assert_eq!(p.max_advance(), mins(1440));
        assert_eq!(p.buffer_policy(), BufferPolicy::WithinWorkingHours);
    }

    #[test]
    fn policy_accepts_boundary_values() {
        assert!(policy(mins(1), SignedDuration::ZERO, SignedDuration::ZERO).is_ok());
        assert!(policy(mins(1), mins(60), mins(60)).is_ok());
    }

    #[test]
    fn policy_rejects_steps_that_are_not_positive_whole_minutes() {
        for step in [
            mins(0),
            mins(-15),
            SignedDuration::from_secs(59),
            SignedDuration::from_secs(61),
            SignedDuration::new(300, 1),
        ] {
            assert_eq!(
                policy(step, mins(0), mins(60)),
                Err(RuleError::InvalidStep(step))
            );
        }
    }

    #[test]
    fn policy_rejects_negative_min_advance() {
        assert_eq!(
            policy(mins(15), mins(-1), mins(60)),
            Err(RuleError::NegativeMinAdvance(mins(-1)))
        );
    }

    #[test]
    fn policy_rejects_max_advance_shorter_than_min_advance() {
        assert_eq!(
            policy(mins(15), mins(60), mins(59)),
            Err(RuleError::MaxAdvanceBeforeMinAdvance {
                min_advance: mins(60),
                max_advance: mins(59),
            })
        );
    }

    #[test]
    fn error_messages_are_human_readable() {
        let cases = [
            (
                RuleError::InvalidDuration(mins(0)),
                "service duration (PT0S) must be a positive whole number of minutes",
            ),
            (
                RuleError::InvalidBuffer(mins(-5)),
                "buffer after the service (-PT5M) must be zero or a whole number of minutes",
            ),
            (
                RuleError::InvalidStep(mins(0)),
                "slot step (PT0S) must be a whole number of minutes, at least one",
            ),
            (
                RuleError::NegativeMinAdvance(mins(-1)),
                "minimum advance notice (-PT1M) must not be negative",
            ),
            (
                RuleError::MaxAdvanceBeforeMinAdvance {
                    min_advance: mins(60),
                    max_advance: mins(59),
                },
                "maximum advance (PT59M) must not be shorter than the minimum advance (PT1H)",
            ),
        ];
        for (err, message) in cases {
            assert_eq!(err.to_string(), message);
        }
    }
}
