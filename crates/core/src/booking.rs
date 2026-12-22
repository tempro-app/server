//! A booking made by a customer: what it snapshots, what the customer may do
//! with it afterwards and how repeated requests are recognised.

use jiff::{SignedDuration, Timestamp};
use sha2::{Digest, Sha256};

use crate::business::{Currency, DisplayName};
use crate::customer::Customer;
use crate::ids::{ServiceId, StaffId};
use crate::manage_token::{ManageTokenHash, manage_token_expiry};
use crate::ports::{AppointmentView, PayloadHash};

/// An amount of money.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Price {
    /// The amount in minor units (cents for `EUR`).
    pub amount_minor: u32,
    /// The currency.
    pub currency: Currency,
}

/// The service as it was when booked. Later changes never touch it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookedService {
    /// The service.
    pub id: ServiceId,
    /// Its name when booked.
    pub name: DisplayName,
    /// Its price when booked.
    pub price: Price,
}

/// Where a booking came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BookingSource {
    /// The customer, through the public API.
    Online,
}

impl BookingSource {
    /// The stable name stored with the booking.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
        }
    }

    /// Reads the stored name.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        (name == Self::Online.as_str()).then_some(Self::Online)
    }
}

/// The limit used when a business does not choose one.
pub const DEFAULT_MAX_ACTIVE_PER_PHONE: u32 = 2;

/// Errors raised when constructing a [`CustomerPolicy`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CustomerPolicyError {
    /// The notice is negative.
    #[error("the minimum notice must not be negative")]
    NegativeNotice,
    /// Nobody could book.
    #[error("the limit of active bookings per phone must be at least one")]
    ZeroLimit,
}

/// What customers may do without asking the business.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CustomerPolicy {
    min_notice: SignedDuration,
    max_active_per_phone: u32,
}

impl CustomerPolicy {
    /// Creates a policy.
    ///
    /// - `min_notice`: how long before the start a customer can still cancel
    ///   or move a booking, zero or more.
    /// - `max_active_per_phone`: how many future active bookings one phone
    ///   can hold, at least one.
    ///
    /// # Errors
    /// The [`CustomerPolicyError`] naming the invalid parameter.
    pub fn new(
        min_notice: SignedDuration,
        max_active_per_phone: u32,
    ) -> Result<Self, CustomerPolicyError> {
        if min_notice.is_negative() {
            return Err(CustomerPolicyError::NegativeNotice);
        }
        if max_active_per_phone == 0 {
            return Err(CustomerPolicyError::ZeroLimit);
        }
        Ok(Self {
            min_notice,
            max_active_per_phone,
        })
    }

    /// Notice needed to cancel or move a booking.
    #[must_use]
    pub const fn min_notice(&self) -> SignedDuration {
        self.min_notice
    }

    /// Future active bookings one phone can hold.
    #[must_use]
    pub const fn max_active_per_phone(&self) -> u32 {
        self.max_active_per_phone
    }

    /// Whether a customer can still cancel or move a booking starting at
    /// `start` (inclusive bound). A started booking never can.
    #[must_use]
    pub fn allows_change(&self, now: Timestamp, start: Timestamp) -> bool {
        now.checked_add(self.min_notice)
            .is_ok_and(|earliest| earliest <= start)
    }

    /// Whether a phone holding `active` future bookings can make another.
    #[must_use]
    pub fn allows_another(&self, active: u64) -> bool {
        active < u64::from(self.max_active_per_phone)
    }
}

/// What the booking command stores next to the appointment, in the same
/// transaction, and the policy it is accepted under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookingRecord {
    /// Service and price snapshot.
    pub service: BookedService,
    /// Customer snapshot.
    pub customer: Customer,
    /// Where the booking came from.
    pub source: BookingSource,
    /// The hash of the token that manages it.
    pub manage_token: ManageTokenHash,
    /// The policy whose phone limit is enforced inside the transaction. Not
    /// stored with the booking.
    pub policy: CustomerPolicy,
}

/// A stored booking with its appointment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BookingDetails {
    /// The appointment: professional, times and status.
    pub appointment: AppointmentView,
    /// The current public name of the professional.
    pub staff_name: Option<DisplayName>,
    /// Service and price snapshot.
    pub service: BookedService,
    /// Customer snapshot.
    pub customer: Customer,
    /// Where the booking came from.
    pub source: BookingSource,
}

