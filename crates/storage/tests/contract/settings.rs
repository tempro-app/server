//! Changing the settings from the panel: what is replaced, by whom, which
//! bookings have to look again and which emails are still sent.

use jiff::Timestamp;
use tempro_core::{
    BookingChange, BookingEmail, BookingPolicy, BufferPolicy, BusinessSettings,
    ConfigurationChange, CustomerPolicy, DisplayName, EmailDecision, EmailPreferences,
    EmailRequest, EmailSkip, JobId, LimitError, Locale, Rejection, ReminderLead, Role,
    SettingsChange, StorageError, TeamChange, TeamError, TenantId, UserId,
};
use uuid::Uuid;

use super::support::business::{all_emails, change, configuration, haircut, token};
use super::support::panel::{OWNER, member};
use super::support::settings::{change_settings, choose_emails, same};
use super::support::team::{Staffed, change_team, replaces, staffed};
use super::support::{Store, appointments, at, fixture, mins, now};

const PHONE: &str = "+34600111222";
const DAY: i64 = 24 * 60;

fn booking(step: i64, min_advance: i64, max_advance: i64) -> BookingPolicy {
    let (min_advance, max_advance) = (mins(min_advance), mins(max_advance));
    let buffer = BufferPolicy::WithinWorkingHours;
    BookingPolicy::new(mins(step), min_advance, max_advance, buffer).expect("policy")
}

fn customer(notice: i64, per_phone: u32) -> CustomerPolicy {
    CustomerPolicy::new(mins(notice), per_phone).expect("policy")
}

/// Everything is another value than that of a new business.
fn everything() -> SettingsChange {
    SettingsChange {
        name: DisplayName::new("Barbería Ñandú").expect("name"),
        locale: Locale::new("en-GB").expect("locale"),
        booking_policy: booking(30, 90, 45 * DAY),
        customer_policy: customer(240, 7),
        emails: EmailPreferences {
            confirmation: false,
            rescheduled: false,
            cancelled: false,
            reminder: ReminderLead::new(3).ok(),
        },
    }
}

fn refused(error: TeamError) -> StorageError {
    StorageError::Team(error)
}

pub(super) async fn the_settings_are_replaced_and_nothing_else<S: Store>(store: S) {
    let (s, other) = (staffed(&store, 2).await, staffed(&store, 1).await);
    let theirs = configuration(&store, other.tenant).await;
    let before = configuration(&store, s.tenant).await;
    let mut expected = before.clone();
    for (actor, step) in [
        (s.owner, everything()),
        // No email at all is a choice like any other.
        (
            s.admin,
            SettingsChange {
                emails: EmailPreferences::default(),
                ..everything()
            },
        ),
        (s.owner, same(&s.business.settings)),
    ] {
        let version = configuration(&store, s.tenant).await.version;
        let changed = store.change_settings(s.tenant, actor, version, step.clone());
        let changed = changed.await.expect("change");
        assert_eq!(changed.version, version + 1);
        assert_eq!(changed.affected_appointments, 0);

        let stored = configuration(&store, s.tenant).await;
        expected.version = version + 1;
        expected.business.settings = BusinessSettings {
            name: step.name,
            locale: step.locale,
            booking_policy: step.booking_policy,
            customer_policy: step.customer_policy,
            emails: step.emails,
            ..before.business.settings.clone()
        };
        for (member, now) in expected
            .business
            .staff
            .iter_mut()
            .zip(&stored.business.staff)
        {
            member.config_version = now.config_version;
        }
        assert_eq!(stored, expected);
        // What the customers get is the same.
        assert_eq!(s.business.load(&store).await, stored.business);
    }
    assert_eq!(configuration(&store, other.tenant).await, theirs);
}

