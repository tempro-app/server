use std::collections::BTreeSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU8, Ordering};

use jiff::Timestamp;
use tempro_core::{
    Business, DeliveryFuture, EmailMessage, EmailSkip, EntropyError, JobId, LoadedAgenda, Slug,
    StaffId, StoredPayload, TenantId, TimeRange,
};

use super::*;
use crate::testing::{Links, booking, settings, start};

/// The database, the mail server, the clock and the dice: they answer what
/// they are told to and keep what they are asked.
struct World {
    business: Result<bool, StorageError>,
    decision: Result<EmailDecision, StorageError>,
    delivery: Result<(), DeliveryError>,
    dice: AtomicU8,
    asked: Mutex<Vec<EmailRequest>>,
    sent: Mutex<Vec<EmailMessage>>,
}

impl World {
    fn new() -> Self {
        Self {
            business: Ok(true),
            decision: Ok(EmailDecision::Send(Box::new(booking()))),
            delivery: Ok(()),
            dice: AtomicU8::new(1),
            asked: Mutex::default(),
            sent: Mutex::default(),
        }
    }

    fn asked(&self) -> Vec<EmailRequest> {
        self.asked.lock().expect("asked").clone()
    }

    fn sent(&self) -> Vec<EmailMessage> {
        self.sent.lock().expect("sent").clone()
    }
}

#[derive(Clone)]
struct Store(Arc<World>);

impl BookingEmailStore for Store {
    async fn prepare_email(&self, request: EmailRequest) -> Result<EmailDecision, StorageError> {
        self.0.asked.lock().expect("asked").push(request);
        self.0.decision.clone()
    }
}

impl BusinessDirectory for Store {
    async fn find_tenant(&self, _: &Slug) -> Result<Option<TenantId>, StorageError> {
        unreachable!("the job knows its tenant")
    }

    async fn load_business(&self, tenant: TenantId) -> Result<Option<Business>, StorageError> {
        assert_eq!(tenant, job().tenant);
        let exists = self.0.business.clone()?;
        Ok(exists.then(|| Business {
            tenant,
            settings: settings("es-ES"),
            services: Vec::new(),
            staff: Vec::new(),
            closed_days: Vec::new(),
        }))
    }

