//! Property tests of the availability engine against an oracle written from
//! the documented rules with plain minute loops, independent of the engine's
//! range arithmetic.

use jiff::Timestamp;
use jiff::civil::{Date, Time};
use proptest::prelude::*;

use super::test_support::*;
use super::*;

/// A random but valid availability query on a normal or a DST day.
/// Every position is in minutes after local midnight of `day`.
#[derive(Debug, Clone)]
struct Scenario {
    day: Date,
    opening: Vec<(Time, Time)>,
    shifts: Vec<(Time, Time)>,
    /// Existing appointments: (start, duration, buffer).
    appointments: Vec<(i64, i64, i64)>,
    /// Blocks: (start, length).
    blocks: Vec<(i64, i64)>,
    duration: i64,
    buffer: i64,
    step: i64,
    min_advance: i64,
    max_advance: i64,
    buffer_policy: BufferPolicy,
    /// May be negative (the day before).
    now: i64,
}

fn midnight(day: Date) -> Timestamp {
    local(day, 0, 0)
}

fn at(day: Date, minutes: i64) -> Timestamp {
    after(midnight(day), minutes)
}

fn arb_day() -> impl Strategy<Value = Date> {
    prop_oneof![Just(MONDAY), Just(SPRING_FORWARD), Just(FALL_BACK)]
}

fn arb_buffer_policy() -> impl Strategy<Value = BufferPolicy> {
    prop_oneof![
        Just(BufferPolicy::WithinWorkingHours),
        Just(BufferPolicy::MayExceedClosing)
    ]
}

fn time_of(minutes: i16) -> Time {
    hm(
        i8::try_from(minutes / 60).expect("hour"),
        i8::try_from(minutes % 60).expect("minute"),
    )
}

/// Wall-clock intervals at minute resolution: mostly a working day with an
/// optional break (so business and professional overlap), sometimes up to
/// three random intervals anywhere in the day, including the DST night.
fn arb_intervals() -> impl Strategy<Value = Vec<(Time, Time)>> {
    let working_day = (
        360_i16..660,
        1_020_i16..1_380,
        prop::option::of((0_i16..240, 5_i16..120)),
    )
        .prop_map(|(open, close, pause)| match pause {
            Some((offset, len)) if open + offset + len < close => vec![
                (time_of(open), time_of(open + offset.max(1))),
                (time_of(open + offset.max(1) + len), time_of(close)),
            ],
            _ => vec![(time_of(open), time_of(close))],
        });
    let random = prop::collection::btree_set(0_i16..1_440, 0..=6).prop_map(|cuts| {
        let cuts: Vec<i16> = cuts.into_iter().collect();
        cuts.chunks_exact(2)
            .map(|pair| (time_of(pair[0]), time_of(pair[1])))
            .collect()
    });
    prop_oneof![3 => working_day, 1 => random]
}

prop_compose! {
    fn arb_scenario()(
        day in arb_day(),
        opening in arb_intervals(),
        shifts in arb_intervals(),
        appointments in prop::collection::vec((-120_i64..1_560, 1_i64..120, 0_i64..30), 0..8),
        blocks in prop::collection::vec((-120_i64..1_560, 1_i64..180), 0..3),
        duration in prop_oneof![3 => 5_i64..=60, 1 => 1_i64..=240],
        buffer in prop_oneof![1 => Just(0_i64), 2 => 0_i64..=30],
        step in prop_oneof![3 => 1_i64..=30, 1 => 31_i64..=90],
        min_advance in 0_i64..=240,
        extra_advance in 0_i64..=6_000,
        buffer_policy in arb_buffer_policy(),
        now in prop_oneof![3 => -1_440_i64..0, 1 => 0_i64..1_500],
    ) -> Scenario {
        Scenario {
            day, opening, shifts, appointments, blocks, duration, buffer, step,
            min_advance, max_advance: min_advance + extra_advance, buffer_policy, now,
        }
    }
}

impl Scenario {
    fn fixture(&self) -> Day {
        let blocks: Vec<_> = self
            .blocks
            .iter()
            .map(|&(start, len)| block(at(self.day, start), at(self.day, start + len)))
            .collect();
        let appointments: Vec<_> = self
            .appointments
            .iter()
            .map(|&(start, d, b)| appointment(at(self.day, start), d, b))
            .collect();
        Day::on(self.day, &self.opening, &self.shifts)
            .step(self.step)
            .buffer_policy(self.buffer_policy)
            .window(self.min_advance, self.max_advance)
            .with_blocks(&blocks)
            .with_appointments(&appointments)
    }

    fn service(&self) -> ServiceTiming {
        service(self.duration, self.buffer)
    }

    fn now(&self) -> Timestamp {
        at(self.day, self.now)
    }

    fn starts(&self) -> Vec<Timestamp> {
        self.fixture().starts_at(&self.service(), self.now())
    }

    /// Minute offset of an instant from local midnight (whole minutes only).
    fn minute_of(&self, instant: Timestamp) -> i64 {
        instant.duration_since(midnight(self.day)).as_mins()
    }