pub(super) async fn only_a_change_of_the_policies_makes_bookings_start_again<S: Store>(store: S) {
    let s = staffed(&store, 2).await;
    let (b, f) = (&s.business, &s.business.fixture);
    let current = same(&b.settings);
    let versions = async || {
        let stored = configuration(&store, s.tenant).await.business.staff;
        stored.iter().map(|m| m.config_version).collect::<Vec<_>>()
    };
    let mut expected = versions().await;
    let presentation = SettingsChange {
        name: DisplayName::new("Other").expect("name"),
        locale: Locale::new("en-GB").expect("locale"),
        emails: EmailPreferences::default(),
        ..current.clone()
    };
    for step in [current.clone(), presentation.clone()] {
        change_settings(&store, &s, step).await.expect("change");
        assert_eq!(versions().await, expected);
    }
    // Checked before those changes, and still right.
    let booked = b.book_for(&store, PHONE, at(9, 0), &[0]).await.appointment;
    let moved = f.reschedule(booked.id, 0, at(9, 30));
    store.reschedule(moved.clone()).await.expect("move");

    let stricter = |step, min_advance, max_advance| SettingsChange {
        booking_policy: booking(step, min_advance, max_advance),
        ..presentation.clone()
    };
    for step in [
        stricter(5, 0, 365 * DAY),
        stricter(10, 0, 365 * DAY),
        stricter(10, 60, 365 * DAY),
        stricter(10, 60, 300 * DAY),
        SettingsChange {
            customer_policy: customer(121, 2),
            ..stricter(10, 60, 300 * DAY)
        },
        SettingsChange {
            customer_policy: customer(121, 3),
            ..stricter(10, 60, 300 * DAY)
        },
    ] {
        change_settings(&store, &s, step.clone()).await.expect("ok");
        for version in &mut expected {
            *version += 1;
        }
        assert_eq!(versions().await, expected, "{step:?}");
        // The same again changes no policy.
        change_settings(&store, &s, step.clone()).await.expect("ok");
        assert_eq!(versions().await, expected, "{step:?}");
    }
    let stale = b.try_book(&store, PHONE, at(11, 0), &[1]).await;
    let stale = [stale, store.reschedule(moved).await];
    for stale in stale {
        assert!(
            matches!(stale, Err(StorageError::StaleConfiguration { .. })),
            "{stale:?}"
        );
    }
}

/// They were right when they were made.
pub(super) async fn appointments_stay_whatever_the_new_policies<S: Store>(store: S) {
    let s = staffed(&store, 1).await;
    let (b, f) = (&s.business, &s.business.fixture);
    for minute in [0, 35] {
        b.book_for(&store, PHONE, at(9, minute), &[0]).await;
    }
    let before = appointments(&store, f, 0).await;
    assert_eq!(before.len(), 2);
    let strictest = SettingsChange {
        // Off the new grid, too far ahead, and one more than the phone may hold.
        booking_policy: booking(240, 0, 0),
        customer_policy: customer(366 * DAY, 1),
        ..same(&b.settings)
    };
    let changed = change_settings(&store, &s, strictest).await;
    assert_eq!(changed.expect("change").affected_appointments, 0);
    assert_eq!(appointments(&store, f, 0).await, before);

    // A new one follows the new rules.
    let mut late = f.book(at(12, 0), &[0]);
    late.calendar = b.load(&store).await.calendar();
    late.candidates = vec![b.load(&store).await.staff[0].config()];
    let late = store.book(late).await;
    assert_eq!(late, Err(StorageError::Rejected(Rejection::TooFarAhead)));
}

pub(super) async fn refused_changes_to_the_settings_write_nothing<S: Store>(store: S) {
    let (s, other) = (staffed(&store, 1).await, staffed(&store, 1).await);
    let theirs = configuration(&store, other.tenant).await;
    let before = configuration(&store, s.tenant).await;
    let nobody = UserId::new(Uuid::new_v4());
    for (actor, expected) in [
        (s.professional, refused(TeamError::Forbidden)),
        (other.owner, refused(TeamError::NotAMember)),
        (nobody, refused(TeamError::NotAMember)),
    ] {
        // The right comes before the version.
        for version in [before.version, before.version + 1] {
            let change = store.change_settings(s.tenant, actor, version, everything());
            assert_eq!(change.await, Err(expected.clone()));
        }
    }
    for version in [0, before.version - 1, before.version + 1, u64::MAX] {
        let stale = store.change_settings(s.tenant, s.owner, version, everything());
        assert_eq!(stale.await, Err(StorageError::StaleVersion));
    }
    for (booking_policy, customer_policy, error) in [
        (
            booking(1, 0, DAY),
            customer(0, 1),
            LimitError::SlotStepOutOfRange,
        ),
        (
            booking(5, 0, 367 * DAY),
            customer(0, 1),
            LimitError::AdvanceTooLong,
        ),
        (
            booking(5, 0, DAY),
            customer(367 * DAY, 1),
            LimitError::NoticeTooLong,
        ),
        (
            booking(5, 0, DAY),
            customer(0, 51),
            LimitError::PhoneLimitTooHigh,
        ),
    ] {
        let change = SettingsChange {
            booking_policy,
            customer_policy,
            ..everything()
        };
        let beyond = change_settings(&store, &s, change).await;
        assert_eq!(beyond, Err(StorageError::LimitExceeded(error)));
    }
    assert_eq!(configuration(&store, s.tenant).await, before);
    assert_eq!(configuration(&store, other.tenant).await, theirs);

    // There is nothing to replace yet: the first settings are of the operator.
    let bare = fixture(&store, 0).await.tenant;
    let owner = member(bare, OWNER, Role::Owner);
    store.add_member(owner.clone()).await.expect("owner");
    for tenant in [bare, TenantId::new(Uuid::new_v4())] {
        let missing = store.change_settings(tenant, owner.member, 0, everything());
        assert_eq!(missing.await, Err(StorageError::NotFound));
    }
}

