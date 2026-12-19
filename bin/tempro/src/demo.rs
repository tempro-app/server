//! Demo data for local development and evaluation (`tempro seed-demo`,
//! `TEMPRO_SEED_DEMO=true`): one business with two professionals.
//!
//! Fixed identifiers make seeding idempotent: running it again, or after an
//! interrupted run, only creates what is missing.

use tempro_core::{StaffId, StaffRegistry, StorageError, TenantId};
use uuid::Uuid;

/// The demo business.
pub(crate) const DEMO_TENANT: TenantId =
    TenantId::new(Uuid::from_u128(0x0000_0000_0000_4000_8000_00de_0000_0001));

/// The professionals of the demo business.
pub(crate) const DEMO_STAFF: [StaffId; 2] = [
    StaffId::new(Uuid::from_u128(0x0000_0000_0000_4000_8000_00de_0000_0101)),
    StaffId::new(Uuid::from_u128(0x0000_0000_0000_4000_8000_00de_0000_0102)),
];

/// What a seeding run changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Seeded {
    /// Whether the demo business was created by this run.
    pub(crate) tenant_created: bool,
    /// Professionals created by this run.
    pub(crate) staff_created: usize,
}

/// Creates the demo business and professionals that do not exist yet.
///
/// # Errors
/// Any [`StorageError`] other than the expected "not found" while probing.
pub(crate) async fn seed<S: StaffRegistry>(store: &S) -> Result<Seeded, StorageError> {
    let mut seeded = Seeded {
        tenant_created: false,
        staff_created: 0,
    };
    for staff in DEMO_STAFF {
        match store.config_version(DEMO_TENANT, staff).await {
            Ok(_) => continue,
            Err(StorageError::NotFound) => {}
            Err(other) => return Err(other),
        }
        match store.create_staff(DEMO_TENANT, staff).await {
            Ok(()) => {}
            // The business does not exist yet.
            Err(StorageError::NotFound) => {
                store.create_tenant(DEMO_TENANT).await?;
                seeded.tenant_created = true;
                store.create_staff(DEMO_TENANT, staff).await?;
            }
            Err(other) => return Err(other),
        }
        seeded.staff_created += 1;
    }
    Ok(seeded)
}

#[cfg(test)]
mod tests {
    use crate::database::tests::TempSqlite;

    use super::*;

    #[tokio::test]
    async fn the_first_run_creates_the_business_and_its_staff() {
        let db = TempSqlite::new().await;
        let seeded = seed(&db.store).await.expect("seed");
        assert_eq!(
            seeded,
            Seeded {
                tenant_created: true,
                staff_created: DEMO_STAFF.len(),
            }
        );
        for staff in DEMO_STAFF {
            assert_eq!(db.store.config_version(DEMO_TENANT, staff).await, Ok(0));
        }
    }

    #[tokio::test]
    async fn seeding_again_changes_nothing() {
        let db = TempSqlite::new().await;
        seed(&db.store).await.expect("first");
        let again = seed(&db.store).await.expect("second");
        assert_eq!(
            again,
            Seeded {
                tenant_created: false,
                staff_created: 0,
            }
        );
    }

    #[tokio::test]
    async fn an_interrupted_run_is_completed() {
        let db = TempSqlite::new().await;
        // A previous run created the business and only the first professional.
        db.store.create_tenant(DEMO_TENANT).await.expect("tenant");
        db.store
            .create_staff(DEMO_TENANT, DEMO_STAFF[0])
            .await
            .expect("staff");

        let seeded = seed(&db.store).await.expect("seed");
        assert_eq!(
            seeded,
            Seeded {
                tenant_created: false,
                staff_created: 1,
            }
        );
        assert_eq!(
            db.store.config_version(DEMO_TENANT, DEMO_STAFF[1]).await,
            Ok(0)
        );
    }

    #[tokio::test]
    async fn storage_failures_are_reported() {
        let db = TempSqlite::new().await;
        db.store.pool().close().await;
        assert!(matches!(
            seed(&db.store).await,
            Err(StorageError::Backend(_))
        ));
    }
}