impl BookingDetails {
    /// When the manage token stops working; it follows a reschedule.
    #[must_use]
    pub fn token_expiry(&self) -> Timestamp {
        manage_token_expiry(self.appointment.appointment.service_range().end())
    }

    /// Whether the manage token still works at `now`.
    #[must_use]
    pub fn token_is_live(&self, now: Timestamp) -> bool {
        now < self.token_expiry()
    }
}

/// The payload digest of a booking request. It covers every field that
/// changes the result, in normalized form, so two spellings of one phone are
/// the same request.
#[must_use]
pub fn book_payload_hash(
    service: ServiceId,
    staff: Option<StaffId>,
    start: Timestamp,
    customer: &Customer,
) -> PayloadHash {
    let staff = staff.map(|id| id.as_uuid().into_bytes());
    digest(
        "book",
        &[
            Some(service.as_uuid().as_bytes()),
            staff.as_ref().map(<[u8; 16]>::as_slice),
            Some(&start.as_nanosecond().to_be_bytes()),
            Some(customer.name.as_str().as_bytes()),
            Some(customer.phone.as_str().as_bytes()),
            customer.email.as_ref().map(|e| e.as_str().as_bytes()),
        ],
    )
}

/// The payload digest of a reschedule request (the booking is part of the
/// idempotency scope).
#[must_use]
pub fn reschedule_payload_hash(start: Timestamp) -> PayloadHash {
    digest("reschedule", &[Some(&start.as_nanosecond().to_be_bytes())])
}

/// The payload digest of a cancel request, which has no payload.
#[must_use]
pub fn cancel_payload_hash() -> PayloadHash {
    digest("cancel", &[])
}

/// SHA-256 over an unambiguous encoding: every field is preceded by whether
/// it is present and by its length, so no two field lists share an encoding.
fn digest(operation: &str, fields: &[Option<&[u8]>]) -> PayloadHash {
    let mut hasher = Sha256::new();
    for field in core::iter::once(&Some(operation.as_bytes())).chain(fields) {
        match field {
            None => hasher.update([0]),
            Some(bytes) => {
                hasher.update([1]);
                hasher.update((bytes.len() as u64).to_be_bytes());
                hasher.update(bytes);
            }
        }
    }
    PayloadHash::new(hasher.finalize().into())
}

#[cfg(test)]
mod tests {
    use uuid::Uuid;

    use super::*;
    use crate::appointment::Appointment;
    use crate::customer::{CustomerName, EmailAddress, PhoneNumber};
    use crate::ids::{AppointmentId, BookingId};
    use crate::ports::EntryStatus;
    use crate::time_range::TimeRange;

    fn ts(s: &str) -> Timestamp {
        s.parse().expect("valid timestamp literal")
    }

    fn mins(m: i64) -> SignedDuration {
        SignedDuration::from_mins(m)
    }

    fn customer(name: &str, phone: &str, email: Option<&str>) -> Customer {
        Customer {
            name: CustomerName::new(name).expect("name"),
            phone: PhoneNumber::new(phone).expect("phone"),
            email: email.map(|e| EmailAddress::new(e).expect("email")),
        }
    }

    #[test]
    fn sources_have_stable_names() {
        assert_eq!(BookingSource::Online.as_str(), "online");
        assert_eq!(BookingSource::parse("online"), Some(BookingSource::Online));
        assert_eq!(BookingSource::parse("fax"), None);
    }

    #[test]
    fn policies_validate_their_parameters() {
        let policy = CustomerPolicy::new(mins(60), 3).expect("valid");
        assert_eq!(policy.min_notice(), mins(60));
        assert_eq!(policy.max_active_per_phone(), 3);
        assert!(CustomerPolicy::new(mins(0), 1).is_ok());
        assert_eq!(
            CustomerPolicy::new(mins(-1), 1),
            Err(CustomerPolicyError::NegativeNotice)
        );
        assert_eq!(
            CustomerPolicy::new(mins(0), 0),
            Err(CustomerPolicyError::ZeroLimit)
        );
        assert_eq!(DEFAULT_MAX_ACTIVE_PER_PHONE, 2);
    }

