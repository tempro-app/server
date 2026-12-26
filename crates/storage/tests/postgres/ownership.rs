//! Transfers of the ownership: row-level security, what a row may be, and
//! writes that wait for each other.

use jiff::SignedDuration;
use sqlx::Connection as _;
use tempro_core::{
    OwnershipError, OwnershipStore as _, PreviousOwner, Role, StorageError, TransferId,
};
use tokio::time::{Duration, timeout};
use uuid::Uuid;

use super::panel::blocked;
use super::support::ownership::{TransferProbe as _, accepts, forgets, hands_over, offers};
use super::support::team::{ADMIN, staffed, team};
use super::support::{fixture, now};
use super::team::take_turn;
use super::{app_conn, code, postgres, set_tenant};

#[tokio::test]
async fn a_tenant_neither_sees_nor_touches_the_transfers_of_another() {
    let env = require_pg!();
    let (a, b) = (staffed(&env.store, 0).await, staffed(&env.store, 0).await);
    let done = hands_over(b.tenant, ADMIN, PreviousOwner::Admin, now());
    env.store.hand_over_ownership(done).await.expect("done");
    let mut open = offers(&b, b.owner, now());
    open.offer.owner = b.admin;
    env.store.offer_ownership(open).await.expect("offer");

    let mut conn = app_conn(&env).await;
    let mut tx = conn.begin().await.expect("tx");
    set_tenant(&mut tx, a.tenant.as_uuid()).await;
    let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM ownership_transfers")
        .fetch_one(&mut *tx)
        .await
        .expect("count");
    assert_eq!(seen, 0);
    let deleted = sqlx::query("DELETE FROM ownership_transfers")
        .execute(&mut *tx)
        .await;
    assert_eq!(deleted.expect("delete").rows_affected(), 0);
    let refused = sqlx::query(
        "INSERT INTO ownership_transfers \
         (tenant_id, id, previous_owner, completed_at, previous_email, new_email) \
         VALUES ($1, $2, 'admin', now(), 'a@b.example', 'c@d.example')",
    )
    .bind(b.tenant.as_uuid())
    .bind(Uuid::new_v4())
    .execute(&mut *tx)
    .await
    .expect_err("cross-tenant insert");
    assert_eq!(code(&refused), "42501", "{refused}");
    tx.rollback().await.expect("rollback");
    assert_eq!(env.store.transfer_rows(b.tenant).await, (1, 1));
}

/// The checks also hold for whoever writes past the application.
#[tokio::test]
async fn a_row_is_a_whole_offer_or_a_whole_transfer() {
    let env = require_pg!();
    let tenant = fixture(&env.store, 0).await.tenant.as_uuid();
    let offer = "gen_random_uuid(), gen_random_uuid(), now(), now()";
    let none = "NULL, NULL, NULL, NULL";
    let emails = "'a@b.example', 'c@d.example'";
    for (kind, of_offer, completed, addresses, expected) in [
        ("admin", offer, "NULL", "NULL, NULL", ""),
        ("admin", offer, "NULL", "NULL, NULL", "23505"),
        ("leaves", none, "now()", emails, ""),
        ("leaves", none, "now()", emails, ""),
        ("stays", none, "now()", emails, "23514"),
        ("admin", none, "NULL", "NULL, NULL", "23514"),
        ("admin", none, "now()", "NULL, NULL", "23514"),
        ("admin", none, "now()", "'a@b.example', NULL", "23514"),
        ("admin", offer, "now()", emails, "23514"),
        ("admin", offer, "NULL", emails, "23514"),
        (
            "admin",
            "gen_random_uuid(), NULL, now(), now()",
            "NULL",
            "NULL, NULL",
            "23514",
        ),
    ] {
        let sql = format!(
            "INSERT INTO ownership_transfers (tenant_id, id, previous_owner, owner_id, \
             recipient_id, requested_at, expires_at, completed_at, previous_email, new_email) \
             VALUES ($1, gen_random_uuid(), '{kind}', {of_offer}, {completed}, {addresses})"
        );
        let stored = sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
            .bind(tenant)
            .execute(&env.admin)
            .await;
        let found = stored.err().map(|error| code(&error)).unwrap_or_default();
        assert_eq!(found, expected, "{sql}");
    }
}