pub(super) async fn who_lost_the_role_changes_no_settings<S: Store>(store: S) {
    for removed in [false, true] {
        let s = staffed(&store, 0).await;
        let (ends, expected) = if removed {
            (TeamChange::Remove(s.admin), TeamError::NotAMember)
        } else {
            let demotes = replaces(s.admin, Role::Professional, None);
            (demotes, TeamError::Forbidden)
        };
        let ended = change_team(&store, s.tenant, s.owner, ends).await;
        ended.expect("change");
        let before = configuration(&store, s.tenant).await;
        let late = store.change_settings(s.tenant, s.admin, before.version, everything());
        assert_eq!(late.await, Err(refused(expected)));
        assert_eq!(configuration(&store, s.tenant).await, before);
    }
}

/// One version for everything the panel changes.
pub(super) async fn settings_take_turns_with_every_other_change<S: Store>(store: S) {
    let s = staffed(&store, 1).await;
    for _ in 0..5 {
        let before = configuration(&store, s.tenant).await;
        let version = before.version;
        let tasks: Vec<_> = (0..8)
            .map(|n| {
                let (store, tenant, owner) = (store.clone(), s.tenant, s.owner);
                tokio::spawn(async move {
                    if n % 2 == 0 {
                        let change = everything();
                        store.change_settings(tenant, owner, version, change).await
                    } else {
                        let add = ConfigurationChange::AddService(haircut());
                        store.change_configuration(tenant, version, add).await
                    }
                })
            })
            .collect();
        let mut won = 0;
        for task in tasks {
            match task.await.expect("task") {
                Ok(changed) => {
                    assert_eq!(changed.version, version + 1);
                    won += 1;
                }
                Err(error) => assert_eq!(error, StorageError::StaleVersion),
            }
        }
        assert_eq!(won, 1);
        assert_eq!(configuration(&store, s.tenant).await.version, version + 1);
    }
}

/// The operator may store more, and so did older versions.
pub(super) async fn settings_beyond_the_limits_load_and_an_edit_brings_them_within<S: Store>(
    store: S,
) {
    let s = staffed(&store, 1).await;
    let beyond = BusinessSettings {
        booking_policy: booking(1, 0, 36_500 * DAY),
        customer_policy: customer(36_500 * DAY, u32::MAX),
        ..s.business.settings.clone()
    };
    let saved = store.save_settings(s.tenant, beyond.clone()).await;
    saved.expect("save");
    let loaded = configuration(&store, s.tenant).await.business.settings;
    assert_eq!(loaded, beyond);
    // A change elsewhere is not held back by them.
    let add = ConfigurationChange::AddService(haircut());
    change(&store, s.tenant, add).await;
    let as_they_are = change_settings(&store, &s, same(&beyond)).await;
    let error = LimitError::SlotStepOutOfRange;
    assert_eq!(as_they_are, Err(StorageError::LimitExceeded(error)));
    let within = change_settings(&store, &s, everything()).await;
    within.expect("within the limits");
}

