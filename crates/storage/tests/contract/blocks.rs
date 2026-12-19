//! Time blocks and loading a day's agenda.

use std::collections::BTreeSet;

use tempro_core::{BlockId, BlockRequest, Rejection, StaffId, StorageError};
use uuid::Uuid;

use super::block;
use super::support::{Fixture, Store, at, fixture, mins, range};

pub(super) async fn blocks_merge_overlapping_blocks_and_keep_adjacent_ones<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let first = store
        .create_block(block(&f, (12, 0), (13, 0)))
        .await
        .expect("first");
    assert!(first.merged.is_empty());
    let second = store
        .create_block(block(&f, (12, 30), (14, 0)))
        .await
        .expect("second");
    assert_eq!(second.merged, [first.block]);
    assert_eq!(second.range, range(at(12, 0), at(14, 0)));
    // Touching is not overlapping: stays a separate block.
    let third = store
        .create_block(block(&f, (14, 0), (15, 0)))
        .await
        .expect("third");
    assert!(third.merged.is_empty());
    // A request covering several blocks swallows all of them.
    let wide = store
        .create_block(block(&f, (11, 0), (16, 0)))
        .await
        .expect("wide");
    assert_eq!(wide.merged.len(), 2);
    assert_eq!(wide.range, range(at(11, 0), at(16, 0)));

    let loaded = store
        .load_agenda(f.tenant, f.id(0), Fixture::window())
        .await
        .expect("agenda");
    assert_eq!(loaded.blocks, [range(at(11, 0), at(16, 0))]);
    // Blocks are removed from the working time.
    assert_eq!(
        store
            .book(f.book(at(12, 0), &[0]))
            .await
            .expect_err("blocked"),
        StorageError::Rejected(Rejection::OutsideWorkingHours)
    );
}

pub(super) async fn blocking_over_an_active_appointment_lists_the_conflicts<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let early = store.book(f.book(at(9, 0), &[0])).await.expect("early");
    let late = store.book(f.book(at(9, 30), &[0])).await.expect("late");
    store
        .book(f.book(at(11, 0), &[0]))
        .await
        .expect("outside the block");

    let error = store
        .create_block(block(&f, (8, 30), (10, 0)))
        .await
        .expect_err("conflict");
    let StorageError::BlockConflict(conflicts) = error else {
        panic!("expected a conflict, got {error:?}");
    };
    let ids: BTreeSet<_> = conflicts.iter().map(|c| c.id).collect();
    assert_eq!(
        ids,
        BTreeSet::from([early.appointment.id, late.appointment.id])
    );
    assert_eq!(
        store.count_entries(f.tenant).await,
        3,
        "nothing was written"
    );

    // Once the appointments move away the block fits.
    store
        .cancel(f.cancel(early.appointment.id))
        .await
        .expect("cancel");
    store
        .cancel(f.cancel(late.appointment.id))
        .await
        .expect("cancel");
    store
        .create_block(block(&f, (8, 30), (10, 0)))
        .await
        .expect("block");
}

pub(super) async fn concurrent_overlapping_blocks_end_up_merged<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let mut tasks = Vec::new();
    // Chained ranges [12:00+10i, 12:30+10i): each overlaps its neighbours.
    for i in 0..10_i64 {
        let request = BlockRequest {
            tenant: f.tenant,
            staff: f.id(0),
            block: BlockId::new(Uuid::new_v4()),
            range: range(at(12, 0) + mins(10 * i), at(12, 30) + mins(10 * i)),
        };
        let store = store.clone();
        tasks.push(tokio::spawn(
            async move { store.create_block(request).await },
        ));
    }
    for task in tasks {
        task.await.expect("task").expect("every block succeeds");
    }
    let loaded = store
        .load_agenda(f.tenant, f.id(0), Fixture::window())
        .await
        .expect("agenda");
    assert_eq!(loaded.blocks, [range(at(12, 0), at(14, 0))]);
}

pub(super) async fn blocks_of_unknown_staff_are_not_found<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    let mut request = block(&f, (12, 0), (13, 0));
    request.staff = StaffId::new(Uuid::new_v4());
    assert_eq!(
        store.create_block(request).await.expect_err("unknown"),
        StorageError::NotFound
    );
}

// ------------------------------------------------------------ agenda loading

pub(super) async fn agenda_loading_uses_interval_intersection<S: Store>(store: S) {
    let f = fixture(&store, 1).await;
    // A vacation that started days before the window and one far away.
    for (from, to) in [
        (at(0, 0) - mins(60 * 24 * 3), at(0, 0) + mins(60)),
        (at(0, 0) + mins(60 * 24 * 30), at(0, 0) + mins(60 * 24 * 31)),
    ] {
        store
            .create_block(BlockRequest {
                tenant: f.tenant,
                staff: f.id(0),
                block: BlockId::new(Uuid::new_v4()),
                range: range(from, to),
            })
            .await
            .expect("block");
    }
    store
        .book(f.book(at(9, 0), &[0]))
        .await
        .expect("appointment");

    let load = |window| store.load_agenda(f.tenant, f.id(0), window);
    let day = load(range(at(0, 0), at(0, 0) + mins(60 * 24)))
        .await
        .expect("day");
    assert_eq!(day.blocks.len(), 1, "the long block intersects the day");
    assert_eq!(day.appointments.len(), 1);

    // Half-open: touching a window from outside is not an intersection.
    let after_block = load(range(at(0, 0) + mins(60), at(9, 0))).await.expect("a");
    assert!(after_block.blocks.is_empty() && after_block.appointments.is_empty());
    let before_appointment = load(range(at(8, 0), at(9, 0))).await.expect("b");
    assert!(before_appointment.appointments.is_empty());
    let after_appointment = load(range(at(9, 30), at(10, 0))).await.expect("c");
    assert!(after_appointment.appointments.is_empty());
    let inside = load(range(at(9, 29), at(10, 0))).await.expect("d");
    assert_eq!(inside.appointments.len(), 1);
}
