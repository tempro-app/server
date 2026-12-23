//! The session operations behind the panel: members, codes and sessions.
//!
//! The SQL is written once ([`panel_queries`]). Each adapter says how a bound
//! instant is written (`$at`), how a stored one is read as seconds (`$secs`)
//! and how rows are locked.

use std::future::Future;

use tempro_core::StorageError;
use uuid::Uuid;

/// One row of `members`. No `Debug`: it holds personal data.
pub(crate) struct MemberRow {
    pub(crate) tenant: Uuid,
    pub(crate) id: Uuid,
    pub(crate) email: String,
    pub(crate) role: String,
    pub(crate) staff: Option<Uuid>,
}

/// One row of `panel_codes`. No `Debug`, as above.
pub(crate) struct CodeRow {
    pub(crate) id: Uuid,
    pub(crate) email: String,
    pub(crate) challenge: Vec<u8>,
    pub(crate) code: Option<Vec<u8>>,
    pub(crate) wrong: i64,
    pub(crate) asked: i64,
    pub(crate) closed: bool,
}

/// How a request for a code is looked up.
#[derive(Debug, Clone, Copy)]
pub(crate) enum CodeKey<'a> {
    Id(Uuid),
    Challenge(&'a [u8; 32]),
}

/// One row of `panel_sessions` without its hash.
pub(crate) struct SessionRow {
    pub(crate) email: String,
    pub(crate) created: i64,
    pub(crate) used: i64,
}

/// What ended before each of these instants is removed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ended {
    pub(crate) codes: i64,
    pub(crate) sessions: i64,
    pub(crate) devices: i64,
}