/// A longer lead does not bring forward the reminders that wait, and must not
/// stop them either.
pub(super) async fn a_longer_lead_still_sends_the_reminders_that_wait<S: Store>(store: S) {
    let s = staffed(&store, 1).await;
    let b = &s.business;
    let (sent, too_late) = (true, false);
    let cases = [
        (1, 24, 0, sent),
        (1, 24, 5, sent),
        (1, 24, 30, sent),
        (1, 24, 31, too_late),
        (2, 168, 0, sent),
        (2, 168, 5, sent),
        (2, 168, 90, sent),
        (2, 168, 91, too_late),
    ];
    for (hour, (before, after, late, expected)) in (9..).zip(cases) {
        let context = format!("from {before} h to {after} h, {late} min late");
        choose_emails(&store, &s, all_emails(before)).await;
        let start = at(hour, 0);
        let mut book = b.request(&format!("+346001112{hour:02}"), start, &[0]);
        let booking = book.booking;
        let ids = [Uuid::new_v4(), Uuid::new_v4()];
        let change = BookingChange::Booked(start);
        let jobs = change.email_jobs(booking, &all_emails(before), now(), ids);
        book.jobs = jobs.expect("jobs");
        store.book(book).await.expect("book");
        choose_emails(&store, &s, all_emails(after)).await;

        let waiting = store.stored_jobs(s.tenant).await;
        let job = JobId::new(ids[1]);
        let job = waiting.iter().find(|stored| stored.id == job);
        let job = job.expect("the reminder waits");
        let due = Timestamp::from_second(job.run_at).expect("timestamp");
        assert_eq!(due, start - mins(i64::from(before) * 60), "{context}");
        let request = EmailRequest {
            job: job.id,
            now: due + mins(late),
            ..waited(&s, booking, BookingEmail::Reminder)
        };
        let decision = store.prepare_email(request).await.expect("decision");
        if expected == sent {
            let sends = matches!(decision, EmailDecision::Send(_));
            assert!(sends, "{context}: {decision:?}");
        } else {
            let skipped = EmailDecision::Skip(EmailSkip::TooLate);
            assert_eq!(decision, skipped, "{context}");
        }
        // Nothing else was stored for it.
        let jobs = store.stored_jobs(s.tenant).await;
        assert_eq!(jobs.len(), waiting.len(), "{context}");
    }
}

/// A job for `email` that waited until a day before the appointment.
fn waited(s: &Staffed, booking: tempro_core::BookingId, email: BookingEmail) -> EmailRequest {
    EmailRequest {
        tenant: s.tenant,
        booking,
        email,
        job: JobId::new(Uuid::new_v4()),
        now: at(9, 0) - mins(DAY),
        next: JobId::new(Uuid::new_v4()),
        token: token(Uuid::new_v4().as_u128()).hash(),
    }
}

/// Jobs that were stored while the email was on ask again when they run.
pub(super) async fn an_email_turned_off_in_the_panel_stops_those_that_wait<S: Store>(store: S) {
    let s = staffed(&store, 1).await;
    let b = &s.business;
    let going = b.book_for(&store, PHONE, at(9, 0), &[0]).await.appointment;
    let gone = b.book_for(&store, PHONE, at(10, 0), &[0]).await.appointment;
    let cancelled = store.cancel(b.fixture.cancel(gone.id)).await;
    cancelled.expect("cancel");
    let prepare = async |email| {
        let of_gone = email == BookingEmail::Cancelled;
        let booking = if of_gone { gone.booking } else { going.booking };
        let decision = store.prepare_email(waited(&s, booking, email)).await;
        decision.expect("decision")
    };
    let off = EmailDecision::Skip(EmailSkip::TurnedOff);
    for email in BookingEmail::ALL {
        let mut chosen = all_emails(24);
        match email {
            BookingEmail::Confirmation => chosen.confirmation = false,
            BookingEmail::Reminder => chosen.reminder = None,
            BookingEmail::Rescheduled => chosen.rescheduled = false,
            BookingEmail::Cancelled => chosen.cancelled = false,
        }
        choose_emails(&store, &s, chosen).await;
        assert_eq!(prepare(email).await, off, "{email:?}");
        for other in BookingEmail::ALL {
            // One start is reminded of once, so that one has to wait.
            if other != email && other != BookingEmail::Reminder {
                let decision = prepare(other).await;
                let sent = matches!(decision, EmailDecision::Send(_));
                assert!(sent, "{other:?} without {email:?}: {decision:?}");
            }
        }
    }
    choose_emails(&store, &s, EmailPreferences::default()).await;
    for email in BookingEmail::ALL {
        assert_eq!(prepare(email).await, off, "{email:?}");
    }
    // And back on, each of them is sent again.
    choose_emails(&store, &s, all_emails(24)).await;
    for email in BookingEmail::ALL {
        let decision = prepare(email).await;
        let sent = matches!(decision, EmailDecision::Send(_));
        assert!(sent, "{email:?}: {decision:?}");
    }
}
