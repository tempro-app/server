use jiff::civil::{Time, Weekday, date, time};
use jiff::tz::TimeZone;
use uuid::Uuid;

use super::*;
use crate::availability::{BookingPolicy, BufferPolicy, ServiceTiming};
use crate::booking::CustomerPolicy;
use crate::business::{BusinessSettings, BusinessTimeZone, Currency, DisplayName, Locale, Slug};
use crate::email_preferences::EmailPreferences;
use crate::ids::{ServiceId, StaffId, TenantId};
use crate::schedule::DailyInterval;

const ONE: Uuid = Uuid::from_u128(1);
const TODAY: Date = date(2030, 3, 4);

fn mins(m: i64) -> SignedDuration {
    SignedDuration::from_mins(m)
}

fn service(duration: i64, buffer: i64, price_minor: u32) -> Service {
    Service {
        id: ServiceId::new(ONE),
        name: DisplayName::new("Haircut").expect("name"),
        timing: ServiceTiming::new(mins(duration), mins(buffer)).expect("timing"),
        price_minor,
        active: true,
    }
}

/// `count` intervals of one minute on `weekday`, and one on Monday.
fn schedule(weekday: Weekday, count: i8) -> WeeklySchedule {
    let at = |hour, minute| -> Time { time(hour, minute, 0, 0) };
    let mut schedule = WeeklySchedule::new();
    let mut add = |day, hour| {
        let interval = DailyInterval::new(at(hour, 0), at(hour, 1)).expect("interval");
        schedule.add_interval(day, interval).expect("added");
    };
    add(Weekday::Monday, 23);
    (0..count).for_each(|hour| add(weekday, hour));
    schedule
}

fn professional(shifts: WeeklySchedule) -> Professional {
    Professional {
        id: StaffId::new(ONE),
        name: DisplayName::new("Marta").expect("name"),
        active: true,
        services: std::collections::BTreeSet::new(),
        shifts,
    }
}

fn day_off(first: Date, last: Date) -> DayOff {
    DayOff {
        id: DayOffId::new(ONE),
        staff: None,
        days: DayRange::new(first, last).expect("days"),
        reason: None,
    }
}

#[test]
fn the_limits_of_a_service_are_inclusive() {
    for (service, expected) in [
        (service(1, 0, 0), Ok(())),
        (service(720, 240, 10_000_000), Ok(())),
        (service(721, 0, 0), Err(LimitError::DurationTooLong)),
        (service(720, 241, 0), Err(LimitError::BufferTooLong)),
        (service(1, 0, 10_000_001), Err(LimitError::PriceTooHigh)),
    ] {
        let context = format!("{service:?}");
        let add = ConfigurationChange::AddService(service.clone());
        assert_eq!(add.check(), expected, "{context}");
        let replace = ConfigurationChange::ReplaceService(service);
        assert_eq!(replace.check(), expected, "{context}");
    }
}

#[test]
fn a_weekday_has_a_limited_number_of_intervals() {
    let many = Err(LimitError::TooManyIntervals);
    for (weekday, count, expected) in [
        (Weekday::Sunday, 6, Ok(())),
        (Weekday::Sunday, 7, many),
        (Weekday::Wednesday, 7, many),
        // The one that is there already counts.
        (Weekday::Monday, 5, Ok(())),
        (Weekday::Monday, 6, many),
    ] {
        let schedule = schedule(weekday, count);
        let member = professional(schedule.clone());
        for change in [
            ConfigurationChange::ReplaceHours(schedule),
            ConfigurationChange::AddProfessional(member.clone()),
            ConfigurationChange::ReplaceProfessional(member),
        ] {
            assert_eq!(change.check(), expected, "{weekday:?} {count}");
        }
    }
    let closed = ConfigurationChange::ReplaceHours(WeeklySchedule::new());
    assert_eq!(closed.check(), Ok(()));
}

