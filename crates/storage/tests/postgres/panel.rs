//! Row-level security of the panel: what a tenant, a sign-in and nobody see.

use sqlx::{Connection as _, PgConnection};
use tempro_core::{
    CodeOutcome, CodeRequest, MemberStore as _, Role, SignIn, SignInStore as _, TenantId,
};
use tokio::time::{Duration, sleep};
use uuid::Uuid;

use super::support::business::business;
use super::support::panel::{
    OWNER, PanelProbe as _, answers, asks, device, email, hours, issue, member, opens, session,
    sign_in,
};
use super::support::{PostgresEnv, now};
use super::{app_conn, code, postgres, set_tenant};

const PANEL: [&str; 3] = ["panel_codes", "panel_sessions", "panel_devices"];
const EVA: &str = "eva@salon.example";

pub(super) async fn set(conn: &mut PgConnection, name: &str, value: &str) {
    sqlx::query("SELECT set_config($1, $2, true)")
        .bind(name)
        .bind(value)
        .execute(conn)
        .await
        .expect("setting");
}

async fn count(conn: &mut PgConnection, table: &str) -> i64 {
    let sql = sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}"));
    sqlx::query_scalar(sql)
        .fetch_one(conn)
        .await
        .expect("count")
}

async fn emails(conn: &mut PgConnection) -> Vec<String> {
    sqlx::query_scalar("SELECT email FROM members ORDER BY email")
        .fetch_all(conn)
        .await
        .expect("members")
}

/// Two businesses with an owner each; the first one signed in.
async fn two_owners(env: &PostgresEnv) -> [TenantId; 2] {
    let mut tenants = [TenantId::new(Uuid::nil()); 2];
    for (tenant, owner) in tenants.iter_mut().zip([OWNER, EVA]) {
        *tenant = business(&env.store, 1).await.fixture.tenant;
        let member = member(*tenant, owner, Role::Owner);
        env.store.add_member(member).await.expect("owner");
    }
    sign_in(&env.store, 1, tenants[0], OWNER, now()).await;
    tenants
}

#[tokio::test]
async fn a_tenant_cannot_read_or_write_the_members_of_another() {
    let env = require_pg!();
    let [a, b] = two_owners(&env).await;
    let mut conn = app_conn(&env).await;
    let mut tx = conn.begin().await.expect("tx");
    set_tenant(&mut tx, a.as_uuid()).await;
    assert_eq!(emails(&mut tx).await, [OWNER]);
    let foreign: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM members WHERE tenant_id = $1 OR email = 'eva@salon.example'",
    )
    .bind(b.as_uuid())
    .fetch_one(&mut *tx)
    .await
    .expect("count");
    assert_eq!(foreign, 0);
    // Nor any code, session or device: those belong to no tenant.
    for table in PANEL {
        assert_eq!(count(&mut tx, table).await, 0, "{table}");
    }
    let refused = insert(&mut tx, b).await.expect_err("another tenant");
    assert_eq!(code(&refused), "42501", "{refused}");
}

async fn insert(conn: &mut PgConnection, tenant: TenantId) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO members (tenant_id, id, email, role) \
         VALUES ($1, gen_random_uuid(), 'mallory@salon.example', 'admin')",
    )
    .bind(tenant.as_uuid())
    .execute(conn)
    .await
    .map(drop)
}

#[tokio::test]
async fn a_sign_in_sees_the_memberships_of_its_email_only() {
    let env = require_pg!();
    let [a, _] = two_owners(&env).await;
    let mut conn = app_conn(&env).await;
    // Without any setting: nobody.
    assert_eq!(count(&mut conn, "members").await, 0);
    let mut tx = conn.begin().await.expect("tx");
    for (value, expected) in [("", &[][..]), ("%", &[]), (EVA, &[EVA])] {
        set(&mut tx, "app.member_email", value).await;
        assert_eq!(emails(&mut tx).await, expected, "{value:?}");
    }
    // Nothing else of that business, and it writes nowhere.
    for table in ["tenants", "staff", "business_settings", "jobs"] {
        assert_eq!(count(&mut tx, table).await, 0, "{table}");
    }
    let refused = insert(&mut tx, a).await.expect_err("no tenant");
    assert_eq!(code(&refused), "42501", "{refused}");
}

#[tokio::test]
async fn only_a_sign_in_sees_codes_sessions_and_devices() {
    let env = require_pg!();
    two_owners(&env).await;
    let mut conn = app_conn(&env).await;
    let mut tx = conn.begin().await.expect("tx");
    set(&mut tx, "app.job_worker", "on").await;
    for value in ["", "off", "true", "ON"] {
        set(&mut tx, "app.panel_sign_in", value).await;
        for table in PANEL {
            assert_eq!(count(&mut tx, table).await, 0, "{table} {value:?}");
        }
    }
    set(&mut tx, "app.panel_sign_in", "on").await;
    for table in PANEL {
        assert_eq!(count(&mut tx, table).await, 1, "{table}");
    }
    assert_eq!(count(&mut tx, "members").await, 0);
}

