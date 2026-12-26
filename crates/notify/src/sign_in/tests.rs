use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use jiff::Timestamp;
use tempro_core::{
    CodeOutcome, CodeRequest, DeliveryError, DeliveryFuture, EmailAddress, EntropyError,
    JobErrorCode, LiveSession, Locale, MemberEmail, OpenedSession, SecretHash, SignIn,
    StorageError, StoredPayload, TenantId,
};
use uuid::Uuid;

use super::*;
use crate::handler::STORAGE;
use crate::testing::start;

/// The database, the mail server, the clock and the dice.
struct World {
    issued: Result<Option<CodeEmail>, StorageError>,
    delivery: Result<(), DeliveryError>,
    dice: AtomicU8,
    asked: Mutex<Vec<CodeToIssue>>,
    sent: Mutex<Vec<EmailMessage>>,
}

fn to(locale: Option<&str>) -> CodeEmail {
    CodeEmail {
        to: EmailAddress::new("owner@salon.example").expect("email"),
        locale: locale.map(|tag| Locale::new(tag).expect("locale")),
    }
}

impl World {
    fn new() -> Self {
        Self {
            issued: Ok(Some(to(Some("es-ES")))),
            delivery: Ok(()),
            dice: AtomicU8::new(1),
            asked: Mutex::default(),
            sent: Mutex::default(),
        }
    }

    fn sent(&self) -> Vec<EmailMessage> {
        self.sent.lock().expect("sent").clone()
    }
}

struct Store(Arc<World>);

impl SignInStore for Store {
    async fn issue_code(&self, code: CodeToIssue) -> Result<Option<CodeEmail>, StorageError> {
        self.0.asked.lock().expect("asked").push(code);
        self.0.issued.clone()
    }

    async fn request_code(&self, _: CodeRequest) -> Result<CodeOutcome, StorageError> {
        unreachable!("the job only issues")
    }

    async fn sign_in(&self, _: SignIn) -> Result<Option<OpenedSession>, StorageError> {
        unreachable!("the job only issues")
    }

    async fn find_session(
        &self,
        _: SecretHash,
        _: Timestamp,
    ) -> Result<Option<LiveSession>, StorageError> {
        unreachable!("the job only issues")
    }

    async fn sign_out(&self, _: SecretHash) -> Result<(), StorageError> {
        unreachable!("the job only issues")
    }

    async fn sign_out_everywhere(&self, _: MemberEmail, _: Timestamp) -> Result<(), StorageError> {
        unreachable!("the job only issues")
    }
}

impl EmailSender for World {
    fn send<'a>(&'a self, message: &'a EmailMessage) -> DeliveryFuture<'a> {
        self.sent.lock().expect("sent").push(message.clone());
        Box::pin(async { self.delivery })
    }
}

impl Clock for World {
    fn now(&self) -> Timestamp {
        start()
    }
}

impl Entropy for World {
    fn random(&self) -> Result<[u8; 32], EntropyError> {
        match self.dice.fetch_add(1, Ordering::Relaxed) {
            0 => Err(EntropyError),
            byte => Ok([byte; 32]),
        }
    }
}

const REQUEST: Uuid = Uuid::from_u128(2);

fn job() -> ClaimedJob {
    ClaimedJob {
        id: JobId::new(Uuid::from_u128(9)),
        tenant: TenantId::new(Uuid::from_u128(8)),
        kind: SIGN_IN_CODE,
        payload: StoredPayload::new(format!("{{\"sign_in_id\":\"{REQUEST}\"}}")),
        run_at: start(),
        attempt: 1,
        max_attempts: 2,
    }
}

fn emails(world: &Arc<World>) -> SignInEmails<Store> {
    let store = Store(Arc::clone(world));
    SignInEmails::new(store, world.clone(), world.clone(), world.clone())
}

async fn run(world: World) -> (Arc<World>, Result<(), JobFailure>) {
    let world = Arc::new(world);
    let done = emails(&world).handle(&job()).await;
    (world, done)
}

#[test]
fn the_kind_gets_one_handler() {
    let world = Arc::new(World::new());
    assert_eq!(format!("{:?}", emails(&world)), "SignInEmails { .. }");
    let mut registry = JobRegistry::default();
    emails(&world).register(&mut registry).expect("free kind");
    assert!(format!("{registry:?}").contains("panel.sign_in_code"));
    let twice = emails(&world).register(&mut registry);
    assert!(matches!(twice, Err(RegistryError::Duplicate(_))));
}

