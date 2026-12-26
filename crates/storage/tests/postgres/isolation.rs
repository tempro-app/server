//! Row-level security and grants, as the non-owner application role.

use sqlx::{Connection as _, Row as _};
use tempro_core::{
    BookingEmail, BookingEmailStore as _, BookingStore as _, ConfigurationChange, EmailRequest,
    JobId,
};
use uuid::Uuid;

use super::support::business::{business, change, day_off, token};
use super::support::{DAY, at, fixture, now};
use super::{app_conn, code, insert_entry, postgres, secs, set_tenant};

#[tokio::test]
async fn the_application_role_is_not_an_owner_superuser_or_bypassrls() {
    let env = require_pg!();
    let mut conn = app_conn(&env).await;
    let role = sqlx::query(
        "SELECT current_user::text, rolsuper, rolbypassrls FROM pg_roles WHERE rolname = current_user",
    )
    .fetch_one(&mut conn)
    .await
    .expect("role");
    assert_eq!(role.get::<String, _>(0), "tempro_app");
    assert!(!role.get::<bool, _>(1), "superuser");
    assert!(!role.get::<bool, _>(2), "bypassrls");

    let owners: Vec<String> = sqlx::query_scalar(
        "SELECT tableowner::text FROM pg_tables \
         WHERE schemaname = 'public'",
    )
    .fetch_all(&mut conn)
    .await
    .expect("owners");
    assert!(!owners.is_empty());
    assert!(owners.iter().all(|owner| owner != "tempro_app"));
}

/// Tables without row-level security, and why. Everything else is
/// tenant-scoped: a new table fails the test below until it has a policy.
const NOT_TENANT_SCOPED: [&str; 5] = [
    // Resolves the tenant, so it is read before there is one.
    "business_slugs",
    // Bookkeeping of the migrations; the application role has no access.
    "_sqlx_migrations",
    // Of an email, not of a tenant. They have a policy of their own, below.
    "panel_codes",
    "panel_devices",
    "panel_sessions",
];

#[tokio::test]
async fn every_tenant_table_enables_and_forces_rls_with_using_and_with_check() {
    let env = require_pg!();
    let tables = sqlx::query(
        "SELECT c.relname::text, c.relrowsecurity, c.relforcerowsecurity, \
                count(p.*) FILTER (WHERE p.policyname = 'tenant_isolation' AND p.cmd = 'ALL' \
                    AND p.qual IS NOT NULL AND p.with_check IS NOT NULL) = 1, \
                array_agg(p.policyname::text ORDER BY p.policyname) \
                    FILTER (WHERE p.policyname <> 'tenant_isolation') \
         FROM pg_class c \
         LEFT JOIN pg_policies p ON p.tablename = c.relname AND p.schemaname = 'public' \
         WHERE c.relnamespace = 'public'::regnamespace AND c.relkind = 'r' \
         GROUP BY c.oid ORDER BY c.relname",
    )
    .fetch_all(&env.admin)
    .await
    .expect("tables");
    let mut scoped = Vec::new();
    for row in tables {
        let table: String = row.get(0);
        if NOT_TENANT_SCOPED.contains(&table.as_str()) {
            continue;
        }
        assert!(row.get::<bool, _>(1), "{table}: ENABLE ROW LEVEL SECURITY");
        assert!(row.get::<bool, _>(2), "{table}: FORCE ROW LEVEL SECURITY");
        assert!(
            row.get::<Option<bool>, _>(3).unwrap_or_default(),
            "{table}: the tenant policy with USING and WITH CHECK"
        );
        let others: Option<Vec<String>> = row.get(4);
        let expected: &[&str] = match table.as_str() {
            "jobs" => &[
                "job_worker_delete",
                "job_worker_select",
                "job_worker_update",
            ],
            "members" => &["member_by_email"],
            _ => &[],
        };
        assert_eq!(others.unwrap_or_default(), expected, "{table}: policies");
        scoped.push(table);
    }
    assert_eq!(
        scoped,
        [
            "agenda_entries",
            "booking_email_tokens",
            "bookings",
            "business_hours",
            "business_settings",
            "days_off",
            "idempotency_keys",
            "jobs",
            "members",
            "ownership_transfers",
            "services",
            "staff",
            "staff_services",
            "staff_shifts",
            "tenants",
        ]
    );
}

