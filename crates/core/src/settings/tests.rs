use jiff::SignedDuration;

use super::*;
use crate::availability::BufferPolicy;
use crate::business::{BusinessTimeZone, Currency, Slug};
use crate::email_preferences::ReminderLead;
use crate::schedule::WeeklySchedule;

const DAY: i64 = 24 * 60;

fn mins(m: i64) -> SignedDuration {
    SignedDuration::from_mins(m)
}

fn booking(step: i64, min_advance: i64, max_advance: i64) -> BookingPolicy {
    BookingPolicy::new(
        mins(step),
        mins(min_advance),
        mins(max_advance),
        BufferPolicy::MayExceedClosing,
    )
    .expect("policy")
}

fn customer(notice: i64, per_phone: u32) -> CustomerPolicy {
    CustomerPolicy::new(mins(notice), per_phone).expect("policy")
}

fn stored() -> BusinessSettings {
    BusinessSettings {
        slug: Slug::new("demo").expect("slug"),
        name: DisplayName::new("Demo").expect("name"),
        time_zone: BusinessTimeZone::new("Europe/Madrid").expect("zone"),
        currency: Currency::new("EUR").expect("currency"),
        locale: Locale::new("es-ES").expect("locale"),
        opening_hours: WeeklySchedule::new(),
        booking_policy: booking(15, 60, 60 * DAY),
        customer_policy: customer(120, 2),
        emails: EmailPreferences::default(),
    }
}

/// What leaves [`stored`] as it is.
fn same() -> SettingsChange {
    let stored = stored();
    SettingsChange {
        name: stored.name,
        locale: stored.locale,
        booking_policy: stored.booking_policy,
        customer_policy: stored.customer_policy,
        emails: stored.emails,
    }
}

#[test]
fn the_limits_are_inclusive() {
    let year = 366 * DAY;
    let step = Err(LimitError::SlotStepOutOfRange);
    let advance = Err(LimitError::AdvanceTooLong);
    for (policy, expected) in [
        (booking(5, 0, 0), Ok(())),
        (booking(240, year, year), Ok(())),
        (booking(4, 0, DAY), step),
        (booking(1, 0, DAY), step),
        (booking(241, 0, DAY), step),
        (booking(15, 0, year + 1), advance),
        (booking(15, year + 1, year + 1), advance),
    ] {
        let change = SettingsChange {
            booking_policy: policy,
            ..same()
        };
        assert_eq!(change.check(), expected, "{policy:?}");
    }
    for (policy, expected) in [
        (customer(0, 1), Ok(())),
        (customer(year, 50), Ok(())),
        (customer(year + 1, 1), Err(LimitError::NoticeTooLong)),
        (customer(0, 51), Err(LimitError::PhoneLimitTooHigh)),
    ] {
        let change = SettingsChange {
            customer_policy: policy,
            ..same()
        };
        assert_eq!(change.check(), expected, "{policy:?}");
    }
}

#[test]
fn only_the_policies_affect_the_bookings_under_way() {
    let presentation = SettingsChange {
        name: DisplayName::new("Other").expect("name"),
        locale: Locale::new("en-GB").expect("locale"),
        emails: EmailPreferences {
            confirmation: true,
            reminder: ReminderLead::new(3).ok(),
            ..EmailPreferences::default()
        },
        ..same()
    };
    assert!(!same().affects_bookings(&stored()));
    assert!(!presentation.affects_bookings(&stored()));
    let stricter = SettingsChange {
        booking_policy: booking(15, 61, 60 * DAY),
        ..same()
    };
    let shorter = SettingsChange {
        customer_policy: customer(120, 1),
        ..same()
    };
    assert!(stricter.affects_bookings(&stored()));
    assert!(shorter.affects_bookings(&stored()));
}

#[test]
fn a_change_replaces_what_is_editable_and_nothing_else() {
    let change = SettingsChange {
        name: DisplayName::new("Other").expect("name"),
        locale: Locale::new("en-GB").expect("locale"),
        booking_policy: booking(30, 0, DAY),
        customer_policy: customer(0, 5),
        emails: EmailPreferences {
            cancelled: true,
            ..EmailPreferences::default()
        },
    };
    let expected = BusinessSettings {
        name: change.name.clone(),
        locale: change.locale.clone(),
        booking_policy: change.booking_policy,
        customer_policy: change.customer_policy,
        emails: change.emails,
        ..stored()
    };
    assert_eq!(change.apply_to(stored()), expected);
    assert_eq!(same().apply_to(stored()), stored());
}