    async fn load_agendas(
        &self,
        _: TenantId,
        _: Vec<StaffId>,
        _: TimeRange,
    ) -> Result<Vec<LoadedAgenda>, StorageError> {
        unreachable!("no agenda is needed")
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
        start() - jiff::SignedDuration::from_hours(24)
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

fn job() -> ClaimedJob {
    ClaimedJob {
        id: JobId::new(Uuid::from_u128(9)),
        tenant: TenantId::new(Uuid::from_u128(8)),
        kind: BookingEmail::Confirmation.job_kind(),
        payload: StoredPayload::new(format!("{{\"booking_id\":\"{}\"}}", Uuid::from_u128(2))),
        run_at: start(),
        attempt: 1,
        max_attempts: 2,
    }
}

fn emails(world: &Arc<World>) -> BookingEmails<Store> {
    BookingEmails::new(
        Store(Arc::clone(world)),
        world.clone(),
        Arc::new(Links),
        world.clone(),
        world.clone(),
    )
}

async fn run(world: &Arc<World>, email: BookingEmail, job: &ClaimedJob) -> Result<(), JobFailure> {
    let emails = Arc::new(emails(world));
    Handler { email, emails }.handle(job).await
}

#[test]
fn every_email_has_a_handler() {
    let emails = emails(&Arc::new(World::new()));
    assert_eq!(format!("{emails:?}"), "BookingEmails { .. }");
    let mut registry = JobRegistry::default();
    emails.register(&mut registry).expect("free kinds");
    let shown = format!("{registry:?}");
    for email in BookingEmail::ALL {
        assert!(shown.contains(email.job_kind().as_str()), "{shown}");
    }
    let twice = self::emails(&Arc::new(World::new())).register(&mut registry);
    assert!(matches!(twice, Err(RegistryError::Duplicate(_))));
}

#[tokio::test]
async fn an_email_links_with_the_token_it_stored() {
    for email in BookingEmail::ALL {
        let world = Arc::new(World::new());
        assert_eq!(run(&world, email, &job()).await, Ok(()));
        let ([asked], [sent]) = (&world.asked()[..], &world.sent()[..]) else {
            panic!("one request and one message");
        };
        assert_eq!(asked.tenant, job().tenant);
        assert_eq!(asked.booking, BookingId::new(Uuid::from_u128(2)));
        assert_eq!((asked.email, asked.job), (email, job().id));
        assert_eq!(asked.now, world.now());
        assert_eq!(sent.job, job().id);
        assert_eq!(sent.to.as_str(), "ana@mail.example");
        let link = sent.text.split("/booking#").nth(1);
        let revealed = link.and_then(|link| link.lines().next());
        let token = revealed.and_then(ManageToken::parse);
        // One without a link stores a token too, and nobody ever knows it.
        let expected = email.has_manage_link().then_some(asked.token);
        assert_eq!(token.map(|token| token.hash()), expected, "{email:?}");
        assert_eq!(sent.calendar.is_some(), email.has_calendar());
    }
}

#[tokio::test]
async fn every_attempt_has_a_token_and_an_identifier_of_its_own() {
    let world = Arc::new(World::new());
    for _ in 0..3 {
        let sent = run(&world, BookingEmail::Reminder, &job()).await;
        assert_eq!(sent, Ok(()));
    }
    let next: BTreeSet<_> = world.asked().iter().map(|asked| asked.next).collect();
    assert_eq!(next.len(), 3);
    assert!(!next.contains(&job().id));
    let tokens: BTreeSet<_> = world
        .asked()
        .into_iter()
        .map(|asked| *asked.token.as_bytes())
        .collect();
    assert_eq!(tokens.len(), 3);
}

#[tokio::test]
async fn a_stale_email_is_done_without_sending() {
    for skip in [EmailSkip::NoBooking, EmailSkip::TurnedOff] {
        let world = Arc::new(World {
            decision: Ok(EmailDecision::Skip(skip)),
            ..World::new()
        });
        let done = run(&world, BookingEmail::Reminder, &job()).await;
        assert_eq!(done, Ok(()));
        assert!(world.sent().is_empty());
    }
}

#[tokio::test]
async fn failures_say_whether_to_try_again() {
    use JobFailure::{Permanent, Retry};
    let lost = || StorageError::Unavailable("lost".to_owned());
    let code = JobErrorCode::new("test_code");
    let cases = [
        (
            World {
                business: Err(lost()),
                ..World::new()
            },
            Retry(STORAGE),
        ),
        (
            World {
                business: Ok(false),
                ..World::new()
            },
            Permanent(BUSINESS),
        ),
        (
            World {
                decision: Err(lost()),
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
    ];
    for (world, expected) in cases {
        let world = Arc::new(world);
        let failed = run(&world, BookingEmail::Confirmation, &job()).await;
        assert_eq!(failed, Err(expected));
        assert_eq!(world.sent().is_empty(), world.delivery.is_ok());
    }
}

#[tokio::test]
async fn a_job_that_names_no_booking_is_given_up() {
    let world = Arc::new(World::new());
    for payload in [
        "{}",
        "",
        "[]",
        "{\"booking_id\":\"x\"}",
        "{\"other\":\"x\"}",
    ] {
        let mut job = job();
        job.payload = StoredPayload::new(payload.to_owned());
        let failed = run(&world, BookingEmail::Confirmation, &job).await;
        assert_eq!(failed, Err(JobFailure::Permanent(PAYLOAD)), "{payload}");
    }
    assert!(world.asked().is_empty());
}
