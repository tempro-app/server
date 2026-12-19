//! Configuration versions and tenant isolation.

use tempro_core::{StaffId, StorageError, TenantId};
use uuid::Uuid;

use super::block;
use super::support::{Fixture, Store, appointments, at, fixture};

pub(super) async fn a_stale_configuration_version_is_rejected<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    assert_eq!(store.config_version(f.tenant, f.id(0)).await.expect("v"), 0);
    assert_eq!(
        store
            .bump_config_version(f.tenant, f.id(0))
            .await
            .expect("bump"),
        1
    );
    assert_eq!(
        store.book(f.book(at(9, 0), &[0])).await.expect_err("stale"),
        StorageError::StaleConfiguration {
            expected: 0,
            current: 1
        }
    );
    assert_eq!(store.count_entries(f.tenant).await, 0);
    let mut current = f.book(at(9, 0), &[0]);
    current.candidates[0].config_version = 1;
    store.book(current).await.expect("current configuration");
    let unknown = StaffId::new(Uuid::new_v4());
    assert_eq!(
        store
            .bump_config_version(f.tenant, unknown)
            .await
            .expect_err("unknown"),
        StorageError::NotFound
    );
    assert_eq!(
        store
            .config_version(f.tenant, unknown)
            .await
            .expect_err("unknown"),
        StorageError::NotFound
    );
}

pub(super) async fn the_same_staff_id_in_two_tenants_never_conflicts<S: Store>(store: S) {
    let a = fixture(&store, 1).await;
    let b_tenant = TenantId::new(Uuid::new_v4());
    store.create_tenant(b_tenant).await.expect("tenant b");
    // The very same staff id, registered in the other tenant.
    store
        .create_staff(b_tenant, a.id(0))
        .await
        .expect("same staff id");
    let b = Fixture {
        tenant: b_tenant,
        staff: a.staff.clone(),
    };

    let (first, second) = tokio::join!(
        store.book(a.book(at(9, 0), &[0])),
        store.book(b.book(at(9, 0), &[0]))
    );
    first.expect("tenant a");
    second.expect("tenant b");
    assert_eq!(appointments(&store, &a, 0).await.len(), 1);
    assert_eq!(appointments(&store, &b, 0).await.len(), 1);
    assert_eq!(store.count_entries(a.tenant).await, 1);
    assert_eq!(store.count_entries(b.tenant).await, 1);
}

pub(super) async fn no_command_reads_or_writes_across_tenants<S: Store>(store: S) {
    let a = fixture(&store, 1).await;
    let b = fixture(&store, 1).await;
    let booked = store.book(a.book(at(9, 0), &[0])).await.expect("book");
    let id = booked.appointment.id;

    // Tenant b names tenant a's appointment and staff: nothing is found.
    assert_eq!(
        store.cancel(b.cancel(id)).await.expect_err("cancel"),
        StorageError::NotFound
    );
    let mut cross_move = b.reschedule(id, 0, at(10, 0));
    cross_move.staff = a.staff[0].clone();
    assert_eq!(
        store.reschedule(cross_move).await.expect_err("move"),
        StorageError::NotFound
    );
    let mut cross_book = b.book(at(11, 0), &[0]);
    cross_book.candidates = a.staff.clone();
    assert_eq!(
        store.book(cross_book).await.expect_err("book"),
        StorageError::NotFound
    );
    let mut cross_block = block(&a, (12, 0), (13, 0));
    cross_block.tenant = b.tenant;
    assert_eq!(
        store.create_block(cross_block).await.expect_err("block"),
        StorageError::NotFound
    );
    let seen = store
        .load_agenda(b.tenant, a.id(0), Fixture::window())
        .await
        .expect("agenda");
    assert!(seen.appointments.is_empty());

    // Tenant a's appointment is untouched.
    assert_eq!(appointments(&store, &a, 0).await.len(), 1);
    assert_eq!(store.count_entries(a.tenant).await, 1);
    assert_eq!(store.count_entries(b.tenant).await, 0);
}