/// Panel operations of an open transaction. Only `insert_member` and
/// `is_member` work in one that did not start with
/// [`Backend::begin_panel`](crate::session::Backend::begin_panel).
pub(crate) trait PanelSession: Send {
    /// From now on the transaction acts for this tenant too.
    fn enter(&mut self, tenant: Uuid) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// From now on [`PanelSession::members_of`] finds this email, and no
    /// other one.
    fn look_for(&mut self, email: &str) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Requests of one slot take turns until the end of the transaction.
    fn lock_slot(
        &mut self,
        slot: &[u8; 32],
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// The memberships of the email in every business, by tenant.
    fn members_of(
        &mut self,
        email: &str,
    ) -> impl Future<Output = Result<Vec<MemberRow>, StorageError>> + Send;
    /// Whether the email is a member of the tenant of the transaction.
    fn is_member(&mut self, email: &str)
    -> impl Future<Output = Result<bool, StorageError>> + Send;
    /// Returns whether the row was stored: not when the business has the email
    /// or, for an owner, an owner. [`StorageError::NotFound`] for an unknown
    /// tenant or professional.
    fn insert_member(
        &mut self,
        row: &MemberRow,
    ) -> impl Future<Output = Result<bool, StorageError>> + Send;

    /// Removes a limited number of rows that nobody needs any more, except
    /// those that somebody else is using or removing. Never waits, but the rows
    /// stay locked: do it last.
    fn clean(&mut self, ended: Ended) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// When the slot asked for codes after `since`.
    fn asked_since(
        &mut self,
        slot: &[u8; 32],
        since: i64,
    ) -> impl Future<Output = Result<Vec<i64>, StorageError>> + Send;
    fn close_slot(
        &mut self,
        slot: &[u8; 32],
        now: i64,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Every open request of the email, in any slot.
    fn close_codes(
        &mut self,
        email: &str,
        now: i64,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    fn insert_code(
        &mut self,
        row: &CodeRow,
        slot: &[u8; 32],
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Locks the row until the end of the transaction.
    fn lock_code(
        &mut self,
        key: CodeKey<'_>,
    ) -> impl Future<Output = Result<Option<CodeRow>, StorageError>> + Send;
    fn set_code(
        &mut self,
        id: Uuid,
        hash: &[u8; 32],
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    fn count_wrong(&mut self, id: Uuid) -> impl Future<Output = Result<(), StorageError>> + Send;
    fn close_code(
        &mut self,
        id: Uuid,
        now: i64,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    fn insert_session(
        &mut self,
        hash: &[u8; 32],
        email: &str,
        now: i64,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    fn session(
        &mut self,
        hash: &[u8; 32],
    ) -> impl Future<Output = Result<Option<SessionRow>, StorageError>> + Send;
    fn touch_session(
        &mut self,
        hash: &[u8; 32],
        now: i64,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    fn delete_session(
        &mut self,
        hash: &[u8; 32],
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    fn insert_device(
        &mut self,
        hash: &[u8; 32],
        email: &str,
        now: i64,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;
    /// Whether the device signed in with this email after `since`.
    fn knows_device(
        &mut self,
        hash: &[u8; 32],
        email: &str,
        since: i64,
    ) -> impl Future<Output = Result<bool, StorageError>> + Send;
    fn delete_device(
        &mut self,
        hash: &[u8; 32],
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Forgets the oldest devices of the email, except `newest` and as many
    /// `others`. Never waits: one that somebody else is using stays for now.
    fn limit_devices(
        &mut self,
        email: &str,
        newest: &[u8; 32],
        others: u32,
    ) -> impl Future<Output = Result<(), StorageError>> + Send;

    /// Every session and device of the email.
    fn forget(&mut self, email: &str) -> impl Future<Output = Result<(), StorageError>> + Send;
}

/// The methods of [`PanelSession`] whose SQL is the same on both databases but
/// for the parts named in the documentation of the module. Needs `tx` and
/// `tenant` fields.
macro_rules! panel_queries {
    ($at:ident, $secs:ident, lock: $lock:literal, skip: $skip:literal) => {
        async fn members_of(&mut self, email: &str) -> Result<Vec<MemberRow>, StorageError> {
            let rows = db(sqlx::query(
                "SELECT tenant_id, id, email, role, staff_id FROM members \
                 WHERE email = $1 ORDER BY tenant_id",
            )
            .bind(email)
            .fetch_all(&mut *self.tx)
            .await)?;
            let member = |row| {
                Ok(MemberRow {
                    tenant: db(sqlx::Row::try_get(row, 0))?,
                    id: db(sqlx::Row::try_get(row, 1))?,
                    email: db(sqlx::Row::try_get(row, 2))?,
                    role: db(sqlx::Row::try_get(row, 3))?,
                    staff: db(sqlx::Row::try_get(row, 4))?,
                })
            };
            rows.iter().map(member).collect()
        }

        async fn is_member(&mut self, email: &str) -> Result<bool, StorageError> {
            let found = db(sqlx::query(
                "SELECT 1 FROM members WHERE tenant_id = $1 AND email = $2",
            )
            .bind(self.tenant)
            .bind(email)
            .fetch_optional(&mut *self.tx)
            .await)?;
            Ok(found.is_some())
        }

        async fn insert_member(&mut self, row: &MemberRow) -> Result<bool, StorageError> {
            let done = sqlx::query(
                "INSERT INTO members (tenant_id, id, email, role, staff_id) \
                 VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
            )
            .bind(row.tenant)
            .bind(row.id)
            .bind(&row.email)
            .bind(&row.role)
            .bind(row.staff)
            .execute(&mut *self.tx)
            .await;
            let stored = done.as_ref().is_ok_and(|done| done.rows_affected() > 0);
            known(done).map(|()| stored)
        }

        async fn clean(&mut self, ended: Ended) -> Result<(), StorageError> {
            macro_rules! delete {
                ($table:literal, $key:literal, $since:literal, $before:expr) => {
                    db(sqlx::query(concat!(
                        "DELETE FROM ",
                        $table,
                        " WHERE ",
                        $key,
                        " IN (SELECT ",
                        $key,
                        " FROM ",
                        $table,
                        " WHERE ",
                        $since,
                        " <= ",
                        $at!("$1"),
                        " ORDER BY ",
                        $since,
                        " LIMIT 100",
                        $skip,
                        ")"
                    ))
                    .bind($before)
                    .execute(&mut *self.tx)
                    .await)?
                };
            }
            delete!("panel_codes", "id", "asked_at", ended.codes);
            delete!("panel_sessions", "token_hash", "used_at", ended.sessions);
            delete!("panel_devices", "token_hash", "created_at", ended.devices);
            Ok(())
        }

        async fn asked_since(
            &mut self,
            slot: &[u8; 32],
            since: i64,
        ) -> Result<Vec<i64>, StorageError> {
            db(sqlx::query_scalar(concat!(
                "SELECT ",
                $secs!("asked_at"),
                " FROM panel_codes WHERE slot = $1 AND asked_at > ",
                $at!("$2")
            ))
            .bind(&slot[..])
            .bind(since)
            .fetch_all(&mut *self.tx)
            .await)
        }

        async fn close_slot(&mut self, slot: &[u8; 32], now: i64) -> Result<(), StorageError> {
            db(sqlx::query(concat!(
                "UPDATE panel_codes SET closed_at = ",
                $at!("$2"),
                " WHERE slot = $1 AND closed_at IS NULL"
            ))
            .bind(&slot[..])
            .bind(now)
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }

        async fn close_codes(&mut self, email: &str, now: i64) -> Result<(), StorageError> {
            db(sqlx::query(concat!(
                "UPDATE panel_codes SET closed_at = ",
                $at!("$2"),
                " WHERE email = $1 AND closed_at IS NULL"
            ))
            .bind(email)
            .bind(now)
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }

        async fn insert_code(
            &mut self,
            row: &CodeRow,
            slot: &[u8; 32],
        ) -> Result<(), StorageError> {
            db(sqlx::query(concat!(
                "INSERT INTO panel_codes (id, slot, email, challenge_hash, asked_at) \
                 VALUES ($1, $2, $3, $4, ",
                $at!("$5"),
                ")"
            ))
            .bind(row.id)
            .bind(&slot[..])
            .bind(&row.email)
            .bind(&row.challenge)
            .bind(row.asked)
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }

        async fn lock_code(&mut self, key: CodeKey<'_>) -> Result<Option<CodeRow>, StorageError> {
            macro_rules! find {
                ($key:literal, $value:expr) => {
                    sqlx::query(concat!(
                        "SELECT id, email, challenge_hash, code_hash, wrong, ",
                        $secs!("asked_at"),
                        ", closed_at IS NOT NULL FROM panel_codes WHERE ",
                        $key,
                        " = $1",
                        $lock
                    ))
                    .bind($value)
                    .fetch_optional(&mut *self.tx)
                    .await
                };
            }
            let row = db(match key {
                CodeKey::Id(id) => find!("id", id),
                CodeKey::Challenge(hash) => find!("challenge_hash", &hash[..]),
            })?;
            row.map(|row| {
                Ok(CodeRow {
                    id: db(sqlx::Row::try_get(&row, 0))?,
                    email: db(sqlx::Row::try_get(&row, 1))?,
                    challenge: db(sqlx::Row::try_get(&row, 2))?,
                    code: db(sqlx::Row::try_get(&row, 3))?,
                    wrong: db(sqlx::Row::try_get(&row, 4))?,
                    asked: db(sqlx::Row::try_get(&row, 5))?,
                    closed: db(sqlx::Row::try_get(&row, 6))?,
                })
            })
            .transpose()
        }

        async fn set_code(&mut self, id: Uuid, hash: &[u8; 32]) -> Result<(), StorageError> {
            db(
                sqlx::query("UPDATE panel_codes SET code_hash = $2 WHERE id = $1")
                    .bind(id)
                    .bind(&hash[..])
                    .execute(&mut *self.tx)
                    .await,
            )
            .map(drop)
        }

        async fn count_wrong(&mut self, id: Uuid) -> Result<(), StorageError> {
            db(
                sqlx::query("UPDATE panel_codes SET wrong = wrong + 1 WHERE id = $1")
                    .bind(id)
                    .execute(&mut *self.tx)
                    .await,
            )
            .map(drop)
        }

        async fn close_code(&mut self, id: Uuid, now: i64) -> Result<(), StorageError> {
            db(sqlx::query(concat!(
                "UPDATE panel_codes SET closed_at = ",
                $at!("$2"),
                " WHERE id = $1"
            ))
            .bind(id)
            .bind(now)
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }

        async fn insert_session(
            &mut self,
            hash: &[u8; 32],
            email: &str,
            now: i64,
        ) -> Result<(), StorageError> {
            db(sqlx::query(concat!(
                "INSERT INTO panel_sessions (token_hash, email, created_at, used_at) \
                 VALUES ($1, $2, ",
                $at!("$3"),
                ", ",
                $at!("$3"),
                ")"
            ))
            .bind(&hash[..])
            .bind(email)
            .bind(now)
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }

        async fn session(&mut self, hash: &[u8; 32]) -> Result<Option<SessionRow>, StorageError> {
            let row = db(sqlx::query(concat!(
                "SELECT email, ",
                $secs!("created_at"),
                ", ",
                $secs!("used_at"),
                " FROM panel_sessions WHERE token_hash = $1"
            ))
            .bind(&hash[..])
            .fetch_optional(&mut *self.tx)
            .await)?;
            row.map(|row| {
                Ok(SessionRow {
                    email: db(sqlx::Row::try_get(&row, 0))?,
                    created: db(sqlx::Row::try_get(&row, 1))?,
                    used: db(sqlx::Row::try_get(&row, 2))?,
                })
            })
            .transpose()
        }

        async fn touch_session(&mut self, hash: &[u8; 32], now: i64) -> Result<(), StorageError> {
            db(sqlx::query(concat!(
                "UPDATE panel_sessions SET used_at = ",
                $at!("$2"),
                " WHERE token_hash = $1 AND used_at < ",
                $at!("$2")
            ))
            .bind(&hash[..])
            .bind(now)
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }

        async fn delete_session(&mut self, hash: &[u8; 32]) -> Result<(), StorageError> {
            db(
                sqlx::query("DELETE FROM panel_sessions WHERE token_hash = $1")
                    .bind(&hash[..])
                    .execute(&mut *self.tx)
                    .await,
            )
            .map(drop)
        }

        async fn insert_device(
            &mut self,
            hash: &[u8; 32],
            email: &str,
            now: i64,
        ) -> Result<(), StorageError> {
            db(sqlx::query(concat!(
                "INSERT INTO panel_devices (token_hash, email, created_at) VALUES ($1, $2, ",
                $at!("$3"),
                ")"
            ))
            .bind(&hash[..])
            .bind(email)
            .bind(now)
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }

        async fn knows_device(
            &mut self,
            hash: &[u8; 32],
            email: &str,
            since: i64,
        ) -> Result<bool, StorageError> {
            let found = db(sqlx::query(concat!(
                "SELECT 1 FROM panel_devices \
                 WHERE token_hash = $1 AND email = $2 AND created_at > ",
                $at!("$3")
            ))
            .bind(&hash[..])
            .bind(email)
            .bind(since)
            .fetch_optional(&mut *self.tx)
            .await)?;
            Ok(found.is_some())
        }

        async fn delete_device(&mut self, hash: &[u8; 32]) -> Result<(), StorageError> {
            db(
                sqlx::query("DELETE FROM panel_devices WHERE token_hash = $1")
                    .bind(&hash[..])
                    .execute(&mut *self.tx)
                    .await,
            )
            .map(drop)
        }

        async fn limit_devices(
            &mut self,
            email: &str,
            newest: &[u8; 32],
            others: u32,
        ) -> Result<(), StorageError> {
            db(sqlx::query(concat!(
                "DELETE FROM panel_devices WHERE token_hash IN (\
                 SELECT token_hash FROM panel_devices \
                 WHERE email = $1 AND token_hash <> $2 AND token_hash NOT IN (\
                 SELECT token_hash FROM panel_devices \
                 WHERE email = $1 AND token_hash <> $2 \
                 ORDER BY created_at DESC, token_hash LIMIT $3)",
                $skip,
                ")"
            ))
            .bind(email)
            .bind(&newest[..])
            .bind(i64::from(others))
            .execute(&mut *self.tx)
            .await)
            .map(drop)
        }

        async fn forget(&mut self, email: &str) -> Result<(), StorageError> {
            for sql in [
                "DELETE FROM panel_sessions WHERE email = $1",
                "DELETE FROM panel_devices WHERE email = $1",
            ] {
                db(sqlx::query(sql).bind(email).execute(&mut *self.tx).await)?;
            }
            Ok(())
        }
    };
}

pub(crate) use panel_queries;
