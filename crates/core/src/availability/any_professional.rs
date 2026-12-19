//! The "any professional" option: starts offered by at least one eligible
//! professional, each with the professionals to try, best first.

use std::collections::{BTreeMap, BTreeSet};

use jiff::civil::Date;
use jiff::{SignedDuration, Timestamp};

use super::{BookableDay, BusinessCalendar, ProfessionalAgenda, ServiceTiming};
use crate::schedule::ScheduleError;

/// Errors raised by [`any_professional_slots`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AnyProfessionalError {
    /// The date cannot be resolved in the business time zone.
    #[error(transparent)]
    Schedule(#[from] ScheduleError),
    /// Two candidates share an id: a caller bug, since an id names one
    /// professional.
    #[error("candidate at position {index} repeats the id of an earlier candidate")]
    DuplicateCandidate {
        /// Position in `candidates` of the first repeated id.
        index: usize,
    },
}

/// A professional who might take the booking.
#[derive(Debug, Clone, Copy)]
pub struct Candidate<'a, Id> {
    /// Identifier of the professional, unique among the candidates
    /// (a repeated id is rejected).
    pub id: Id,
    /// Whether the professional performs the requested service. Candidates
    /// that do not are never offered.
    pub offers_service: bool,
    /// The professional's schedule, appointments and blocks.
    pub agenda: ProfessionalAgenda<'a>,
}

/// A start available with at least one professional.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenSlot<Id> {
    /// The start instant.
    pub start: Timestamp,
    /// Professionals available at `start`, in the order the booking command
    /// must try them: least booked service time that day first, ties broken
    /// by ascending id. Never empty.
    pub professionals: Vec<Id>,
}

/// Starts of `service` on `date` available with any eligible candidate, in
/// strictly increasing order, one entry per start.
///
/// The booking command tries [`OpenSlot::professionals`] in order and moves
/// to the next one when the storage guard reports a conflict.
///
/// # Errors
/// - [`AnyProfessionalError::DuplicateCandidate`] when two candidates share
///   an id (eligible or not).
/// - [`AnyProfessionalError::Schedule`] when `date` cannot be resolved.
pub fn any_professional_slots<Id: Ord + Clone>(
    calendar: &BusinessCalendar,
    candidates: &[Candidate<'_, Id>],
    service: &ServiceTiming,
    now: Timestamp,
    date: Date,
) -> Result<Vec<OpenSlot<Id>>, AnyProfessionalError> {
    let mut seen = BTreeSet::new();
    if let Some(index) = candidates.iter().position(|c| !seen.insert(&c.id)) {
        return Err(AnyProfessionalError::DuplicateCandidate { index });
    }
    let mut ranked = Vec::new();
    for candidate in candidates.iter().filter(|c| c.offers_service) {
        let day = BookableDay::new(calendar, &candidate.agenda, date)?;
        ranked.push(Ranked {
            booked_time: day.booked_time(),
            id: &candidate.id,
            starts: day.available_starts(service, now),
        });
    }
    // Least booked first, then by id.
    ranked.sort_by(|a, b| (a.booked_time, a.id).cmp(&(b.booked_time, b.id)));

    let mut slots: BTreeMap<Timestamp, Vec<Id>> = BTreeMap::new();
    for Ranked { id, starts, .. } in ranked {
        for start in starts {
            slots.entry(start).or_default().push(id.clone());
        }
    }
    Ok(slots
        .into_iter()
        .map(|(start, professionals)| OpenSlot {
            start,
            professionals,
        })
        .collect())
}

/// One eligible professional's load and starts, as ranked for [`OpenSlot`].
struct Ranked<'a, Id> {
    booked_time: SignedDuration,
    id: &'a Id,
    starts: Vec<Timestamp>,
}
