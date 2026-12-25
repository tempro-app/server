//! Changing the settings and the rest of the configuration of a business:
//! row-level security, and changes that wait for somebody else.

use sqlx::Connection as _;
use tempro_core::{
    BusinessDirectory as _, ConfigurationChange, ConfigurationStore as _, CustomerPolicy,
    DisplayName, EmailPreferences, MemberStore as _, Role, SettingsChange, StorageError,
    TeamChange, TeamError,
};
use tokio::time::{Duration, timeout};

use super::panel::blocked;
use super::support::business::{business, configuration};
use super::support::settings::{change_settings, same};
use super::support::team::{Staffed, replaces, staffed};
use super::support::{mins, weekly};
use super::team::take_turn;
use super::{app_conn, postgres, set_tenant};

/// Another name and no emails: nothing a booking depends on.
fn presentation(s: &Staffed) -> SettingsChange {
    SettingsChange {
        name: DisplayName::new("Other").expect("name"),
        emails: EmailPreferences::default(),
        ..same(&s.business.settings)
    }
}

fn policies(s: &Staffed) -> SettingsChange {
    SettingsChange {
        customer_policy: CustomerPolicy::new(mins(0), 1).expect("policy"),
        ..same(&s.business.settings)
    }
}

#[tokio::test]
async fn a_tenant_cannot_change_the_settings_of_another() {
    let env = require_pg!();
    let (a, b) = (staffed(&env.store, 0).await, staffed(&env.store, 0).await);
    let theirs = configuration(&env.store, b.tenant).await;
    let mut conn = app_conn(&env).await;
    let mut tx = conn.begin().await.expect("tx");
    set_tenant(&mut tx, a.tenant.as_uuid()).await;
    let update = "UPDATE business_settings SET email_confirmation = false WHERE tenant_id = $1";
    for (tenant, expected) in [(b.tenant, 0), (a.tenant, 1)] {
        let done = sqlx::query(update).bind(tenant.as_uuid());
        let done = done.execute(&mut *tx).await.expect("update");
        assert_eq!(done.rows_affected(), expected);
    }
    tx.commit().await.expect("commit");
    assert_eq!(configuration(&env.store, b.tenant).await, theirs);
}

/// The admin was let in, and their change waits behind the one that ends their
/// role. It even has the version that one makes.
#[tokio::test]
async fn an_admin_removed_while_their_settings_wait_does_not_save_them() {
    let env = require_pg!();
    for (removed, expected) in [(false, TeamError::Forbidden), (true, TeamError::NotAMember)] {
        let s = staffed(&env.store, 0).await;
        let before = configuration(&env.store, s.tenant).await;
        let version = before.version;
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
        let (store, change) = (env.store.clone(), presentation(&s));
        let waiting = tokio::spawn(async move {
            store
                .change_settings(s.tenant, s.admin, version + 1, change)
                .await
        });
        blocked(&env, 2).await;
        turn.commit().await.expect("release");
        assert!(ending.await.expect("task").is_ok());
        let refused = waiting.await.expect("task");
        assert_eq!(refused, Err(StorageError::Team(expected)));
        let after = configuration(&env.store, s.tenant).await;
        assert_eq!(after.version, version + 1);
        assert_eq!(after.business, before.business);
    }
}

/// Waiting for longer would hold a connection, and there are few.
#[tokio::test]
async fn a_change_of_settings_waits_its_turn_and_then_gives_up() {
    let env = require_pg!();
    let s = staffed(&env.store, 0).await;
    let before = configuration(&env.store, s.tenant).await;
    let _turn = take_turn(&env, s.tenant).await;
    let changing = change_settings(&env.store, &s, presentation(&s));
    let ended = timeout(Duration::from_secs(15), changing).await;
    let refused = ended.expect("it gives up");
    assert!(
        matches!(refused, Err(StorageError::Unavailable(_))),
        "{refused:?}"
    );
    assert_eq!(configuration(&env.store, s.tenant).await, before);
}

/// A booking under way holds its professional: new policies wait for it, and a
/// new name or other emails do not.
#[tokio::test]
async fn only_new_policies_wait_for_the_bookings_under_way() {
    let env = require_pg!();
    let s = staffed(&env.store, 1).await;
    let mut booking = env.admin.begin().await.expect("tx");
    sqlx::query("SELECT 1 FROM staff WHERE id = $1 FOR UPDATE")
        .bind(s.business.fixture.id(0).as_uuid())
        .execute(&mut *booking)
        .await
        .expect("lock");
    let renamed = change_settings(&env.store, &s, presentation(&s));
    let renamed = timeout(Duration::from_secs(5), renamed).await;
    renamed.expect("without waiting").expect("change");

    let before = configuration(&env.store, s.tenant).await;
    let stuck = change_settings(&env.store, &s, policies(&s));
    let stuck = timeout(Duration::from_secs(15), stuck).await;
    let refused = stuck.expect("it gives up");
    assert!(
        matches!(refused, Err(StorageError::Unavailable(_))),
        "{refused:?}"
    );
    assert_eq!(configuration(&env.store, s.tenant).await, before);

    let (store, change, same) = (env.store.clone(), policies(&s), s.clone());
    let waiting = tokio::spawn(async move { change_settings(&store, &same, change).await });
    blocked(&env, 1).await;
    booking.commit().await.expect("booked");
    waiting.await.expect("task").expect("change");
    let stored = env.store.load_business(s.tenant).await.expect("load");
    let stored = stored.expect("configured").settings;
    assert_eq!(stored.customer_policy.max_active_per_phone(), 1);
}

/// Waiting for longer would keep the configuration lock, and with it every
/// other change, for as long as somebody else holds the row.
#[tokio::test]
async fn a_change_from_the_panel_gives_up_on_a_stuck_professional() {
    let env = require_pg!();
    let b = business(&env.store, 2).await;
    let tenant = b.fixture.tenant;
    let before = configuration(&env.store, tenant).await;
    let mut stuck = env.admin.begin().await.expect("tx");
    sqlx::query("SELECT 1 FROM staff WHERE id = $1 FOR UPDATE")
        .bind(b.fixture.id(0).as_uuid())
        .execute(&mut *stuck)
        .await
        .expect("lock");

    let hours = ConfigurationChange::ReplaceHours(weekly(10, 12));
    let changing = env
        .store
        .change_configuration(tenant, before.version, hours);
    let ended = tokio::time::timeout(Duration::from_secs(15), changing).await;
    let refused = ended.expect("it gives up").expect_err("stuck");
    assert!(matches!(refused, StorageError::Unavailable(_)), "{refused}");
    // The versions of the business and of the professionals are part of it.
    assert_eq!(configuration(&env.store, tenant).await, before);
}
