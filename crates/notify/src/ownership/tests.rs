use std::sync::Mutex;

use jiff::Timestamp;
use tempro_core::{
    AcceptOwnership, ConfigurationSaved, DeliveryError, DeliveryFuture, Entropy, EntropyError,
    FORGET_TRANSFER, ForgetTransfer, HandOverOwnership, JobErrorCode, JobKind, Locale, MemberEmail,
    OfferOwnership, OpenTransfer, PreviousOwner, StorageError, StoredPayload, TenantId,
    TransferParties, UserId,
};
use uuid::Uuid;

use super::*;
use crate::handler::{ENTROPY, STORAGE};
use crate::testing::{HOSTILE, name, start};

/// The database, the mail server and the clock.
struct World {
    notice: Result<Option<OwnershipNotice>, StorageError>,
    forgets: Result<Option<Timestamp>, StorageError>,
    delivery: Result<(), DeliveryError>,
    asked: Mutex<Vec<OwnershipNoticeRequest>>,
    forgotten: Mutex<Vec<ForgetTransfer>>,
    sent: Mutex<Vec<EmailMessage>>,
    /// `None`: the system has no randomness.
    random: Option<[u8; 32]>,
}

fn notice(locale: &str, previous_owner: PreviousOwner) -> OwnershipNotice {
    let email = |text| MemberEmail::new(text).expect("email");
    OwnershipNotice {
        parties: TransferParties {
            owner: email(OWNER),
            recipient: email(HEIR),
            previous_owner,
        },
        business: name("Peluquería Luna"),
        locale: Locale::new(locale).expect("locale"),
    }
}

impl World {
    fn new(notice: OwnershipNotice) -> Self {
        Self {
            notice: Ok(Some(notice)),
            forgets: Ok(None),
            delivery: Ok(()),
            asked: Mutex::default(),
            forgotten: Mutex::default(),
            sent: Mutex::default(),
            random: Some([7; 32]),
        }
    }

    fn sent(&self) -> Vec<EmailMessage> {
        self.sent.lock().expect("sent").clone()
    }
}

struct Store(Arc<World>);

impl OwnershipStore for Store {
    async fn ownership_notice(
        &self,
        request: OwnershipNoticeRequest,
    ) -> Result<Option<OwnershipNotice>, StorageError> {
        self.0.asked.lock().expect("asked").push(request);
        self.0.notice.clone()
    }

    async fn forget_transfer(
        &self,
        request: ForgetTransfer,
    ) -> Result<Option<Timestamp>, StorageError> {
        self.0.forgotten.lock().expect("forgotten").push(request);
        self.0.forgets.clone()
    }

    async fn find_transfer(
        &self,
        _: TenantId,
        _: UserId,
        _: Timestamp,
    ) -> Result<Option<OpenTransfer>, StorageError> {
        unreachable!("the jobs only read notices")
    }

    async fn offer_ownership(&self, _: OfferOwnership) -> Result<OpenTransfer, StorageError> {
        unreachable!("the jobs only read notices")
    }

    async fn close_transfer(
        &self,
        _: TenantId,
        _: UserId,
        _: TransferId,
        _: Timestamp,
    ) -> Result<(), StorageError> {
        unreachable!("the jobs only read notices")
    }

    async fn accept_ownership(
        &self,
        _: AcceptOwnership,
    ) -> Result<ConfigurationSaved, StorageError> {
        unreachable!("the jobs only read notices")
    }

    async fn hand_over_ownership(&self, _: HandOverOwnership) -> Result<(), StorageError> {
        unreachable!("the jobs only read notices")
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
        self.random.ok_or(EntropyError)
    }
}

const TRANSFER: Uuid = Uuid::from_u128(2);

fn job(kind: JobKind) -> ClaimedJob {
    ClaimedJob {
        id: JobId::new(Uuid::from_u128(9)),
        tenant: TenantId::new(Uuid::from_u128(8)),
        kind,
        payload: StoredPayload::new(format!("{{\"transfer_id\":\"{TRANSFER}\"}}")),
        run_at: start(),
        attempt: 1,
        max_attempts: 2,
    }
}

fn emails(world: &Arc<World>) -> OwnershipEmails<Store> {
    OwnershipEmails::new(Store(Arc::clone(world)), world.clone(), world.clone())
}

fn forgetting(world: &Arc<World>) -> ForgetTransfers<Store> {
    ForgetTransfers::new(Store(Arc::clone(world)), world.clone(), world.clone())
}

async fn run_job(
    world: &Arc<World>,
    email: Option<OwnershipEmail>,
    job: &ClaimedJob,
) -> Result<(), JobFailure> {
    let Some(email) = email else {
        return forgetting(world).handle(job).await;
    };
    let emails = Arc::new(emails(world));
    Handler { email, emails }.handle(job).await
}

async fn run(world: &Arc<World>, email: OwnershipEmail) -> Result<(), JobFailure> {
    run_job(world, Some(email), &job(email.job_kind())).await
}