/// Without a tenant to tell rows apart, only a sign-in opens these tables.
#[tokio::test]
async fn the_tables_of_the_sign_in_force_their_only_policy() {
    let env = require_pg!();
    let condition = "(current_setting('app.panel_sign_in'::text, true) = 'on'::text)";
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_class c \
         JOIN pg_policies p ON p.tablename = c.relname AND p.schemaname = 'public' \
         WHERE c.relnamespace = 'public'::regnamespace AND c.relname LIKE 'panel\\_%' \
           AND c.relrowsecurity AND c.relforcerowsecurity \
         GROUP BY c.oid \
         HAVING count(*) = 1 AND bool_and(p.policyname = 'panel_sign_in' AND p.cmd = 'ALL' \
           AND p.qual = $1 AND p.with_check = $1) \
         ORDER BY 1",
    )
    .bind(condition)
    .fetch_all(&env.admin)
    .await
    .expect("tables");
    assert_eq!(tables, ["panel_codes", "panel_devices", "panel_sessions"]);
}

/// What the application role may do with each table added for the public API.
#[tokio::test]
async fn the_application_role_has_minimal_grants() {
    let env = require_pg!();
    for (table, expected) in [
        ("business_slugs", "INSERT,SELECT"),
        ("bookings", "INSERT,SELECT"),
        ("booking_email_tokens", "INSERT,SELECT"),
        ("business_settings", "INSERT,SELECT,UPDATE"),
        ("services", "INSERT,SELECT,UPDATE"),
        ("business_hours", "DELETE,INSERT,SELECT"),
        ("staff_shifts", "DELETE,INSERT,SELECT"),
        ("staff_services", "DELETE,INSERT,SELECT"),
        ("days_off", "DELETE,INSERT,SELECT"),
        // Plus UPDATE of some columns: see the tests of the jobs and the panel.
        ("jobs", "DELETE,INSERT,SELECT"),
        ("members", "DELETE,INSERT,SELECT"),
        ("ownership_transfers", "DELETE,INSERT,SELECT"),
        ("panel_codes", "DELETE,INSERT,SELECT"),
        ("panel_sessions", "DELETE,INSERT,SELECT"),
        ("panel_devices", "DELETE,INSERT,SELECT"),
    ] {
        let granted: String = sqlx::query_scalar(
            "SELECT string_agg(privilege_type::text, ',' ORDER BY privilege_type::text) \
             FROM information_schema.role_table_grants \
             WHERE grantee = 'tempro_app' AND table_name = $1",
        )
        .bind(table)
        .fetch_one(&env.admin)
        .await
        .expect("grants");
        assert_eq!(granted, expected, "{table}");
    }
}

#[tokio::test]
async fn the_configuration_and_bookings_of_a_tenant_are_invisible_to_another() {
    let env = require_pg!();
    let (a, b) = (
        business(&env.store, 1).await.fixture,
        business(&env.store, 1).await,
    );
    let booked = b.book_for(&env.store, "+34600111222", at(9, 0), &[0]).await;
    let b = b.fixture;
    let request = EmailRequest {
        tenant: b.tenant,
        booking: booked.appointment.booking,
        email: BookingEmail::Confirmation,
        job: JobId::new(Uuid::new_v4()),
        now: now(),
        next: JobId::new(Uuid::new_v4()),
        token: token(7).hash(),
    };
    env.store.prepare_email(request).await.expect("token");
    let holiday = ConfigurationChange::AddDayOff {
        day_off: day_off(None, DAY, DAY),
        now: now(),
    };
    change(&env.store, b.tenant, holiday).await;
    let mut conn = app_conn(&env).await;
    let mut tx = conn.begin().await.expect("tx");
    set_tenant(&mut tx, a.tenant.as_uuid()).await;
    for table in [
        "booking_email_tokens",
        "bookings",
        "business_settings",
        "business_hours",
        "days_off",
        "services",
        "staff_services",
        "staff_shifts",
    ] {
        let count = |tenant: Uuid| {
            sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
                "SELECT count(*) FROM {table} WHERE tenant_id = $1"
            )))
            .bind(tenant)
        };
        let foreign = count(b.tenant.as_uuid());
        assert_eq!(
            foreign.fetch_one(&mut *tx).await.expect("count"),
            0,
            "{table}"
        );
        let stored = count(b.tenant.as_uuid());
        assert_ne!(
            stored.fetch_one(&env.admin).await.expect("count"),
            0,
            "{table}"
        );
    }
    // Nor can it write there.
    let refused = sqlx::query(
        "INSERT INTO business_hours (tenant_id, weekday, start_minute, end_minute) \
         VALUES ($1, 1, 0, 1)",
    )
    .bind(b.tenant.as_uuid())
    .execute(&mut *tx)
    .await
    .expect_err("cross-tenant insert");
    assert_eq!(code(&refused), "42501", "{refused}");
}