/// They were let in with an open offer, which is closed when their turn comes.
#[tokio::test]
async fn accepting_is_judged_when_its_turn_comes() {
    let env = require_pg!();
    let s = staffed(&env.store, 0).await;
    let request = offers(&s, s.admin, now());
    let id = request.offer.id;
    env.store.offer_ownership(request).await.expect("offer");
    let turn = take_turn(&env, s.tenant).await;
    let store = env.store.clone();
    let closing =
        tokio::spawn(async move { store.close_transfer(s.tenant, s.owner, id, now()).await });
    blocked(&env, 1).await;
    let (store, accept) = (env.store.clone(), accepts(s.tenant, s.admin, id, now()));
    let accepting = tokio::spawn(async move { store.accept_ownership(accept).await });
    blocked(&env, 2).await;
    turn.commit().await.expect("release");
    assert_eq!(closing.await.expect("task"), Ok(()));
    let refused = Err(StorageError::Ownership(OwnershipError::UnknownTransfer));
    assert_eq!(accepting.await.expect("task"), refused);
    let after = team(&env.store, s.tenant).await;
    assert_eq!(
        (after.members()[0].id, after.members()[0].role),
        (s.owner, Role::Owner)
    );
}

#[tokio::test]
async fn transfers_wait_their_turn_and_then_give_up() {
    let env = require_pg!();
    let s = staffed(&env.store, 0).await;
    let before = team(&env.store, s.tenant).await;
    let _turn = take_turn(&env, s.tenant).await;
    let id = TransferId::new(Uuid::new_v4());
    let store = &env.store;
    let ended = timeout(Duration::from_secs(15), async {
        tokio::join!(
            store.offer_ownership(offers(&s, s.admin, now())),
            store.close_transfer(s.tenant, s.owner, id, now()),
            store.accept_ownership(accepts(s.tenant, s.admin, id, now())),
            store.hand_over_ownership(hands_over(s.tenant, ADMIN, PreviousOwner::Admin, now())),
        )
    });
    let (offered, closed, accepted, handed) = Box::pin(ended).await.expect("they give up");
    for refused in [offered.map(drop), closed, accepted.map(drop), handed] {
        assert!(
            matches!(refused, Err(StorageError::Unavailable(_))),
            "{refused:?}"
        );
    }
    // Reading does not wait.
    assert_eq!(team(store, s.tenant).await, before);
    assert_eq!(
        store.find_transfer(s.tenant, s.owner, now()).await,
        Ok(None)
    );
}

/// Whoever deletes the row at the same time does not hold the worker up.
#[tokio::test]
async fn forgetting_does_not_wait_for_ever() {
    let env = require_pg!();
    let s = staffed(&env.store, 0).await;
    let done = hands_over(s.tenant, ADMIN, PreviousOwner::Admin, now());
    let id = done.transfer;
    env.store.hand_over_ownership(done).await.expect("done");
    let mut other = env.admin.begin().await.expect("tx");
    let deleted = sqlx::query("DELETE FROM ownership_transfers WHERE id = $1").bind(id.as_uuid());
    let deleted = deleted.execute(&mut *other).await.expect("delete");
    assert_eq!(deleted.rows_affected(), 1);
    let month = now() + SignedDuration::from_hours(30 * 24);
    let forgetting = env.store.forget_transfer(forgets(s.tenant, id, month));
    let refused = timeout(Duration::from_secs(15), forgetting).await;
    let refused = refused.expect("it gives up");
    assert!(
        matches!(refused, Err(StorageError::Unavailable(_))),
        "{refused:?}"
    );
}
