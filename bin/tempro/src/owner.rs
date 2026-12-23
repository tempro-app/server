//! `tempro owner add`: the first owner of a business, added by whoever runs
//! the server. Everybody else will be named from the panel.

use anyhow::{Context as _, bail};
use tempro_core::{
    BusinessDirectory, Entropy as _, MemberEmail, MemberStore, NewMember, Role, Slug, StorageError,
    UserId,
};
use uuid::Builder;

use crate::system::SystemEntropy;

/// Adds `email` as the owner of `business`. Never replaces anything.
///
/// # Errors
/// An unknown business, one that has an owner, an email that is invalid or
/// already a member, or a storage failure.
pub(crate) async fn add<S>(store: &S, business: &str, email: &str) -> anyhow::Result<()>
where
    S: BusinessDirectory + MemberStore,
{
    let email = MemberEmail::new(email).context("--email")?;
    let slug = Slug::new(business).context("--business")?;
    let tenant = store.find_tenant(&slug).await;
    let tenant = tenant.context("looking for the business (is the database migrated?)")?;
    let Some(tenant) = tenant else {
        bail!("there is no business called {business:?}");
    };
    let random = SystemEntropy.random()?;
    let bytes = core::array::from_fn(|i| random[i]);
    let owner = NewMember {
        tenant,
        member: UserId::new(Builder::from_random_bytes(bytes).into_uuid()),
        email,
        role: Role::Owner,
        staff: None,
    };
    match store.add_member(owner).await {
        Ok(()) => Ok(()),
        Err(StorageError::OwnerExists) => bail!("{business:?} already has an owner"),
        Err(StorageError::AlreadyMember) => {
            bail!("that email is already a member of {business:?}")
        }
        Err(other) => Err(other).context("adding the owner"),
    }
}

#[cfg(test)]
mod tests {
    use tempro_storage::SqliteStore;

    use super::*;
    use crate::database::tests::TempSqlite;
    use crate::demo;

    /// The demo business without anybody in the panel.
    async fn business() -> TempSqlite {
        let db = TempSqlite::new().await;
        demo::seed(&db.store).await.expect("seed");
        let nobody = sqlx::query("DELETE FROM members");
        nobody.execute(db.store.pool()).await.expect("delete");
        db
    }

    async fn role(store: &SqliteStore, email: &str) -> Option<Role> {
        let email = MemberEmail::new(email).expect("email");
        let found = store.memberships(email).await.expect("memberships");
        found.first().map(|membership| membership.role)
    }

    #[tokio::test]
    async fn the_first_owner_is_added_and_never_replaced() {
        let db = business().await;
        let added = add(&db.store, "demo", "Ana@Mail.example").await;
        added.expect("added");
        assert_eq!(role(&db.store, "ana@mail.example").await, Some(Role::Owner));

        for (email, expected) in [
            ("luis@mail.example", "already has an owner"),
            ("ana@mail.example", "already a member"),
        ] {
            let error = add(&db.store, "demo", email).await.expect_err("refused");
            assert!(error.to_string().contains(expected), "{error}");
        }
        assert_eq!(role(&db.store, "luis@mail.example").await, None);
    }

    #[tokio::test]
    async fn a_member_does_not_change_role() {
        let db = business().await;
        let admin = NewMember {
            tenant: demo::DEMO_TENANT,
            member: UserId::new(uuid::Uuid::new_v4()),
            email: MemberEmail::new("ana@mail.example").expect("email"),
            role: Role::Admin,
            staff: None,
        };
        db.store.add_member(admin).await.expect("admin");
        let error = add(&db.store, "demo", "ana@mail.example").await;
        let error = error.expect_err("refused").to_string();
        assert!(error.contains("already a member"), "{error}");
        assert_eq!(role(&db.store, "ana@mail.example").await, Some(Role::Admin));
    }

    #[tokio::test]
    async fn what_is_wrong_is_named() {
        let db = business().await;
        for (slug, email, expected) in [
            (
                "nowhere",
                "ana@mail.example",
                "no business called \"nowhere\"",
            ),
            ("No Slug", "ana@mail.example", "--business"),
            ("demo", "ana", "--email"),
        ] {
            let error = add(&db.store, slug, email).await.expect_err("refused");
            assert!(format!("{error:#}").contains(expected), "{error:#}");
        }
        db.store.pool().close().await;
        let error = add(&db.store, "demo", "ana@mail.example").await;
        let error = format!("{:#}", error.expect_err("closed"));
        assert!(error.contains("is the database migrated?"), "{error}");
    }
}
