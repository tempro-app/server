//! Strongly typed identifiers shared by the domain and the storage ports.
//!
//! Every identifier wraps a [`Uuid`]. Generating identifiers is IO (randomness)
//! and therefore the caller's job: the domain only carries them.

use uuid::Uuid;

macro_rules! id_types {
    ($($(#[$meta:meta])* $name:ident;)+) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(Uuid);

        impl $name {
            /// Wraps a UUID.
            #[must_use]
            pub const fn new(uuid: Uuid) -> Self {
                Self(uuid)
            }

            /// The wrapped UUID.
            #[must_use]
            pub const fn as_uuid(&self) -> Uuid {
                self.0
            }
        }
    )+};
}

id_types! {
    /// A business: the multi-tenancy partition of every stored row.
    TenantId;
    /// A professional (a member of the staff). The same value may exist in
    /// two tenants without any relation between them.
    StaffId;
    /// An appointment: an agenda entry of kind `appointment`.
    AppointmentId;
    /// A block (break, errand): an agenda entry of kind `block`.
    BlockId;
    /// The booking that owns one or more appointments.
    BookingId;
    /// A business user (owner, admin, staff member) acting on the panel.
    UserId;
    /// A service of a business (a haircut, a beard trim).
    ServiceId;
    /// A day off of a business or of a professional.
    DayOffId;
    /// A client-generated `Idempotency-Key`.
    IdempotencyKey;
    /// A background job.
    JobId;
    /// A request for a code to sign in to the panel.
    SignInId;
    /// A transfer of the ownership of a business, offered or done.
    TransferId;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_round_trip_their_uuid() {
        let uuid = Uuid::from_u128(7);
        assert_eq!(TenantId::new(uuid).as_uuid(), uuid);
        assert_eq!(StaffId::new(uuid).as_uuid(), uuid);
        assert_eq!(AppointmentId::new(uuid).as_uuid(), uuid);
        assert_eq!(BlockId::new(uuid).as_uuid(), uuid);
        assert_eq!(BookingId::new(uuid).as_uuid(), uuid);
        assert_eq!(UserId::new(uuid).as_uuid(), uuid);
        assert_eq!(ServiceId::new(uuid).as_uuid(), uuid);
        assert_eq!(DayOffId::new(uuid).as_uuid(), uuid);
        assert_eq!(IdempotencyKey::new(uuid).as_uuid(), uuid);
        assert_eq!(JobId::new(uuid).as_uuid(), uuid);
        assert_eq!(SignInId::new(uuid).as_uuid(), uuid);
        assert_eq!(TransferId::new(uuid).as_uuid(), uuid);
    }

    #[test]
    fn identifiers_order_by_uuid() {
        let (low, high) = (Uuid::from_u128(1), Uuid::from_u128(2));
        assert!(StaffId::new(low) < StaffId::new(high));
    }
}