    /// The documented rules, minute by minute.
    fn expected_starts(&self) -> Vec<Timestamp> {
        let tz = madrid();
        let opening = schedule(self.day.weekday(), &self.opening)
            .working_ranges(self.day, &tz)
            .expect("resolvable");
        let shifts = schedule(self.day.weekday(), &self.shifts)
            .working_ranges(self.day, &tz)
            .expect("resolvable");
        let Some(anchor) = opening.first().map(|r| self.minute_of(r.start())) else {
            return Vec::new();
        };
        // 25 hours covers the longest (fall-back) day; one extra minute is
        // never working time and ends every run.
        let minutes = 25 * 60 + 1;
        let working: Vec<bool> = (0..minutes)
            .map(|m| {
                let t = at(self.day, m);
                let opened = opening.iter().any(|r| r.start() <= t && t < r.end());
                let on_shift = shifts.iter().any(|r| r.start() <= t && t < r.end());
                let blocked = self
                    .blocks
                    .iter()
                    .any(|&(start, len)| start <= m && m < start + len);
                opened && on_shift && !blocked
            })
            .collect();
        let is_working = |m: i64| usize::try_from(m).is_ok_and(|i| working.get(i) == Some(&true));
        let mut expected = Vec::new();
        for m in anchor..minutes {
            let on_grid = (m - anchor) % self.step == 0;
            let in_window = self.now + self.min_advance <= m && m <= self.now + self.max_advance;
            let service_fits = (m..m + self.duration).all(is_working);
            if !(on_grid && in_window && service_fits) {
                continue;
            }
            let mut run_end = m;
            while is_working(run_end) {
                run_end += 1;
            }
            // The blocked range is always the full service plus buffer.
            let blocked_until = m + self.duration + self.buffer;
            if self.buffer_policy == BufferPolicy::WithinWorkingHours && blocked_until > run_end {
                continue;
            }
            let clear_of_blocks = self
                .blocks
                .iter()
                .all(|&(start, len)| !(start < blocked_until && m < start + len));
            let clear_of_appointments = self
                .appointments
                .iter()
                .all(|&(start, d, b)| !(start < blocked_until && m < start + d + b));
            if clear_of_blocks && clear_of_appointments {
                expected.push(at(self.day, m));
            }
        }
        expected
    }
}

/// Candidates for the "any professional" property: (offers service, shifts,
/// appointments as (start, duration)).
type CandidateSpec = (bool, Vec<(Time, Time)>, Vec<(i64, i64)>);

