use jiff::civil::time;
use uuid::Uuid;

use super::*;
use crate::schedule::DailyInterval;

fn ts(s: &str) -> Timestamp {
    s.parse().expect("valid timestamp literal")
}

fn range(start: &str, end: &str) -> TimeRange {
    TimeRange::new(ts(start), ts(end)).expect("valid range literal")
}

#[test]
fn operations_and_statuses_have_stable_names() {
    assert_eq!(Operation::Book.as_str(), "book");
    assert_eq!(Operation::Reschedule.as_str(), "reschedule");
    assert_eq!(Operation::Cancel.as_str(), "cancel");
    assert_eq!(EntryStatus::Active.as_str(), "active");
    assert_eq!(EntryStatus::Cancelled.as_str(), "cancelled");
}

#[test]
fn callers_have_distinct_scopes() {
    let id = Uuid::from_u128(5);
    let user = Caller::Business(UserId::new(id)).scope();
    let customer = Caller::Customer(BookingId::new(id)).scope();
    assert_eq!(user, format!("business:{id}"));
    assert_eq!(customer, format!("customer:{id}"));
    assert_eq!(Caller::Anonymous.scope(), "anonymous");
    assert_ne!(user, customer);
}

#[test]
fn payload_hash_exposes_its_bytes() {
    assert_eq!(PayloadHash::new([9; 32]).as_bytes(), &[9; 32]);
}

#[test]
fn the_idempotency_ttl_is_a_day() {
    assert_eq!(IDEMPOTENCY_TTL, SignedDuration::from_hours(24));
}

#[test]
fn a_loaded_agenda_feeds_the_availability_engine() {
    let mut schedule = WeeklySchedule::new();
    schedule
        .add_interval(
            jiff::civil::Weekday::Monday,
            DailyInterval::new(time(9, 0, 0, 0), time(17, 0, 0, 0)).expect("interval"),
        )
        .expect("added");
    let block = range("2026-03-02T12:00:00Z", "2026-03-02T13:00:00Z");
    let appointment = Appointment::new(
        range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z"),
        ts("2026-03-02T09:40:00Z"),
    )
    .expect("appointment");
    let loaded = LoadedAgenda {
        appointments: vec![appointment],
        blocks: vec![block],
    };
    let day = jiff::civil::date(2026, 3, 9);
    let days_off = [crate::DayRange::new(day, day).expect("day")];
    let agenda = loaded.agenda(&schedule, &days_off);
    assert_eq!(agenda.days_off, &days_off);
    assert_eq!(agenda.appointments, &[appointment]);
    assert_eq!(agenda.blocks, &[block]);
    assert_eq!(agenda.schedule, &schedule);
    assert_eq!(LoadedAgenda::default().appointments.len(), 0);
}

#[test]
fn errors_describe_themselves() {
    let conflict = ConflictingAppointment {
        id: AppointmentId::new(Uuid::nil()),
        appointment: Appointment::new(
            range("2026-03-02T09:00:00Z", "2026-03-02T09:30:00Z"),
            ts("2026-03-02T09:30:00Z"),
        )
        .expect("appointment"),
    };
    let cases = [
        (
            StorageError::from(Rejection::Taken),
            "booking rejected: the time is already taken",
        ),
        (
            StorageError::PayloadMismatch,
            "the idempotency key was already used with a different payload",
        ),
        (
            StorageError::StaleConfiguration {
                expected: 1,
                current: 2,
            },
            "stale configuration of the professional (version 1, current 2)",
        ),
        (
            StorageError::StaleVersion,
            "the configuration of the business has changed",
        ),
        (
            StorageError::UnknownService,
            "unknown service of a professional",
        ),
        (
            StorageError::from(crate::LimitError::PriceTooHigh),
            "limit exceeded: the price is too high",
        ),
        (StorageError::NotFound, "not found"),
        (StorageError::NotActive, "the appointment is not active"),
        (
            StorageError::NoticeTooShort,
            "the minimum notice to change the booking has passed",
        ),
        (
            StorageError::PhoneLimitReached,
            "the phone already holds the maximum number of active bookings",
        ),
        (StorageError::SlugTaken, "the slug is not available"),
        (
            StorageError::OwnerExists,
            "the business already has an owner",
        ),
        (
            StorageError::AlreadyMember,
            "the email is already a member of the business",
        ),
        (
            StorageError::from(crate::TeamError::OwnerStays),
            "change to the members refused: the owner stays the owner",
        ),
        (
            StorageError::BlockConflict(vec![conflict]),
            "the range overlaps 1 active appointment(s)",
        ),
        (
            StorageError::Contention { attempts: 3 },
            "block merge gave up after 3 attempts",
        ),
        (
            StorageError::InvalidRequest("no candidates".into()),
            "invalid request: no candidates",
        ),
        (
            StorageError::Corrupt("bad row".into()),
            "corrupt stored data: bad row",
        ),
        (
            StorageError::Unavailable("busy".into()),
            "storage temporarily unavailable: busy",
        ),
        (
            StorageError::OutcomeUnknown("connection lost".into()),
            "unknown outcome of the commit: connection lost",
        ),
        (
            StorageError::Backend("down".into()),
            "storage backend failure: down",
        ),
    ];
    for (error, message) in cases {
        assert_eq!(error.to_string(), message);
    }
}

#[test]
fn a_refused_change_to_the_members_keeps_the_errors_others_share() {
    use crate::{Collection, LimitError, TeamError};
    let full = LimitError::Full(Collection::Members);
    for (error, expected) in [
        (TeamError::StaleVersion, StorageError::StaleVersion),
        (TeamError::AlreadyMember, StorageError::AlreadyMember),
        (TeamError::Limit(full), StorageError::LimitExceeded(full)),
        (
            TeamError::Forbidden,
            StorageError::Team(TeamError::Forbidden),
        ),
    ] {
        assert_eq!(StorageError::from(error), expected);
    }
}

#[test]
fn a_refused_transfer_keeps_the_error_others_share() {
    use crate::{Collection, LimitError, OwnershipError};
    let full = LimitError::Full(Collection::Members);
    let refused = StorageError::from(OwnershipError::Limit(full));
    assert_eq!(refused, StorageError::LimitExceeded(full));
    let refused = StorageError::from(OwnershipError::NoOwner);
    assert_eq!(refused, StorageError::Ownership(OwnershipError::NoOwner));
    let message = "transfer of the ownership refused: the business has no owner";
    assert_eq!(refused.to_string(), message);
}

#[test]
fn a_verification_token_is_only_shown_on_purpose() {
    let token = VerificationToken::new("proof-123".to_owned());
    assert_eq!(token.expose(), "proof-123");
    assert_eq!(format!("{token:?}"), "VerificationToken(redacted)");
}

#[test]
fn a_message_shows_only_its_job() {
    let message = EmailMessage {
        job: crate::ids::JobId::new(Uuid::from_u128(5)),
        to: crate::customer::EmailAddress::new("ana@mail.example").expect("email"),
        sender_name: "secret".to_owned(),
        subject: "secret".to_owned(),
        text: "secret".to_owned(),
        html: "secret".to_owned(),
        calendar: Some("secret".to_owned()),
    };
    let debug = format!("{message:?}");
    assert!(debug.contains("0005"), "{debug}");
    assert!(!debug.contains("secret"), "{debug}");
    assert!(!debug.contains("ana"), "{debug}");
}