    #[test]
    fn changes_need_the_minimum_notice() {
        let policy = CustomerPolicy::new(mins(60), 1).expect("valid");
        let start = ts("2030-03-04T10:00:00Z");
        assert!(policy.allows_change(ts("2030-03-04T09:00:00Z"), start));
        assert!(!policy.allows_change(ts("2030-03-04T09:00:01Z"), start));
        assert!(!policy.allows_change(Timestamp::MAX, start), "overflow");

        let no_notice = CustomerPolicy::new(mins(0), 1).expect("valid");
        assert!(no_notice.allows_change(start, start));
        assert!(!no_notice.allows_change(start + mins(1), start), "started");
    }

    #[test]
    fn the_phone_limit_counts_the_bookings_already_held() {
        let policy = CustomerPolicy::new(mins(0), 2).expect("valid");
        assert!(policy.allows_another(0));
        assert!(policy.allows_another(1));
        assert!(!policy.allows_another(2));
        assert!(!policy.allows_another(3));
    }

    #[test]
    fn the_token_follows_the_appointment() {
        let service =
            TimeRange::new(ts("2030-03-04T10:00:00Z"), ts("2030-03-04T10:30:00Z")).expect("range");
        let details = BookingDetails {
            appointment: AppointmentView {
                id: AppointmentId::new(Uuid::nil()),
                booking: BookingId::new(Uuid::nil()),
                staff: StaffId::new(Uuid::nil()),
                appointment: Appointment::new(service, ts("2030-03-04T10:45:00Z"))
                    .expect("appointment"),
                status: EntryStatus::Active,
            },
            staff_name: None,
            service: BookedService {
                id: ServiceId::new(Uuid::nil()),
                name: DisplayName::new("Haircut").expect("name"),
                price: Price {
                    amount_minor: 1,
                    currency: Currency::new("EUR").expect("currency"),
                },
            },
            customer: customer("Ana", "+34600111222", None),
            source: BookingSource::Online,
        };
        let expiry = ts("2030-03-11T10:30:00Z");
        assert_eq!(details.token_expiry(), expiry);
        assert!(details.token_is_live(expiry - SignedDuration::from_secs(1)));
        assert!(!details.token_is_live(expiry));
    }

    #[test]
    fn every_field_changes_the_payload_digest() {
        let service = |n| ServiceId::new(Uuid::from_u128(n));
        let staff = |n| Some(StaffId::new(Uuid::from_u128(n)));
        let at = ts("2030-03-04T10:00:00Z");
        let ana = customer("Ana", "+34600111222", None);
        let base = book_payload_hash(service(1), None, at, &ana);

        let same = customer(" Ana ", "+34 600-111-222", None);
        assert_eq!(book_payload_hash(service(1), None, at, &same), base);

        let others = [
            book_payload_hash(service(2), None, at, &ana),
            book_payload_hash(service(1), staff(1), at, &ana),
            book_payload_hash(service(1), staff(2), at, &ana),
            book_payload_hash(service(1), None, at + SignedDuration::from_nanos(1), &ana),
            book_payload_hash(service(1), None, at, &customer("Eva", "+34600111222", None)),
            book_payload_hash(service(1), None, at, &customer("Ana", "+34600111223", None)),
            book_payload_hash(
                service(1),
                None,
                at,
                &customer("Ana", "+34600111222", Some("a@b.co")),
            ),
            reschedule_payload_hash(at),
            reschedule_payload_hash(at + SignedDuration::from_mins(1)),
            cancel_payload_hash(),
        ];
        for (i, other) in others.iter().enumerate() {
            assert_ne!(*other, base, "case {i}");
            assert!(!others[..i].contains(other), "case {i} repeats");
        }
        assert_eq!(cancel_payload_hash(), cancel_payload_hash());
    }

    #[test]
    fn field_boundaries_are_part_of_the_digest() {
        let one = digest("x", &[Some(b"ab"), Some(b"c")]);
        assert_ne!(one, digest("x", &[Some(b"a"), Some(b"bc")]));
        assert_ne!(digest("x", &[None]), digest("x", &[Some(b"")]));
        assert_ne!(digest("x", &[None]), digest("x", &[]));
    }
}
