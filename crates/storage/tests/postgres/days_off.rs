//! What the table of the days off refuses, and how its count is served.

use sqlx::Connection as _;
use uuid::Uuid;

use super::support::{at, fixture};
use super::{admin_conn, app_conn, code, postgres, secs, set_tenant};
use tempro_core::BookingStore as _;

const INSERT: &str = "INSERT INTO days_off (tenant_id, id, staff_id, first_day, last_day, reason) \
                      VALUES ($1, $2, $3, $4::date, $5::date, $6)";

#[tokio::test]
async fn the_table_refuses_what_the_domain_does_and_other_tenants() {
    let env = require_pg!();
    let (a, b) = (fixture(&env.store, 1).await, fixture(&env.store, 1).await);
    let (tenant, own, theirs) = (a.tenant.as_uuid(), a.id(0).as_uuid(), b.id(0).as_uuid());
    let mut conn = app_conn(&env).await;
    let long = "x".repeat(201);
    for (name, tenant, staff, days, reason, expected) in [
        (
            "inverted",
            tenant,
            own,
            ("2030-03-05", "2030-03-04"),
            None,
            "23514",
        ),
        (
            "empty reason",
            tenant,
            own,
            ("2030-03-04", "2030-03-04"),
            Some(""),
            "23514",
        ),
        (
            "long reason",
            tenant,
            own,
            ("2030-03-04", "2030-03-04"),
            Some(&*long),
            "23514",
        ),
        (
            "staff of another",
            tenant,
            theirs,
            ("2030-03-04", "2030-03-04"),
            None,
            "23503",
        ),
        (
            "another tenant",
            b.tenant.as_uuid(),
            theirs,
            ("2030-03-04", "2030-03-04"),
            None,
            "42501",
        ),
    ] {
        let mut tx = conn.begin().await.expect("tx");
        set_tenant(&mut tx, a.tenant.as_uuid()).await;
        let refused = sqlx::query(INSERT)
            .bind(tenant)
            .bind(Uuid::new_v4())
            .bind(staff)
            .bind(days.0)
            .bind(days.1)
            .bind(reason)
            .execute(&mut *tx)
            .await
            .expect_err(name);
        assert_eq!(code(&refused), expected, "{name}: {refused}");
        tx.rollback().await.expect("rollback");
    }
    let changed = sqlx::query("UPDATE days_off SET reason = NULL")
        .execute(&mut conn)
        .await
        .expect_err("never changed");
    assert_eq!(code(&changed), "42501");
}

#[tokio::test]
async fn counting_the_affected_appointments_uses_the_exclusion_index() {
    let env = require_pg!();
    let f = fixture(&env.store, 1).await;
    env.store.book(f.book(at(9, 0), &[0])).await.expect("book");
    let mut conn = admin_conn(&env).await;
    let mut tx = conn.begin().await.expect("tx");
    sqlx::query("SET LOCAL enable_seqscan = off")
        .execute(&mut *tx)
        .await
        .expect("set");
    let plan: Vec<String> = sqlx::query_scalar(
        "EXPLAIN SELECT count(*) FROM agenda_entries \
         WHERE tenant_id = $1 AND staff_id = $2 AND status = 'active' AND kind = 'appointment' \
           AND tstzrange(start_at, blocked_until, '[)') \
               && tstzrange(to_timestamp($3::bigint), to_timestamp($4::bigint), '[)') \
           AND start_at >= to_timestamp($3::bigint)",
    )
    .bind(f.tenant.as_uuid())
    .bind(f.id(0).as_uuid())
    .bind(secs(0, 0))
    .bind(secs(23, 0))
    .fetch_all(&mut *tx)
    .await
    .expect("plan");
    let plan = plan.join("\n");
    assert!(plan.contains("agenda_entries_no_overlap"), "{plan}");
}