#[test]
fn every_kind_gets_one_handler() {
    let world = Arc::new(World::new(notice("es-ES", PreviousOwner::Admin)));
    assert_eq!(format!("{:?}", emails(&world)), "OwnershipEmails { .. }");
    let mut registry = JobRegistry::default();
    emails(&world).register(&mut registry).expect("free kinds");
    let shown = format!("{registry:?}");
    for kind in OwnershipEmail::ALL.map(OwnershipEmail::job_kind) {
        assert!(shown.contains(kind.as_str()), "{shown}");
    }
    let twice = emails(&world).register(&mut registry);
    assert!(matches!(twice, Err(RegistryError::Duplicate(_))));
    // Apart, because it needs no mail server.
    assert!(!shown.contains("panel.ownership_forget"), "{shown}");
    let forgets = forgetting(&world);
    assert_eq!(format!("{forgets:?}"), "ForgetTransfers { .. }");
    forgets.register(&mut registry).expect("free kind");
    let twice = forgetting(&world).register(&mut registry);
    assert!(matches!(twice, Err(RegistryError::Duplicate(_))));
}

const OWNER: &str = "owner@salon.example";
const HEIR: &str = "heir@salon.example";

/// The locale, the language, the email, who gets it, its subject, and what it
/// says when the previous owner stays and when they leave.
type Case = (
    &'static str,
    &'static str,
    OwnershipEmail,
    &'static str,
    &'static str,
    [&'static str; 2],
);

/// Every email in both languages.
const CASES: [Case; 8] = [
    (
        "en-GB",
        "en",
        OwnershipEmail::Invitation,
        HEIR,
        "The ownership of Peluquería Luna is offered to you",
        [
            "the current owner stays as an admin.",
            "the current owner stops being a member",
        ],
    ),
    (
        "fr-FR",
        "en",
        OwnershipEmail::OfferNotice,
        OWNER,
        "The ownership of Peluquería Luna was offered",
        [
            "you stay as an admin.",
            "you stop being a member of the business.",
        ],
    ),
    (
        "en",
        "en",
        OwnershipEmail::NewOwner,
        HEIR,
        "You are the new owner of Peluquería Luna",
        [
            "The previous owner stays as an admin.",
            "The previous owner is no longer a member",
        ],
    ),
    (
        "en",
        "en",
        OwnershipEmail::PreviousOwner,
        OWNER,
        "You are no longer the owner of Peluquería Luna",
        [
            "You stay as an admin.",
            "You are no longer a member of the business.",
        ],
    ),
    (
        "es-ES",
        "es",
        OwnershipEmail::Invitation,
        HEIR,
        "Te ofrecen la titularidad de Peluquería Luna",
        ["se queda como administradora.", "deja de ser miembro"],
    ),
    (
        "es-MX",
        "es",
        OwnershipEmail::OfferNotice,
        OWNER,
        "Se ha ofrecido la titularidad de Peluquería Luna",
        [
            "te quedas con el rol de administración.",
            "dejas de ser miembro",
        ],
    ),
    (
        "es",
        "es",
        OwnershipEmail::NewOwner,
        HEIR,
        "La titularidad de Peluquería Luna es tuya",
        ["se queda como administradora.", "ya no es miembro"],
    ),
    (
        "es",
        "es",
        OwnershipEmail::PreviousOwner,
        OWNER,
        "La titularidad de Peluquería Luna ya no es tuya",
        [
            "Te quedas con el rol de administración.",
            "Ya no eres miembro",
        ],
    ),
];

#[tokio::test]
async fn each_one_is_told_what_happens_to_them() {
    for (locale, tag, email, to, subject, [stays, leaves]) in CASES {
        for (previous, said, unsaid) in [
            (PreviousOwner::Admin, stays, leaves),
            (PreviousOwner::Leaves, leaves, stays),
        ] {
            let world = Arc::new(World::new(notice(locale, previous)));
            assert_eq!(run(&world, email).await, Ok(()));
            let asked = world.asked.lock().expect("asked").clone();
            let expected = OwnershipNoticeRequest {
                tenant: job(email.job_kind()).tenant,
                transfer: TransferId::new(TRANSFER),
                email,
                now: start(),
            };
            assert_eq!(asked, [expected]);
            let sent = &world.sent()[0];
            assert_eq!((sent.to.as_str(), &*sent.subject), (to, subject));
            assert_eq!(sent.sender_name, "tempro");
            // A repetition is the same message.
            assert_eq!(sent.job.as_uuid(), Uuid::from_u128(9));
            assert_eq!(sent.calendar, None);
            assert!(sent.html.contains(&format!("<html lang=\"{tag}\">")));
            for body in [&sent.text, &sent.html] {
                assert!(body.contains(subject), "{body}");
                assert!(body.contains(said), "{body}");
                assert!(!body.contains(unsaid), "{body}");
                let about_offer = ["7 days", "7 días"].iter().any(|text| body.contains(text));
                assert_eq!(about_offer, email.is_about_an_offer(), "{body}");
                // The owner is told who, and the other one nobody's address.
                assert_eq!(body.contains(HEIR), to == OWNER, "{body}");
                assert!(!body.contains(OWNER), "{body}");
                // There is no page to link to yet.
                assert!(!body.contains("://"), "{body}");
            }
        }
    }
}

#[tokio::test]
async fn the_plain_text_reads_well() {
    let world = Arc::new(World::new(notice("en", PreviousOwner::Admin)));
    assert_eq!(run(&world, OwnershipEmail::OfferNotice).await, Ok(()));
    let expected = "\
The ownership of Peluquería Luna was offered

The ownership of Peluquería Luna was offered to heir@salon.example. Nothing changes until they \
accept, for which they have 7 days.

If they accept, you stay as an admin.

If it was not you, sign in to the panel now, cancel the offer and sign out everywhere.

--
You received this email because you are the owner of Peluquería Luna.";
    assert_eq!(world.sent()[0].text.trim_end(), expected);
}

#[tokio::test]
async fn a_hostile_name_is_only_text() {
    for email in OwnershipEmail::ALL {
        for locale in ["en", "es"] {
            let world = Arc::new(World::new(OwnershipNotice {
                business: name(HOSTILE),
                ..notice(locale, PreviousOwner::Admin)
            }));
            assert_eq!(run(&world, email).await, Ok(()));
            let sent = &world.sent()[0];
            assert!(!sent.html.contains("<script"), "{}", sent.html);
            assert!(sent.html.contains("{{ 7*7 }}"), "{}", sent.html);
            assert!(sent.text.contains(HOSTILE), "{}", sent.text);
            assert!(sent.subject.contains(HOSTILE));
        }
    }
}

#[tokio::test]
async fn an_offer_that_is_over_is_not_written_about() {
    let world = Arc::new(World {
        notice: Ok(None),
        ..World::new(notice("es", PreviousOwner::Admin))
    });
    for email in OwnershipEmail::ALL {
        assert_eq!(run(&world, email).await, Ok(()));
    }
    assert!(world.sent().is_empty());
}

/// Now or later: either way this job is done, and uses up no attempts.
#[tokio::test]
async fn a_transfer_that_is_done_is_forgotten() {
    for later in [None, Some(start())] {
        let world = Arc::new(World {
            forgets: Ok(later),
            ..World::new(notice("es", PreviousOwner::Admin))
        });
        let job = job(FORGET_TRANSFER);
        assert_eq!(run_job(&world, None, &job).await, Ok(()));
        let forgotten = world.forgotten.lock().expect("forgotten").clone();
        let next = uuid::Builder::from_random_bytes([7; 16]).into_uuid();
        let expected = ForgetTransfer {
            tenant: job.tenant,
            transfer: TransferId::new(TRANSFER),
            next: JobId::new(next),
            now: start(),
        };
        assert_eq!(forgotten, [expected]);
        assert!(world.sent().is_empty());
    }
}

#[tokio::test]
async fn failures_say_whether_to_try_again() {
    use JobFailure::{Permanent, Retry};
    let code = JobErrorCode::new("test_code");
    let lost = || StorageError::Unavailable("lost".to_owned());
    let world = || World::new(notice("es", PreviousOwner::Admin));
    for (world, expected) in [
        (
            World {
                notice: Err(lost()),
                ..world()
            },
            Retry(STORAGE),
        ),
        (
            World {
                delivery: Err(DeliveryError::Temporary(code)),
                ..world()
            },
            Retry(code),
        ),
        (
            World {
                delivery: Err(DeliveryError::Permanent(code)),
                ..world()
            },
            Permanent(code),
        ),
    ] {
        let failed = run(&Arc::new(world), OwnershipEmail::NewOwner).await;
        assert_eq!(failed, Err(expected));
    }
    let world = Arc::new(World {
        forgets: Err(lost()),
        ..world()
    });
    let failed = run_job(&world, None, &job(FORGET_TRANSFER)).await;
    assert_eq!(failed, Err(Retry(STORAGE)));
    let world = Arc::new(World {
        random: None,
        ..World::new(notice("es", PreviousOwner::Admin))
    });
    let failed = run_job(&world, None, &job(FORGET_TRANSFER)).await;
    assert_eq!(failed, Err(Retry(ENTROPY)));
}

#[tokio::test]
async fn a_job_that_names_no_transfer_is_given_up() {
    let world = Arc::new(World::new(notice("es", PreviousOwner::Admin)));
    for payload in [
        "{}",
        "",
        "{\"transfer_id\":\"x\"}",
        "{\"sign_in_id\":\"x\"}",
    ] {
        for email in [Some(OwnershipEmail::Invitation), None] {
            let mut job = job(FORGET_TRANSFER);
            job.payload = StoredPayload::new(payload.to_owned());
            let failed = run_job(&world, email, &job).await;
            assert_eq!(failed, Err(JobFailure::Permanent(PAYLOAD)), "{payload}");
        }
    }
    assert!(world.asked.lock().expect("asked").is_empty());
    assert!(world.forgotten.lock().expect("forgotten").is_empty());
}
