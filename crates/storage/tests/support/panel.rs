//! Signing in to the panel: requests derived from a number, and raw reads.

use jiff::{SignedDuration, Timestamp};
use sqlx::Row as _;
use tempro_core::{
    CodeOutcome, CodeRequest, CodeToIssue, DeviceToken, JobId, LiveSession, MemberEmail,
    MemberStore, NewMember, Role, SecretHash, SessionToken, SignIn, SignInChallenge, SignInCode,
    SignInId, SignInStore, StorageError, TenantId, UserId,
};
use tempro_storage::{PostgresStore, SqliteStore};
use uuid::Uuid;

pub const OWNER: &str = "owner@salon.example";

pub fn email(text: &str) -> MemberEmail {
    MemberEmail::new(text).expect("email")
}

pub fn code(text: &str) -> SignInCode {
    SignInCode::parse(text).expect("code")
}

pub fn challenge(n: u8) -> SecretHash {
    SignInChallenge::from_random([n; 32]).hash()
}

pub fn session(n: u8) -> SecretHash {
    SessionToken::from_random([n; 32]).hash()
}

pub fn device(n: u8) -> SecretHash {
    DeviceToken::from_random([n; 32]).hash()
}

pub fn member(tenant: TenantId, address: &str, role: Role) -> NewMember {
    NewMember {
        tenant,
        member: UserId::new(Uuid::new_v4()),
        email: email(address),
        role,
        staff: None,
    }
}

/// The request number `n`, from a browser nobody knows.
pub fn asks(n: u8, address: &str, now: Timestamp) -> CodeRequest {
    CodeRequest {
        id: SignInId::new(Uuid::from_u128(u128::from(n))),
        job: JobId::new(Uuid::new_v4()),
        email: email(address),
        challenge: challenge(n),
        device: None,
        now,
    }
}

/// The code of the request number `n`.
pub fn issue(n: u8, tenant: TenantId, text: &str, now: Timestamp) -> CodeToIssue {
    CodeToIssue {
        tenant,
        request: SignInId::new(Uuid::from_u128(u128::from(n))),
        code: code(text),
        now,
    }
}

/// An answer to the request number `n`; the session and the device get the
/// same number.
pub fn answers(n: u8, text: &str, now: Timestamp) -> SignIn {
    SignIn {
        challenge: challenge(n),
        code: code(text),
        session: session(n),
        device: device(n),
        old_session: None,
        old_device: None,
        now,
    }
}

/// The session of `address`, who signed in at `created`.
pub fn live(address: &str, created: Timestamp) -> LiveSession {
    let email = email(address);
    LiveSession { email, created }
}

/// Whether the answer opened a session.
pub async fn opens<S: SignInStore>(store: &S, answer: SignIn) -> Result<bool, StorageError> {
    store.sign_in(answer).await.map(|opened| opened.is_some())
}

/// Signs in as `address` with the request number `n`.
pub async fn sign_in<S: SignInStore + MemberStore>(
    store: &S,
    n: u8,
    tenant: TenantId,
    address: &str,
    now: Timestamp,
) {
    sign_in_with(store, n, tenant, asks(n, address, now)).await;
}

/// Signs in with `request`, which has the number `n`.
pub async fn sign_in_with<S: SignInStore>(
    store: &S,
    n: u8,
    tenant: TenantId,
    request: CodeRequest,
) {
    let now = request.now;
    sent(store, n, tenant, request).await;
    assert_eq!(opens(store, answers(n, "123456", now)).await, Ok(true));
}

/// Sends the code of `request`, which has the number `n`.
pub async fn sent<S: SignInStore>(store: &S, n: u8, tenant: TenantId, request: CodeRequest) {
    let now = request.now;
    let asked = store.request_code(request).await;
    assert_eq!(asked, Ok(CodeOutcome::Accepted), "{n}");
    let issued = store.issue_code(issue(n, tenant, "123456", now)).await;
    assert!(issued.expect("issue").is_some());
}

/// The request number `n`, from the browser that signed in with the number
/// `known`.
pub fn asks_from(known: u8, n: u8, address: &str, now: Timestamp) -> CodeRequest {
    CodeRequest {
        device: Some(device(known)),
        ..asks(n, address, now)
    }
}

/// The line of `logs` that shows `secret`. Six digits may be part of anything,
/// such as a duration, so a code has to be a word of its own; colours, which
/// touch the words, are left out.
pub fn line_with<'a>(logs: &'a str, secret: &str) -> Option<&'a str> {
    let is_code = secret.len() == 6 && secret.bytes().all(|b| b.is_ascii_digit());
    let shows = |line: &&str| {
        let mut parts = line.split('\u{1b}');
        let first = parts.next().unwrap_or_default().to_owned();
        let plain = parts.fold(first, |plain, part| {
            plain + " " + part.split_once('m').map_or(part, |(_, text)| text)
        });
        // Escaped line breaks would stick to the word too.
        let plain = ["\\n", "\\r", "\\t"]
            .iter()
            .fold(plain, |plain, escape| plain.replace(escape, " "));
        plain
            .split(|c: char| !c.is_alphanumeric() && c != '.')
            .any(|word| word.trim_matches('.') == secret)
    };
    logs.lines().find(|line| {
        if is_code {
            shows(line)
        } else {
            line.contains(secret)
        }
    })
}

pub fn hours(n: i64) -> SignedDuration {
    SignedDuration::from_hours(n)
}

/// Rows of `panel_codes`, `panel_sessions` and `panel_devices`.
pub trait PanelProbe {
    fn panel_rows(&self) -> impl Future<Output = [i64; 3]> + Send;
}

const COUNT: &str = "SELECT (SELECT count(*) FROM panel_codes), \
    (SELECT count(*) FROM panel_sessions), (SELECT count(*) FROM panel_devices)";

impl PanelProbe for SqliteStore {
    async fn panel_rows(&self) -> [i64; 3] {
        let row = sqlx::query(COUNT).fetch_one(self.pool()).await;
        let row = row.expect("count");
        [row.get(0), row.get(1), row.get(2)]
    }
}

impl PanelProbe for PostgresStore {
    async fn panel_rows(&self) -> [i64; 3] {
        let mut tx = self.pool().begin().await.expect("tx");
        sqlx::query("SELECT set_config('app.panel_sign_in', 'on', true)")
            .execute(&mut *tx)
            .await
            .expect("setting");
        let row = sqlx::query(COUNT).fetch_one(&mut *tx).await.expect("count");
        [row.get(0), row.get(1), row.get(2)]
    }
}