#[tokio::test]
async fn the_code_that_is_stored_is_the_one_sent() {
    let world = Arc::new(World::new());
    for _ in 0..2 {
        assert_eq!(emails(&world).handle(&job()).await, Ok(()));
    }
    let asked = world.asked.lock().expect("asked").clone();
    let sent = world.sent();
    for (asked, sent) in asked.iter().zip(&sent) {
        assert_eq!(asked.tenant, job().tenant);
        assert_eq!(asked.request.as_uuid(), REQUEST);
        assert_eq!(asked.now, start());
        assert_eq!(sent.to.as_str(), "owner@salon.example");
        let code = asked.code.reveal();
        for body in [&sent.text, &sent.html] {
            assert_eq!(body.matches(&code).count(), 1, "{body}");
        }
        assert!(!sent.subject.contains(&code));
        assert_eq!(sent.calendar, None);
    }
    // Each attempt has another code, so it is another message.
    assert_ne!(asked[0].code, asked[1].code);
    assert_ne!(sent[0].job, sent[1].job);
    assert_ne!(sent[0].job, job().id);
}

#[tokio::test]
async fn the_language_is_that_of_the_business() {
    for (locale, tag, subject, sentence) in [
        (
            Some("es-MX"),
            "es",
            "Tu código para entrar",
            "Deja de funcionar 10 minutos después de pedirlo.",
        ),
        (
            Some("fr-FR"),
            "en",
            "Your code to sign in",
            "It stops working 10 minutes after you asked for it.",
        ),
        (
            None,
            "en",
            "Your code to sign in",
            "It stops working 10 minutes after you asked for it.",
        ),
    ] {
        let (world, done) = run(World {
            issued: Ok(Some(to(locale))),
            ..World::new()
        })
        .await;
        assert_eq!(done, Ok(()));
        let sent = &world.sent()[0];
        assert_eq!(sent.subject, subject);
        assert_eq!(sent.sender_name, "tempro");
        assert!(sent.html.contains(&format!("<html lang=\"{tag}\">")));
        for body in [&sent.text, &sent.html] {
            assert!(body.contains(sentence), "{body}");
        }
    }
}

#[tokio::test]
async fn a_code_that_would_not_work_is_not_sent() {
    let (world, done) = run(World {
        issued: Ok(None),
        ..World::new()
    })
    .await;
    assert_eq!(done, Ok(()));
    assert!(world.sent().is_empty());
}

#[tokio::test]
async fn failures_say_whether_to_try_again() {
    use JobFailure::{Permanent, Retry};
    let code = JobErrorCode::new("test_code");
    let lost = StorageError::Unavailable("lost".to_owned());
    for (world, expected) in [
        (
            World {
                issued: Err(lost),
                ..World::new()
            },
            Retry(STORAGE),
        ),
        (
            World {
                dice: AtomicU8::new(0),
                ..World::new()
            },
            Retry(ENTROPY),
        ),
        // Every number is thrown away: no fair code comes from these bytes.
        (
            World {
                dice: AtomicU8::new(0xff),
                ..World::new()
            },
            Retry(ENTROPY),
        ),
        (
            World {
                delivery: Err(DeliveryError::Temporary(code)),
                ..World::new()
            },
            Retry(code),
        ),
        (
            World {
                delivery: Err(DeliveryError::Permanent(code)),
                ..World::new()
            },
            Permanent(code),
        ),
    ] {
        let (_, failed) = run(world).await;
        assert_eq!(failed, Err(expected));
    }
}

#[tokio::test]
async fn a_job_that_names_no_request_is_given_up() {
    let world = Arc::new(World::new());
    for payload in ["{}", "", "{\"sign_in_id\":\"x\"}", "{\"booking_id\":\"x\"}"] {
        let mut job = job();
        job.payload = StoredPayload::new(payload.to_owned());
        let failed = emails(&world).handle(&job).await;
        assert_eq!(failed, Err(JobFailure::Permanent(PAYLOAD)), "{payload}");
    }
    assert!(world.asked.lock().expect("asked").is_empty());
}
