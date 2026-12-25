//! Changing the members of a business: row-level security, and changes that
//! wait for each other.

use sqlx::{Connection as _, PgConnection, Postgres, Transaction};
use tempro_core::{MemberStore as _, Role, StorageError, TeamChange, TeamError, TenantId};
use tokio::time::{Duration, timeout};

use super::panel::{blocked, set};
use super::support::panel::{OWNER, email, member};
use super::support::team::{ADMIN, adds, replaces, staffed, team};
use super::support::{PostgresEnv, fixture};
use super::{app_conn, postgres, set_tenant};

const NEW: &str = "new@salon.example";
/// The one of the adapter.
const CONFIG_LOCK: i32 = 727_275;

async fn rows(conn: &mut PgConnection, sql: &'static str, tenant: TenantId) -> u64 {
    let done = sqlx::query(sql).bind(tenant.as_uuid()).execute(conn).await;
    done.expect(sql).rows_affected()
}

/// Neither by itself nor for an email whose memberships it may read.
#[tokio::test]
async fn a_tenant_cannot_change_or_remove_the_members_of_another() {
    let env = require_pg!();
    let (a, b) = (staffed(&env.store, 0).await, staffed(&env.store, 0).await);
    let theirs = team(&env.store, b.tenant).await;
    let mut conn = app_conn(&env).await;
    for address in ["", OWNER] {
        let mut tx = conn.begin().await.expect("tx");
        set_tenant(&mut tx, a.tenant.as_uuid()).await;
        set(&mut tx, "app.member_email", address).await;
        let seen: i64 = sqlx::query_scalar("SELECT count(*) FROM members WHERE tenant_id = $1")
            .bind(b.tenant.as_uuid())
            .fetch_one(&mut *tx)
            .await
            .expect("count");
        assert_eq!(seen, i64::from(!address.is_empty()));
        for sql in [
            "UPDATE members SET role = 'professional' WHERE tenant_id = $1",
            "UPDATE members SET staff_id = NULL WHERE tenant_id = $1",
            "DELETE FROM members WHERE tenant_id = $1",
        ] {
            assert_eq!(rows(&mut tx, sql, b.tenant).await, 0, "{address:?} {sql}");
        }
        // Without a condition only the own rows go.
        let own = "DELETE FROM members WHERE $1::uuid IS NOT NULL";
        assert_eq!(rows(&mut tx, own, b.tenant).await, 3, "{address:?}");
        tx.rollback().await.expect("rollback");
    }
    // The email alone, as when somebody signs in.
    let mut tx = conn.begin().await.expect("tx");
    set(&mut tx, "app.member_email", OWNER).await;
    set(&mut tx, "app.panel_sign_in", "on").await;
    for sql in [
        "UPDATE members SET role = 'admin' WHERE tenant_id = $1",
        "DELETE FROM members WHERE tenant_id = $1",
    ] {
        assert_eq!(rows(&mut tx, sql, b.tenant).await, 0, "{sql}");
    }
    tx.commit().await.expect("commit");
    assert_eq!(team(&env.store, b.tenant).await, theirs);
}

/// Takes the turn of whoever changes the configuration of `tenant`: a write
/// waits for it until the transaction ends.
pub(super) async fn take_turn(
    env: &PostgresEnv,
    tenant: TenantId,
) -> Transaction<'static, Postgres> {
    let mut turn = env.admin.begin().await.expect("tx");
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2))")
        .bind(CONFIG_LOCK)
        .bind(tenant.as_uuid().to_string())
        .execute(&mut *turn)
        .await
        .expect("turn");
    turn
}

/// The admin was let in, and their change waits behind the one that ends their
/// role. It even has the version that one makes.
#[tokio::test]
async fn a_change_that_waits_is_judged_by_the_role_of_when_its_turn_comes() {
    let env = require_pg!();
    for (removed, expected) in [(false, TeamError::Forbidden), (true, TeamError::NotAMember)] {
        let s = staffed(&env.store, 0).await;
        let version = team(&env.store, s.tenant).await.version();
        let turn = take_turn(&env, s.tenant).await;
        let ends = if removed {
            TeamChange::Remove(s.admin)
        } else {
            replaces(s.admin, Role::Professional, None)
        };
        let store = env.store.clone();
        let ending =
            tokio::spawn(async move { store.change_team(s.tenant, s.owner, version, ends).await });
        blocked(&env, 1).await;
        let (store, add) = (env.store.clone(), adds(NEW, Role::Professional, None));
        let waiting =
            tokio::spawn(
                async move { store.change_team(s.tenant, s.admin, version + 1, add).await },
            );
        blocked(&env, 2).await;
        turn.commit().await.expect("release");
        assert!(ending.await.expect("task").is_ok());
        let refused = waiting.await.expect("task");
        assert_eq!(refused, Err(StorageError::Team(expected)));
        let after = team(&env.store, s.tenant).await;
        assert_eq!(after.version(), version + 1);
        assert!(after.members().iter().all(|m| m.email != email(NEW)));
    }
}

/// Waiting for longer would hold a connection, and there are few.
#[tokio::test]
async fn changes_to_the_members_wait_their_turn_and_then_give_up() {
    let env = require_pg!();
    let s = staffed(&env.store, 0).await;
    let bare = fixture(&env.store, 0).await.tenant;
    let before = team(&env.store, s.tenant).await;
    let _turns = (take_turn(&env, s.tenant).await, take_turn(&env, bare).await);
    let add = adds(NEW, Role::Professional, None);
    let changing = env
        .store
        .change_team(s.tenant, s.owner, before.version(), add);
    let adding = env.store.add_member(member(s.tenant, NEW, Role::Admin));
    // Also the first owner of a business without settings.
    let first = env.store.add_member(member(bare, ADMIN, Role::Owner));
    let ended = timeout(Duration::from_secs(15), async {
        tokio::join!(changing, adding, first)
    });
    let (changed, added, first) = Box::pin(ended).await.expect("they give up");
    for refused in [changed.map(drop), added, first] {
        assert!(
            matches!(refused, Err(StorageError::Unavailable(_))),
            "{refused:?}"
        );
    }
    assert_eq!(team(&env.store, s.tenant).await, before);
}