#[test]
fn a_day_off_has_a_year_at_most() {
    let check = |last| {
        let change = ConfigurationChange::AddDayOff {
            day_off: day_off(date(2031, 1, 1), last),
            now: Timestamp::UNIX_EPOCH,
        };
        change.check()
    };
    assert_eq!(check(date(2032, 1, 1)), Ok(()));
    assert_eq!(check(date(2032, 1, 2)), Err(LimitError::DayOffTooLong));
    let remove = ConfigurationChange::RemoveDayOff(DayOffId::new(ONE));
    assert_eq!(remove.check(), Ok(()));
}

#[test]
fn a_new_day_off_has_not_ended_and_is_not_too_far_ahead() {
    let check = |first, last| {
        let days = DayRange::new(first, last).expect("days");
        check_day_off_dates(&days, TODAY)
    };
    let (yesterday, begun) = (date(2030, 3, 3), date(2030, 2, 20));
    assert_eq!(check(TODAY, TODAY), Ok(()));
    assert_eq!(check(begun, TODAY), Ok(()));
    assert_eq!(check(begun, yesterday), Err(LimitError::DayOffEnded));
    // 1830 days later, and one more.
    let (far, farther) = (date(2035, 3, 8), date(2035, 3, 9));
    assert_eq!(check(far, far), Ok(()));
    assert_eq!(check(far, farther), Err(LimitError::DayOffTooFarAhead));
}

#[test]
fn each_collection_has_room_up_to_its_limit() {
    for (collection, max) in [
        (Collection::Services, 200),
        (Collection::Professionals, 100),
        (Collection::DaysOff, 500),
        (Collection::Members, 200),
    ] {
        assert_eq!(collection.max(), max);
        assert_eq!(collection.check_another(0), Ok(()));
        assert_eq!(collection.check_another(max - 1), Ok(()));
        let full = Err(LimitError::Full(collection));
        assert_eq!(collection.check_another(max), full);
        assert_eq!(collection.check_another(max + 1), full);
    }
}

#[test]
fn errors_describe_themselves() {
    for (error, message) in [
        (LimitError::DurationTooLong, "the service is too long"),
        (LimitError::DayOffEnded, "the day off is in the past"),
        (
            LimitError::SlotStepOutOfRange,
            "the slot step is too short or too long",
        ),
        (
            LimitError::Full(Collection::DaysOff),
            "the business has the maximum number of DaysOff already",
        ),
    ] {
        assert_eq!(error.to_string(), message);
    }
}

#[test]
fn a_day_off_is_pending_until_its_last_day_ends_where_the_business_is() {
    let policy = BookingPolicy::new(mins(15), mins(0), mins(60), BufferPolicy::MayExceedClosing);
    let ended = day_off(date(2030, 3, 1), date(2030, 3, 3));
    let last_day = day_off(date(2030, 3, 1), TODAY);
    let configuration = Configuration {
        version: 1,
        business: Business {
            tenant: TenantId::new(ONE),
            settings: BusinessSettings {
                slug: Slug::new("demo").expect("slug"),
                name: DisplayName::new("Demo").expect("name"),
                time_zone: BusinessTimeZone::new("Europe/Madrid").expect("zone"),
                currency: Currency::new("EUR").expect("currency"),
                locale: Locale::new("es-ES").expect("locale"),
                opening_hours: WeeklySchedule::new(),
                booking_policy: policy.expect("policy"),
                customer_policy: CustomerPolicy::new(mins(0), 2).expect("policy"),
                emails: EmailPreferences::default(),
            },
            services: Vec::new(),
            staff: Vec::new(),
            closed_days: Vec::new(),
        },
        days_off: vec![ended.clone(), last_day.clone()],
    };
    let midnight = TimeZone::get("Europe/Madrid")
        .expect("zone")
        .to_timestamp(TODAY.at(0, 0, 0, 0))
        .expect("instant");
    let pending = |now| configuration.pending_days_off(now).collect::<Vec<_>>();
    let just_before = midnight - mins(1);
    assert_eq!(pending(just_before), [&ended, &last_day]);
    assert_eq!(pending(midnight), [&last_day]);
}
