//! `tempro owner`: the first owner of a business, and another one when the
//! owner lost access, both named by whoever runs the server. Everybody else is
//! added from the panel, where the owner can also offer the ownership.

use anyhow::{Context as _, bail};
use tempro_core::{
    BusinessDirectory, Clock as _, Entropy as _, HandOverOwnership, JobId, MemberEmail,
    MemberStore, NewMember, OwnershipError, OwnershipStore, PreviousOwner, Role, Slug,
    StorageError, TenantId, TransferId, UserId, handover_jobs,
};
use uuid::{Builder, Uuid};

use crate::system::{SystemClock, SystemEntropy};

async fn find<S: BusinessDirectory>(store: &S, business: &str) -> anyhow::Result<TenantId> {
    let slug = Slug::new(business).context("--business")?;
    let tenant = store.find_tenant(&slug).await;
    let tenant = tenant.context("looking for the business (is the database migrated?)")?;
    tenant.with_context(|| format!("there is no business called {business:?}"))
}

fn fresh_id() -> anyhow::Result<Uuid> {
    let random = SystemEntropy.random()?;
    let bytes = core::array::from_fn(|i| random[i]);
    Ok(Builder::from_random_bytes(bytes).into_uuid())
}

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
    let owner = NewMember {
        tenant: find(store, business).await?,
        member: UserId::new(fresh_id()?),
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

/// Makes `email` the owner of `business` in the place of the one it has, who
/// does not have to agree. With `emails` it leaves the notices to both in the
/// queue, for the worker of the server.
///
/// # Errors
/// An unknown business, one without an owner, an email that is invalid or that
/// of the owner, no room for another member, or a storage failure.
pub(crate) async fn transfer<S>(
    store: &S,
    business: &str,
    email: &str,
    previous_owner: PreviousOwner,
    emails: bool,
) -> anyhow::Result<()>
where
    S: BusinessDirectory + OwnershipStore,
{
    let email = MemberEmail::new(email).context("--email")?;
    let tenant = find(store, business).await?;
    let transfer = TransferId::new(fresh_id()?);
    let now = SystemClock.now();
    let jobs = if emails {
        let ids = [fresh_id()?, fresh_id()?, fresh_id()?].map(JobId::new);
        handover_jobs(ids, transfer, now)?
    } else {
        Vec::new()
    };
    let request = HandOverOwnership {
        tenant,
        transfer,
        email,
        member: UserId::new(fresh_id()?),
        previous_owner,
        now,
        jobs,
    };
    match store.hand_over_ownership(request).await {
        Ok(()) => Ok(()),
        Err(StorageError::Ownership(OwnershipError::NoOwner)) => {
            bail!("{business:?} has no owner yet: add the first one with `tempro owner add`")
        }
        Err(StorageError::Ownership(OwnershipError::AlreadyOwner)) => {
            bail!("that email is already the owner of {business:?}")
        }
        Err(StorageError::NotFound) => bail!("{business:?} has no settings yet"),
        Err(StorageError::LimitExceeded(_)) => bail!(
            "{business:?} has as many members as it can have: name one of them, or use \
             --remove-previous"
        ),
        Err(other) => Err(other).context("transferring the ownership"),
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
            member: UserId::new(Uuid::new_v4()),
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

    async fn job_kinds(store: &SqliteStore) -> Vec<String> {
        let kinds = sqlx::query_scalar("SELECT kind FROM jobs ORDER BY kind");
        kinds.fetch_all(store.pool()).await.expect("jobs")
    }

    #[tokio::test]
    async fn the_operator_gives_the_business_to_somebody_else() {
        use PreviousOwner::{Admin, Leaves};
        let db = business().await;
        add(&db.store, "demo", "ana@mail.example")
            .await
            .expect("owner");
        // To somebody new, and in silence.
        let given = transfer(&db.store, "demo", "Luis@Mail.example", Admin, false).await;
        given.expect("transferred");
        let roles = async |store| {
            let ana = role(store, "ana@mail.example").await;
            (ana, role(store, "luis@mail.example").await)
        };
        let expected = (Some(Role::Admin), Some(Role::Owner));
        assert_eq!(roles(&db.store).await, expected);
        assert!(job_kinds(&db.store).await.is_empty());
        // To a member, and everybody is told.
        let given = transfer(&db.store, "demo", "ana@mail.example", Leaves, true).await;
        given.expect("transferred");
        assert_eq!(roles(&db.store).await, (Some(Role::Owner), None));
        let expected = [
            "panel.ownership_forget",
            "panel.ownership_new_owner",
            "panel.ownership_previous_owner",
        ];
        assert_eq!(job_kinds(&db.store).await, expected);
    }

    #[tokio::test]
    async fn a_transfer_that_makes_no_sense_says_why() {
        let db = business().await;
        let refused = async |slug: &str, email: &str| {
            let done = transfer(&db.store, slug, email, PreviousOwner::Admin, true).await;
            format!("{:#}", done.expect_err("refused"))
        };
        let error = refused("demo", "ana@mail.example").await;
        assert!(error.contains("`tempro owner add`"), "{error}");
        add(&db.store, "demo", "ana@mail.example")
            .await
            .expect("owner");
        for (slug, email, expected) in [
            ("demo", "ANA@mail.example", "already the owner of \"demo\""),
            (
                "nowhere",
                "luis@mail.example",
                "no business called \"nowhere\"",
            ),
            ("No Slug", "luis@mail.example", "--business"),
            ("demo", "luis", "--email"),
        ] {
            let error = refused(slug, email).await;
            assert!(error.contains(expected), "{error}");
        }
        for n in 1..tempro_core::Collection::Members.max() {
            let member = NewMember {
                tenant: demo::DEMO_TENANT,
                member: UserId::new(Uuid::new_v4()),
                email: MemberEmail::new(&format!("m{n}@mail.example")).expect("email"),
                role: Role::Professional,
                staff: None,
            };
            db.store.add_member(member).await.expect("member");
        }
        let error = refused("demo", "luis@mail.example").await;
        assert!(error.contains("--remove-previous"), "{error}");
        assert_eq!(role(&db.store, "ana@mail.example").await, Some(Role::Owner));
        assert!(job_kinds(&db.store).await.is_empty());
        db.store.pool().close().await;
        let error = refused("demo", "luis@mail.example").await;
        assert!(error.contains("is the database migrated?"), "{error}");
    }
}