#[tokio::test]
async fn the_settings_never_outlive_their_transaction() {
    let env = require_pg!();
    let [a, _] = two_owners(&env).await;
    let options = env.store.pool().connect_options().as_ref().clone();
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(1)
        .connect_with(options)
        .await
        .expect("pool");
    let store = tempro_storage::PostgresStore::from_pool(pool);
    let later = now() + hours(2);
    sign_in(&store, 2, a, OWNER, later).await;
    let found = store.memberships(email(OWNER)).await.expect("memberships");
    assert_eq!(found.len(), 1);
    let mut conn = store.pool().acquire().await.expect("connection");
    for table in PANEL.into_iter().chain(["members", "jobs"]) {
        assert_eq!(count(&mut conn, table).await, 0, "{table}");
    }
}

#[tokio::test]
async fn a_removed_member_has_nothing_left_at_once() {
    let env = require_pg!();
    let [a, _] = two_owners(&env).await;
    let later = now() + hours(2);
    let asked = env.store.request_code(asks(2, OWNER, later)).await;
    assert_eq!(asked, Ok(CodeOutcome::Accepted));
    let issued = env.store.issue_code(issue(2, a, "123456", later)).await;
    assert!(issued.expect("issue").is_some());

    sqlx::query("DELETE FROM members WHERE email = $1")
        .bind(OWNER)
        .execute(&env.admin)
        .await
        .expect("remove");
    assert_eq!(env.store.memberships(email(OWNER)).await, Ok(vec![]));
    // The code on its way opens nothing.
    let done = opens(&env.store, answers(2, "123456", later)).await;
    assert_eq!(done, Ok(false));
    let opened = env.store.find_session(session(2), later).await;
    assert_eq!(opened, Ok(None));
}

#[tokio::test]
async fn members_and_codes_keep_their_email() {
    let env = require_pg!();
    let [a, _] = two_owners(&env).await;
    let mut conn = app_conn(&env).await;
    for sql in [
        "UPDATE members SET email = 'x@y.example'",
        "UPDATE members SET id = gen_random_uuid()",
        "UPDATE members SET tenant_id = gen_random_uuid()",
        "UPDATE members SET created_at = now()",
        "UPDATE panel_codes SET email = 'x@y.example'",
        "UPDATE panel_sessions SET email = 'x@y.example'",
        "UPDATE panel_devices SET email = 'x@y.example'",
    ] {
        let mut tx = conn.begin().await.expect("tx");
        set_tenant(&mut tx, a.as_uuid()).await;
        set(&mut tx, "app.panel_sign_in", "on").await;
        let refused = sqlx::query(sql).execute(&mut *tx).await;
        assert_eq!(code(&refused.expect_err(sql)), "42501", "{sql}");
        tx.rollback().await.expect("rollback");
    }
}

/// Waits until `count` connections of this database wait for a lock.
pub(super) async fn blocked(env: &PostgresEnv, count: i64) {
    for _ in 0..500 {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity \
             WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(&env.admin)
        .await
        .expect("activity");
        if waiting >= count {
            return;
        }
        sleep(Duration::from_millis(10)).await;
    }
    panic!("{count} connections never waited");
}

/// The clean-up removes an old request that its slot never closed, while
/// somebody who has the turn of that slot closes it.
#[tokio::test]
async fn the_clean_up_holds_nothing_while_it_waits_for_its_turn() {
    let env = require_pg!();
    two_owners(&env).await;
    let first = env.store.request_code(asks(2, OWNER, now())).await;
    assert_eq!(first, Ok(CodeOutcome::Accepted));

    let mut turn = env.admin.begin().await.expect("tx");
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended(encode(slot, 'hex'), 0)) \
         FROM panel_codes WHERE closed_at IS NULL",
    )
    .execute(&mut *turn)
    .await
    .expect("turn");
    let store = env.store.clone();
    let later = now() + hours(25);
    let second = tokio::spawn(async move { store.request_code(asks(3, OWNER, later)).await });
    blocked(&env, 1).await;
    let closed = sqlx::query("UPDATE panel_codes SET closed_at = now() WHERE closed_at IS NULL")
        .execute(&mut *turn)
        .await;
    assert_eq!(closed.expect("no deadlock").rows_affected(), 1);
    turn.commit().await.expect("commit");
    let second = second.await.expect("task");
    assert_eq!(second, Ok(CodeOutcome::Accepted));
}