#[tokio::test]
async fn rls_denies_cross_tenant_reads_and_writes_to_the_application_role() {
    let env = require_pg!();
    let (a, b) = (fixture(&env.store, 1).await, fixture(&env.store, 1).await);
    let booked = env.store.book(a.book(at(9, 0), &[0])).await.expect("book");
    let mut conn = app_conn(&env).await;

    // Scoped to tenant b: tenant a's rows do not exist.
    let mut tx = conn.begin().await.expect("tx");
    set_tenant(&mut tx, b.tenant.as_uuid()).await;
    for table in ["agenda_entries", "staff", "tenants"] {
        let visible: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT count(*) FROM {table} WHERE {} = $1",
            if table == "tenants" {
                "id"
            } else {
                "tenant_id"
            }
        )))
        .bind(a.tenant.as_uuid())
        .fetch_one(&mut *tx)
        .await
        .expect("count");
        assert_eq!(visible, 0, "{table} of tenant a is invisible to tenant b");
    }
    // Writes into another tenant's partition are refused (WITH CHECK).
    let refused = insert_entry(
        &mut tx,
        a.tenant.as_uuid(),
        a.id(0).as_uuid(),
        "block",
        (secs(14, 0), None, secs(15, 0)),
        "active",
    )
    .await
    .expect_err("cross-tenant insert");
    assert_eq!(code(&refused), "42501", "{refused}");
    tx.rollback().await.expect("rollback");

    // Updates and deletes see no rows.
    let mut tx = conn.begin().await.expect("tx");
    set_tenant(&mut tx, b.tenant.as_uuid()).await;
    let updated = sqlx::query("UPDATE agenda_entries SET status = 'cancelled' WHERE id = $1")
        .bind(booked.appointment.id.as_uuid())
        .execute(&mut *tx)
        .await
        .expect("update");
    assert_eq!(updated.rows_affected(), 0);
    tx.rollback().await.expect("rollback");

    // No tenant at all: fail closed.
    let none: i64 = sqlx::query_scalar("SELECT count(*) FROM agenda_entries")
        .fetch_one(&mut conn)
        .await
        .expect("count");
    assert_eq!(none, 0);

    // The owner's rows are intact.
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM agenda_entries WHERE status = 'active'")
            .fetch_one(&env.admin)
            .await
            .expect("count");
    assert_eq!(stored, 1);
}

#[tokio::test]
async fn the_tenant_is_scoped_to_the_transaction_never_to_the_session() {
    let env = require_pg!();
    let a = fixture(&env.store, 1).await;
    env.store.book(a.book(at(9, 0), &[0])).await.expect("book");
    let mut conn = app_conn(&env).await;

    let mut tx = conn.begin().await.expect("tx");
    set_tenant(&mut tx, a.tenant.as_uuid()).await;
    let inside: i64 = sqlx::query_scalar("SELECT count(*) FROM agenda_entries")
        .fetch_one(&mut *tx)
        .await
        .expect("count");
    assert_eq!(inside, 1);
    tx.commit().await.expect("commit");

    // Same session, next transaction: the setting did not leak.
    let leaked: i64 = sqlx::query_scalar("SELECT count(*) FROM agenda_entries")
        .fetch_one(&mut conn)
        .await
        .expect("count");
    assert_eq!(leaked, 0);
    let setting: Option<String> =
        sqlx::query_scalar("SELECT current_setting('app.tenant_id', true)")
            .fetch_one(&mut conn)
            .await
            .expect("setting");
    assert!(setting.unwrap_or_default().is_empty());
}