fn arb_candidates() -> impl Strategy<Value = Vec<CandidateSpec>> {
    prop::collection::vec(
        (
            any::<bool>(),
            arb_intervals(),
            prop::collection::vec((420_i64..1_260, 1_i64..90), 0..3),
        ),
        0..5,
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn starts_match_the_rules_oracle(scenario in arb_scenario()) {
        prop_assert_eq!(scenario.starts(), scenario.expected_starts());
    }

    #[test]
    fn listing_equals_the_grid_filtered_by_the_validator(scenario in arb_scenario()) {
        let fixture = scenario.fixture();
        let bookable = fixture.bookable();
        let (service, now) = (scenario.service(), scenario.now());
        // Every whole minute of the (longest) day, on the grid or not.
        let accepted: Vec<Timestamp> = (-60..25 * 60)
            .map(|m| at(scenario.day, m))
            .filter(|&start| bookable.check_start(&service, now, start).is_ok())
            .collect();
        prop_assert_eq!(bookable.available_starts(&service, now), accepted);
    }

    #[test]
    fn every_offered_appointment_respects_every_rule(scenario in arb_scenario()) {
        let fixture = scenario.fixture();
        let bookable = fixture.bookable();
        let (service, now) = (scenario.service(), scenario.now());
        for start in bookable.available_starts(&service, now) {
            let booked = bookable.check_start(&service, now, start).expect("offered");
            prop_assert_eq!(booked.start(), start);
            prop_assert_eq!(booked.service_range().duration(), service.duration());
            prop_assert_eq!(booked.buffer_after(), service.buffer_after());
            // What the engine books is what storage can reload.
            prop_assert_eq!(
                Appointment::new(booked.service_range(), booked.blocked_range().end()),
                Ok(booked)
            );
            for existing in &fixture.appointments {
                prop_assert!(!booked.conflicts_with(existing));
            }
            for b in &fixture.blocks {
                prop_assert!(!booked.blocked_range().overlaps(b));
            }
        }
    }

    #[test]
    fn starts_are_strictly_increasing(scenario in arb_scenario()) {
        let starts = scenario.starts();
        prop_assert!(starts.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn engine_never_offers_a_start_overlapping_stored_appointments_across_changing_grids(
        scenario in arb_scenario(),
        changes in prop::collection::vec(
            (1_i64..=90, 1_i64..=120, 0_i64..=30, any::<prop::sample::Index>(), any::<bool>()),
            1..8,
        ),
    ) {
        // `stored` models the storage guard: an appointment is persisted only
        // when it conflicts with no stored one. Between bookings the step and
        // the service change, and some customers book from a stale snapshot
        // (the scenario's original agenda). Whatever the grids, every start
        // the engine offers from the CURRENT stored appointments must be free:
        // the assertion is on the engine's output, before any guard runs.
        let now = scenario.now();
        let mut stored: Vec<Appointment> = scenario.fixture().appointments.clone();
        for (step, duration, buffer, pick, stale) in changes {
            let service = service(duration, buffer);
            let mut current = scenario.fixture().step(step);
            current.appointments.clone_from(&stored);
            let current_day = current.bookable();
            let offered = current_day.available_starts(&service, now);
            for &start in &offered {
                let candidate = current_day.check_start(&service, now, start).expect("offered");
                for existing in &stored {
                    prop_assert!(
                        !candidate.conflicts_with(existing),
                        "offered {start} overlaps stored {existing:?}"
                    );
                }
            }
            let snapshot = if stale { scenario.fixture().step(step) } else { current };
            let offered = snapshot.starts_at(&service, now);
            if offered.is_empty() {
                continue;
            }
            let booked = snapshot
                .bookable()
                .check_start(&service, now, *pick.get(&offered))
                .expect("offered");
            let admitted = stored.iter().all(|a| !a.conflicts_with(&booked));
            // A fresh read never loses the race in this sequential model.
            prop_assert!(stale || admitted);
            if admitted {
                stored.push(booked);
            }
        }
    }

    #[test]
    fn any_professional_is_the_union_of_eligible_professionals(
        scenario in arb_scenario(),
        specs in arb_candidates(),
    ) {
        let days: Vec<Day> = specs
            .iter()
            .map(|(_, shifts, appointments)| {
                let appointments: Vec<_> = appointments
                    .iter()
                    .map(|&(start, d)| appointment(at(scenario.day, start), d, 0))
                    .collect();
                let mut day = scenario.fixture().with_appointments(&appointments);
                day.shifts = schedule(scenario.day.weekday(), shifts);
                day
            })
            .collect();
        let candidates: Vec<Candidate<'_, usize>> = specs
            .iter()
            .zip(&days)
            .enumerate()
            .map(|(id, ((offers_service, _, _), day))| Candidate {
                id,
                offers_service: *offers_service,
                agenda: day.agenda(),
            })
            .collect();
        let (service, now) = (scenario.service(), scenario.now());
        let calendar = scenario.fixture().calendar;
        let slots = any_professional_slots(&calendar, &candidates, &service, now, scenario.day)
            .expect("resolvable");

        prop_assert!(slots.windows(2).all(|pair| pair[0].start < pair[1].start));
        let mut union = std::collections::BTreeMap::<Timestamp, Vec<usize>>::new();
        for (id, day) in days.iter().enumerate() {
            if !specs[id].0 {
                continue;
            }
            for start in day.starts_at(&service, now) {
                union.entry(start).or_default().push(id);
            }
        }
        prop_assert_eq!(slots.len(), union.len());
        for slot in &slots {
            let mut ids = slot.professionals.clone();
            ids.sort_unstable();
            prop_assert_eq!(Some(&ids), union.get(&slot.start));
            let load = |id: usize| (days[id].bookable().booked_time(), id);
            prop_assert!(slot.professionals.windows(2).all(|p| load(p[0]) < load(p[1])));
        }
    }

    #[test]
    fn fall_back_night_has_no_duplicated_or_lost_starts(
        duration in 1_i64..=120,
        step in 1_i64..=90,
    ) {
        // 00:00-06:00 local on the fall-back day lasts 7 real hours.
        let hours = [(hm(0, 0), hm(6, 0))];
        let starts = Day::on(FALL_BACK, &hours, &hours).step(step).starts(&service(duration, 0));
        let expected_len = usize::try_from((420 - duration) / step + 1).expect("positive");
        prop_assert_eq!(starts.len(), expected_len);
        prop_assert_eq!(starts.first().copied(), Some(ts("2026-10-24T22:00:00Z")));
        prop_assert!(starts.windows(2).all(|pair| pair[1].duration_since(pair[0]) == mins(step)));
    }

    #[test]
    fn spring_forward_night_has_no_duplicated_or_lost_starts(
        duration in 1_i64..=120,
        step in 1_i64..=90,
    ) {
        // 00:00-06:00 local on the spring-forward day lasts 5 real hours.
        let hours = [(hm(0, 0), hm(6, 0))];
        let starts = Day::on(SPRING_FORWARD, &hours, &hours).step(step).starts(&service(duration, 0));
        let expected_len = usize::try_from((300 - duration) / step + 1).expect("positive");
        prop_assert_eq!(starts.len(), expected_len);
        prop_assert_eq!(starts.first().copied(), Some(ts("2026-03-28T23:00:00Z")));
        prop_assert!(starts.windows(2).all(|pair| pair[1].duration_since(pair[0]) == mins(step)));
    }
}