/// It has the right code and is about to store its session.
#[tokio::test]
async fn a_sign_in_under_way_does_not_survive_signing_out_everywhere() {
    let env = require_pg!();
    let [a, b] = two_owners(&env).await;
    sign_in(&env.store, 2, b, EVA, now()).await;
    let asked = env.store.request_code(asks(3, OWNER, now())).await;
    assert_eq!(asked, Ok(CodeOutcome::Accepted));
    let issued = env.store.issue_code(issue(3, a, "123456", now())).await;
    assert!(issued.expect("issue").is_some());

    // The browser had the session of somebody else, whose row is in use.
    let mut held = env.admin.begin().await.expect("tx");
    sqlx::query("SELECT 1 FROM panel_sessions WHERE email = $1 FOR UPDATE")
        .bind(EVA)
        .execute(&mut *held)
        .await
        .expect("held");
    let answer = SignIn {
        old_session: Some(session(2)),
        ..answers(3, "123456", now())
    };
    let store = env.store.clone();
    let signing_in = tokio::spawn(async move { opens(&store, answer).await });
    blocked(&env, 1).await;
    let store = env.store.clone();
    let everywhere =
        tokio::spawn(async move { store.sign_out_everywhere(email(OWNER), now()).await });
    // It has to wait for the sign-in, or it would miss the session.
    blocked(&env, 2).await;
    held.commit().await.expect("release");
    assert_eq!(signing_in.await.expect("task"), Ok(true));
    assert_eq!(everywhere.await.expect("task"), Ok(()));
    for n in [1, 3] {
        let found = env.store.find_session(session(n), now()).await;
        assert_eq!(found, Ok(None), "{n}");
    }
}

/// A browser that signed in before asks in a slot of its own.
#[tokio::test]
async fn a_request_under_way_does_not_survive_signing_out_everywhere() {
    let env = require_pg!();
    let [a, _] = two_owners(&env).await;
    let known = |n| CodeRequest {
        device: Some(device(1)),
        ..asks(n, OWNER, now())
    };
    let first = env.store.request_code(known(2)).await;
    assert_eq!(first, Ok(CodeOutcome::Accepted));

    let mut turn = env.admin.begin().await.expect("tx");
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended(encode(slot, 'hex'), 0)) \
         FROM panel_codes WHERE closed_at IS NULL",
    )
    .execute(&mut *turn)
    .await
    .expect("turn");
    let (store, request) = (env.store.clone(), known(3));
    let asking = tokio::spawn(async move { store.request_code(request).await });
    blocked(&env, 1).await;
    let store = env.store.clone();
    let everywhere =
        tokio::spawn(async move { store.sign_out_everywhere(email(OWNER), now()).await });
    // It has to wait for the request, or it would miss it.
    blocked(&env, 2).await;
    turn.commit().await.expect("release");
    assert_eq!(asking.await.expect("task"), Ok(CodeOutcome::Accepted));
    assert_eq!(everywhere.await.expect("task"), Ok(()));
    let issued = env.store.issue_code(issue(3, a, "123456", now())).await;
    assert!(issued.expect("issue").is_none());
}

/// The write fails, and then only its commit does.
#[tokio::test]
async fn a_session_works_when_its_last_use_cannot_be_stored() {
    let env = require_pg!();
    two_owners(&env).await;
    let later = now() + hours(2);
    let is_live = async || {
        let found = env.store.find_session(session(1), later).await;
        assert!(found.expect("session").is_some());
    };
    let admin = async |sql: &'static str| {
        sqlx::raw_sql(sql).execute(&env.admin).await.expect(sql);
    };
    admin(
        "CREATE FUNCTION refuse() RETURNS trigger LANGUAGE plpgsql \
         AS $$ BEGIN RAISE EXCEPTION 'refused'; END $$; \
         CREATE TRIGGER refuse BEFORE UPDATE ON panel_sessions \
         FOR EACH ROW EXECUTE FUNCTION refuse()",
    )
    .await;
    is_live().await;
    admin(
        "DROP TRIGGER refuse ON panel_sessions; \
         CREATE CONSTRAINT TRIGGER refuse AFTER UPDATE ON panel_sessions \
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION refuse()",
    )
    .await;
    is_live().await;
}

/// The oldest one stays while it is in use, and goes with the next sign-in.
#[tokio::test]
async fn forgetting_old_browsers_never_waits() {
    let env = require_pg!();
    let [a, _] = two_owners(&env).await;
    let signs_in = async |n: u8| {
        let at = now() + hours(2 * i64::from(n));
        let signing_in = sign_in(&env.store, n, a, OWNER, at);
        let done = tokio::time::timeout(Duration::from_secs(5), signing_in).await;
        done.expect("no wait");
        env.store.panel_rows().await[2]
    };
    for n in 2..=10 {
        signs_in(n).await;
    }
    let mut held = env.admin.begin().await.expect("tx");
    let oldest = "SELECT 1 FROM panel_devices ORDER BY created_at LIMIT 1 FOR UPDATE";
    sqlx::query(oldest).execute(&mut *held).await.expect("held");
    assert_eq!(signs_in(11).await, 11);
    held.commit().await.expect("release");
    assert_eq!(signs_in(12).await, 10);
}
