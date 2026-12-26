//! Members, codes and sessions of the panel.

use tempro_core::{
    CodeOutcome, CodeRequest, Membership, NewMember, Role, SignIn, StorageError, TenantId,
};
use uuid::Uuid;

use crate::support::business::business;
use crate::support::panel::{
    OWNER, answers, asks, asks_from, challenge, device, email, hours, issue, live, member, opens,
    sent, session, sign_in, sign_in_with,
};
use crate::support::{Store, fixture, mins, now};

/// A configured business with [`OWNER`].
async fn owned<S: Store>(store: &S) -> TenantId {
    let tenant = business(store, 1).await.fixture.tenant;
    let owner = member(tenant, OWNER, Role::Owner);
    store.add_member(owner).await.expect("owner");
    tenant
}

const ACCEPTED: Result<CodeOutcome, StorageError> = Ok(CodeOutcome::Accepted);

pub(crate) async fn a_code_opens_one_session_once<S: Store>(store: S) {
    let tenant = owned(&store).await;
    assert_eq!(store.request_code(asks(1, OWNER, now())).await, ACCEPTED);
    let jobs = store.stored_jobs(tenant).await;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].kind, "panel.sign_in_code");
    let id = Uuid::from_u128(1);
    assert_eq!(jobs[0].payload, format!("{{\"sign_in_id\":\"{id}\"}}"));

    // Nothing works before the email is written.
    let early = opens(&store, answers(1, "123456", now())).await;
    assert_eq!(early, Ok(false));
    let issued = store.issue_code(issue(1, tenant, "123456", now())).await;
    let issued = issued.expect("issue").expect("open");
    assert_eq!(issued.to.as_str(), OWNER);
    assert_eq!(issued.locale.expect("locale").as_str(), "es-ES");

    // The code of somebody else's challenge is no code.
    let other = SignIn {
        challenge: challenge(2),
        ..answers(1, "123456", now())
    };
    assert_eq!(opens(&store, other).await, Ok(false));
    assert_eq!(store.find_session(session(1), now()).await, Ok(None));
    let right = answers(1, "123456", now() + mins(9));
    assert_eq!(opens(&store, right).await, Ok(true));
    let found = store.find_session(session(1), now() + mins(9)).await;
    assert_eq!(found, Ok(Some(live(OWNER, now() + mins(9)))));

    let again = SignIn {
        session: session(3),
        device: device(3),
        ..answers(1, "123456", now() + mins(9))
    };
    assert_eq!(opens(&store, again).await, Ok(false), "used");
    assert_eq!(store.find_session(session(3), now()).await, Ok(None));
}

pub(crate) async fn signing_in_replaces_what_the_browser_had<S: Store>(store: S) {
    let tenant = owned(&store).await;
    sign_in(&store, 1, tenant, OWNER, now()).await;
    let asked = store.request_code(asks(2, OWNER, now())).await;
    assert_eq!(asked, ACCEPTED);
    let issued = store.issue_code(issue(2, tenant, "000000", now())).await;
    assert!(issued.expect("issue").is_some());
    let replaces = SignIn {
        old_session: Some(session(1)),
        old_device: Some(device(1)),
        ..answers(2, "000000", now())
    };
    assert_eq!(opens(&store, replaces).await, Ok(true));
    assert_eq!(store.find_session(session(1), now()).await, Ok(None));
    let found = store.find_session(session(2), now()).await;
    assert_eq!(found, Ok(Some(live(OWNER, now()))));
    assert_eq!(store.panel_rows().await, [2, 1, 1]);
}

pub(crate) async fn five_wrong_codes_close_a_request<S: Store>(store: S) {
    let tenant = owned(&store).await;
    for (n, wrong, expected) in [(1, 4, true), (2, 5, false)] {
        assert_eq!(store.request_code(asks(n, OWNER, now())).await, ACCEPTED);
        let issued = store.issue_code(issue(n, tenant, "123456", now())).await;
        assert!(issued.expect("issue").is_some());
        for _ in 0..wrong {
            let guess = opens(&store, answers(n, "654321", now())).await;
            assert_eq!(guess, Ok(false));
        }
        let right = opens(&store, answers(n, "123456", now())).await;
        assert_eq!(right, Ok(expected), "after {wrong}");
    }
}

pub(crate) async fn simultaneous_guesses_are_all_counted<S: Store>(store: S) {
    let tenant = owned(&store).await;
    assert_eq!(store.request_code(asks(1, OWNER, now())).await, ACCEPTED);
    let issued = store.issue_code(issue(1, tenant, "123456", now())).await;
    assert!(issued.expect("issue").is_some());
    let guesses: Vec<_> = (0..5)
        .map(|_| {
            let store = store.clone();
            tokio::spawn(async move { opens(&store, answers(1, "654321", now())).await })
        })
        .collect();
    for guess in guesses {
        assert_eq!(guess.await.expect("task"), Ok(false));
    }
    let right = opens(&store, answers(1, "123456", now())).await;
    assert_eq!(right, Ok(false), "every guess counted");
}

pub(crate) async fn simultaneous_right_codes_open_one_session<S: Store>(store: S) {
    let tenant = owned(&store).await;
    assert_eq!(store.request_code(asks(1, OWNER, now())).await, ACCEPTED);
    let issued = store.issue_code(issue(1, tenant, "123456", now())).await;
    assert!(issued.expect("issue").is_some());
    let attempts: Vec<_> = (10..18)
        .map(|n| {
            let store = store.clone();
            let attempt = SignIn {
                session: session(n),
                device: device(n),
                ..answers(1, "123456", now())
            };
            tokio::spawn(async move { opens(&store, attempt).await })
        })
        .collect();
    let mut opened = 0;
    for attempt in attempts {
        opened += u32::from(attempt.await.expect("task").expect("sign in"));
    }
    assert_eq!(opened, 1);
}

pub(crate) async fn only_the_last_code_works<S: Store>(store: S) {
    let tenant = owned(&store).await;
    for n in [1, 2] {
        assert_eq!(store.request_code(asks(n, OWNER, now())).await, ACCEPTED);
    }
    // The job of the first one has nothing to send any more.
    let first = store.issue_code(issue(1, tenant, "111111", now())).await;
    assert_eq!(first, Ok(None));
    // Every attempt of a job makes its own code.
    for text in ["222222", "333333"] {
        let issued = store.issue_code(issue(2, tenant, text, now())).await;
        assert!(issued.expect("issue").is_some());
    }
    for (n, text, expected) in [
        (1, "111111", false),
        (2, "222222", false),
        (2, "333333", true),
    ] {
        let done = opens(&store, answers(n, text, now())).await;
        assert_eq!(done, Ok(expected), "{text}");
    }
}

pub(crate) async fn no_code_is_written_when_it_would_not_work<S: Store>(store: S) {
    let tenant = owned(&store).await;
    let other = business(&store, 0).await.fixture.tenant;
    assert_eq!(store.request_code(asks(1, OWNER, now())).await, ACCEPTED);
    for (what, issue) in [
        ("late", issue(1, tenant, "123456", now() + mins(10))),
        ("unknown", issue(9, tenant, "123456", now())),
        ("no member there", issue(1, other, "123456", now())),
    ] {
        assert_eq!(store.issue_code(issue).await, Ok(None), "{what}");
    }
    let done = opens(&store, answers(1, "123456", now())).await;
    assert_eq!(done, Ok(false));
}

pub(crate) async fn an_email_of_nobody_gets_the_same_answers<S: Store>(store: S) {
    let tenant = owned(&store).await;
    let nobody = "nobody@salon.example";
    for n in 1..=5 {
        assert_eq!(store.request_code(asks(n, nobody, now())).await, ACCEPTED);
    }
    assert_eq!(store.stored_jobs(tenant).await, []);
    let issued = store.issue_code(issue(5, tenant, "123456", now())).await;
    assert_eq!(issued, Ok(None));
    let done = opens(&store, answers(5, "123456", now())).await;
    assert_eq!(done, Ok(false));
    let limited = store.request_code(asks(6, nobody, now())).await;
    assert_eq!(limited, Ok(CodeOutcome::TooMany { wait: hours(1) }));
}

pub(crate) async fn simultaneous_requests_do_not_exceed_the_limit<S: Store>(store: S) {
    owned(&store).await;
    let requests: Vec<_> = (1..=12)
        .map(|n| {
            let store = store.clone();
            tokio::spawn(async move { store.request_code(asks(n, OWNER, now())).await })
        })
        .collect();
    let mut accepted = 0;
    for request in requests {
        let outcome = request.await.expect("task").expect("request");
        accepted += u32::from(outcome == CodeOutcome::Accepted);
    }
    assert_eq!(accepted, 5);
}

/// Somebody who asks for codes for a member all day.
pub(crate) async fn a_stranger_cannot_lock_a_member_out<S: Store>(store: S) {
    let tenant = owned(&store).await;
    sign_in(&store, 1, tenant, OWNER, now()).await;
    let known = |n, now| CodeRequest {
        device: Some(device(1)),
        ..asks(n, OWNER, now)
    };
    let later = now() + hours(2);
    assert_eq!(store.request_code(known(10, later)).await, ACCEPTED);
    let issued = store.issue_code(issue(10, tenant, "123456", later)).await;
    assert!(issued.expect("issue").is_some());
    for n in 20..25 {
        assert_eq!(store.request_code(asks(n, OWNER, later)).await, ACCEPTED);
    }
    let stranger = store.request_code(asks(25, OWNER, later)).await;
    assert_eq!(stranger, Ok(CodeOutcome::TooMany { wait: hours(1) }));

    // The browser of the member: its code still works, and so does another.
    let done = opens(&store, answers(10, "123456", later)).await;
    assert_eq!(done, Ok(true));
    assert_eq!(store.request_code(known(11, later)).await, ACCEPTED);
    // It is known for that email only, and not for ever.
    let mut other = asks(30, "nobody@salon.example", later);
    other.device = Some(device(1));
    assert_eq!(store.request_code(other).await, ACCEPTED);
    let much_later = now() + hours(180 * 24);
    for n in 40..45 {
        let asked = store.request_code(asks(n, OWNER, much_later)).await;
        assert_eq!(asked, ACCEPTED);
    }
    let forgotten = store.request_code(known(45, much_later)).await;
    assert_eq!(forgotten, Ok(CodeOutcome::TooMany { wait: hours(1) }));
}

pub(crate) async fn a_limited_request_leaves_the_last_code_alone<S: Store>(store: S) {
    let tenant = owned(&store).await;
    for n in 1..=5 {
        assert_eq!(store.request_code(asks(n, OWNER, now())).await, ACCEPTED);
    }
    let issued = store.issue_code(issue(5, tenant, "123456", now())).await;
    assert!(issued.expect("issue").is_some());
    let limited = store.request_code(asks(6, OWNER, now())).await;
    assert!(matches!(limited, Ok(CodeOutcome::TooMany { .. })));
    let done = opens(&store, answers(5, "123456", now())).await;
    assert_eq!(done, Ok(true));
}

pub(crate) async fn a_session_lives_while_it_is_used_up_to_a_month<S: Store>(store: S) {
    let tenant = owned(&store).await;
    sign_in(&store, 1, tenant, OWNER, now()).await;
    sign_in(&store, 2, tenant, OWNER, now()).await;
    let is_live = async |n: u8, day: i64| {
        let found = store.find_session(session(n), now() + hours(24 * day));
        found.await.expect("session").is_some()
    };
    for day in [6, 12, 18, 24, 29] {
        assert!(is_live(1, day).await, "day {day}");
    }
    assert!(!is_live(1, 30).await, "a month");
    assert!(!is_live(2, 7).await, "a week without use");
}

pub(crate) async fn signing_out_ends_one_session_or_all<S: Store>(store: S) {
    let tenant = owned(&store).await;
    let admin = member(tenant, "admin@salon.example", Role::Admin);
    store.add_member(admin).await.expect("admin");
    for n in 1..=3 {
        sign_in(&store, n, tenant, OWNER, now()).await;
    }
    sign_in(&store, 4, tenant, "admin@salon.example", now()).await;
    let live = async || {
        let mut live = Vec::new();
        for n in 1..=4 {
            let found = store.find_session(session(n), now()).await;
            live.push(found.expect("session").is_some());
        }
        live
    };
    assert_eq!(live().await, [true; 4]);
    store.sign_out(session(1)).await.expect("sign out");
    store.sign_out(session(1)).await.expect("again");
    assert_eq!(live().await, [false, true, true, true]);
    let everywhere = store.sign_out_everywhere(email(OWNER), now()).await;
    everywhere.expect("everywhere");
    assert_eq!(live().await, [false, false, false, true]);
    assert_eq!(store.panel_rows().await, [4, 1, 1], "devices too");
}

pub(crate) async fn what_ended_is_removed_by_later_requests<S: Store>(store: S) {
    let tenant = owned(&store).await;
    sign_in(&store, 1, tenant, OWNER, now()).await;
    let nobody = "nobody@salon.example";
    let request = async |n: u8, days: i64| {
        let asked = store.request_code(asks(n, nobody, now() + hours(24 * days)));
        assert_eq!(asked.await, ACCEPTED);
        store.panel_rows().await
    };
    assert_eq!(request(2, 0).await, [2, 1, 1]);
    assert_eq!(request(3, 1).await, [1, 1, 1], "codes after a day");
    assert_eq!(request(4, 7).await, [1, 0, 1], "a session after a week");
    assert_eq!(request(5, 180).await, [1, 0, 0]);
}

pub(crate) async fn a_business_has_one_owner_and_each_email_once<S: Store>(store: S) {
    let configured = business(&store, 1).await;
    let (tenant, staff) = (configured.fixture.tenant, configured.fixture.id(0));
    let add = async |tenant, address, role, staff| {
        let member = member(tenant, address, role);
        store.add_member(NewMember { staff, ..member }).await
    };
    assert_eq!(add(tenant, OWNER, Role::Owner, Some(staff)).await, Ok(()));
    let second = add(tenant, "eva@salon.example", Role::Owner, None).await;
    assert_eq!(second, Err(StorageError::OwnerExists));
    for role in [Role::Owner, Role::Admin] {
        let again = add(tenant, "OWNER@salon.example", role, None).await;
        assert_eq!(again, Err(StorageError::AlreadyMember));
    }
    for name in ["eva@salon.example", "leo@salon.example"] {
        let more = add(tenant, name, Role::Admin, None).await;
        assert_eq!(more, Ok(()));
    }

    let other = business(&store, 1).await.fixture;
    let foreign = add(other.tenant, OWNER, Role::Professional, Some(staff)).await;
    assert_eq!(foreign, Err(StorageError::NotFound), "staff of another");
    let nowhere = TenantId::new(Uuid::new_v4());
    let unknown = add(nowhere, OWNER, Role::Owner, None).await;
    assert_eq!(unknown, Err(StorageError::NotFound));
}

pub(crate) async fn one_email_may_belong_to_several_businesses<S: Store>(store: S) {
    let (a, b) = (business(&store, 1).await, business(&store, 1).await);
    let staff = b.fixture.id(0);
    let (a, b) = (a.fixture.tenant, b.fixture.tenant);
    assert_eq!(store.memberships(email(OWNER)).await, Ok(vec![]));
    let owner = member(a, OWNER, Role::Owner);
    store.add_member(owner.clone()).await.expect("owner");
    let professional = NewMember {
        staff: Some(staff),
        ..member(b, OWNER, Role::Professional)
    };
    store.add_member(professional).await.expect("professional");
    let eva = member(b, "eva@salon.example", Role::Owner);
    store.add_member(eva).await.expect("another");
    // One without a configuration has no address to manage it at.
    let bare = fixture(&store, 0).await.tenant;
    let member = member(bare, OWNER, Role::Owner);
    store.add_member(member).await.expect("unconfigured");

    let found = store.memberships(email(OWNER)).await.expect("found");
    assert_eq!(found.len(), 2);
    let of = |tenant| -> &Membership {
        let mut found = found.iter().filter(|m| m.tenant == tenant);
        found.next().expect("membership")
    };
    assert_eq!((of(a).role, of(a).staff), (Role::Owner, None));
    assert_eq!(of(a).member, owner.member);
    assert_eq!((of(b).role, of(b).staff), (Role::Professional, Some(staff)));
    assert_eq!(of(b).business.as_str(), "Test barber");
    let slug = store.find_tenant(&of(b).slug).await;
    assert_eq!(slug, Ok(Some(b)));

    // One code opens them all, and the email goes out once.
    assert_eq!(store.request_code(asks(1, OWNER, now())).await, ACCEPTED);
    let mut jobs = 0;
    for tenant in [a, b, bare] {
        jobs += store.stored_jobs(tenant).await.len();
    }
    assert_eq!(jobs, 1);
}

/// Its language is that of the email.
pub(crate) async fn a_configured_business_sends_the_code<S: Store>(store: S) {
    // Before any other, and without settings.
    let bare = TenantId::new(Uuid::from_u128(1));
    store.create_tenant(bare).await.expect("tenant");
    let unconfigured = member(bare, OWNER, Role::Owner);
    store.add_member(unconfigured).await.expect("member");
    assert_eq!(store.request_code(asks(1, OWNER, now())).await, ACCEPTED);
    assert_eq!(store.stored_jobs(bare).await.len(), 1, "the only one");

    let tenant = owned(&store).await;
    assert_eq!(store.request_code(asks(2, OWNER, now())).await, ACCEPTED);
    assert_eq!(store.stored_jobs(bare).await.len(), 1);
    assert_eq!(store.stored_jobs(tenant).await.len(), 1);
}

pub(crate) async fn signing_in_returns_what_the_session_opens<S: Store>(store: S) {
    let tenant = owned(&store).await;
    let other = business(&store, 1).await.fixture.tenant;
    let professional = member(other, OWNER, Role::Professional);
    store.add_member(professional).await.expect("member");
    assert_eq!(store.request_code(asks(1, OWNER, now())).await, ACCEPTED);
    let issued = store.issue_code(issue(1, tenant, "123456", now())).await;
    assert!(issued.expect("issue").is_some());
    let opened = store.sign_in(answers(1, "123456", now())).await;
    let opened = opened.expect("sign in").expect("opened");
    assert_eq!(opened.email, email(OWNER));
    assert_eq!(opened.memberships.len(), 2);
    let read = store.memberships(email(OWNER)).await;
    assert_eq!(read, Ok(opened.memberships));
}

pub(crate) async fn signing_out_everywhere_closes_the_codes_too<S: Store>(store: S) {
    let tenant = owned(&store).await;
    let admin = "admin@salon.example";
    let more = member(tenant, admin, Role::Admin);
    store.add_member(more).await.expect("admin");
    sign_in(&store, 1, tenant, OWNER, now()).await;
    // One sent to a known browser, one to any other, and one of somebody else.
    let known = CodeRequest {
        device: Some(device(1)),
        ..asks(2, OWNER, now())
    };
    for request in [known, asks(3, OWNER, now()), asks(4, admin, now())] {
        assert_eq!(store.request_code(request).await, ACCEPTED);
    }
    for n in [2, 4] {
        let issued = store.issue_code(issue(n, tenant, "123456", now())).await;
        assert!(issued.expect("issue").is_some());
    }
    let everywhere = store.sign_out_everywhere(email(OWNER), now()).await;
    everywhere.expect("everywhere");
    assert_eq!(opens(&store, answers(2, "123456", now())).await, Ok(false));
    // The one that was not sent yet is not sent any more.
    let late = store.issue_code(issue(3, tenant, "123456", now())).await;
    assert_eq!(late, Ok(None));
    assert_eq!(opens(&store, answers(4, "123456", now())).await, Ok(true));
}

pub(crate) async fn a_limited_request_cleans_too<S: Store>(store: S) {
    let tenant = owned(&store).await;
    sign_in(&store, 1, tenant, OWNER, now()).await;
    let ends = now() + hours(7 * 24);
    let nobody = "nobody@salon.example";
    for n in 2..=6 {
        let asked = store.request_code(asks(n, nobody, ends - mins(1))).await;
        assert_eq!(asked, ACCEPTED);
    }
    assert_eq!(store.panel_rows().await, [5, 1, 1]);
    let limited = store.request_code(asks(7, nobody, ends)).await;
    assert!(matches!(limited, Ok(CodeOutcome::TooMany { .. })));
    assert_eq!(store.panel_rows().await, [5, 0, 1]);
}

/// Everything at once, with old rows to remove: nothing blocks for good.
pub(crate) async fn simultaneous_operations_do_not_block_each_other<S: Store>(store: S) {
    let tenant = owned(&store).await;
    for n in 1..=4 {
        sign_in(&store, n, tenant, OWNER, now()).await;
    }
    let later = now() + hours(7 * 24);
    assert_eq!(store.request_code(asks(5, OWNER, later)).await, ACCEPTED);
    let much_later = later + hours(25);
    let tasks: Vec<_> = (10..34)
        .map(|n| {
            let store = store.clone();
            tokio::spawn(async move {
                match n % 4 {
                    0 => store
                        .sign_out_everywhere(email(OWNER), much_later)
                        .await
                        .map(drop),
                    1 => opens(&store, answers(5, "123456", much_later))
                        .await
                        .map(drop),
                    _ => store
                        .request_code(asks(n, OWNER, much_later))
                        .await
                        .map(drop),
                }
            })
        })
        .collect();
    for task in tasks {
        assert_eq!(task.await.expect("task"), Ok(()));
    }
}

pub(crate) async fn the_ten_newest_browsers_are_remembered<S: Store>(store: S) {
    let tenant = owned(&store).await;
    let admin = "admin@salon.example";
    let more = member(tenant, admin, Role::Admin);
    store.add_member(more).await.expect("admin");
    sign_in(&store, 50, tenant, admin, now()).await;
    for n in 1..=11 {
        let at = now() + hours(2 * i64::from(n));
        sign_in(&store, n, tenant, OWNER, at).await;
    }
    assert_eq!(
        store.panel_rows().await[2],
        11,
        "ten, and that of the admin"
    );

    // With the codes of the email used up, only a known browser gets one.
    let later = now() + hours(22);
    for n in 20..24 {
        assert_eq!(store.request_code(asks(n, OWNER, later)).await, ACCEPTED);
    }
    let oldest = store.request_code(asks_from(1, 24, OWNER, later)).await;
    assert!(matches!(oldest, Ok(CodeOutcome::TooMany { .. })));
    for known in 2..=11 {
        let asked = store.request_code(asks_from(known, 30 + known, OWNER, later));
        assert_eq!(asked.await, ACCEPTED, "{known}");
    }
}

/// All at the same instant: which others stay is up to their hashes.
pub(crate) async fn the_browser_that_signs_in_is_always_remembered<S: Store>(store: S) {
    let tenant = owned(&store).await;
    sign_in(&store, 1, tenant, OWNER, now()).await;
    for n in 50..54 {
        assert_eq!(store.request_code(asks(n, OWNER, now())).await, ACCEPTED);
    }
    // The email has no codes left, so each request needs the last browser.
    for n in 2..=20 {
        sign_in_with(&store, n, tenant, asks_from(n - 1, n, OWNER, now())).await;
        assert_eq!(store.panel_rows().await[2], i64::from(n).min(10));
    }
}

pub(crate) async fn simultaneous_sign_ins_of_one_email_all_work<S: Store>(store: S) {
    let tenant = owned(&store).await;
    sign_in(&store, 1, tenant, OWNER, now()).await;
    for n in 2..=10 {
        sign_in_with(&store, n, tenant, asks_from(n - 1, n, OWNER, now())).await;
    }
    for (first, everywhere) in [(20, false), (40, true)] {
        // Later each time, so the browsers of the last one are the newest.
        let at = now() + mins(i64::from(first));
        // The second time, from the browsers of the first.
        let base = if everywhere { 20 } else { 1 };
        let mut tasks = Vec::new();
        for n in 0..10 {
            let request = asks_from(base + n, first + n, OWNER, at);
            sent(&store, first + n, tenant, request).await;
        }
        for n in 0..10 {
            let mut answer = answers(first + n, "123456", at);
            // Half of them say which browser they were.
            answer.old_device = (n % 2 == 0).then(|| device(base + n));
            let store = store.clone();
            tasks.push(tokio::spawn(async move {
                if everywhere && n == 5 {
                    let done = store.sign_out_everywhere(email(OWNER), now()).await;
                    return done.map(|()| true);
                }
                opens(&store, answer)
                    .await
                    .map(|opened| opened || everywhere)
            }));
        }
        for task in tasks {
            assert_eq!(task.await.expect("task"), Ok(true));
        }
        if everywhere {
            assert_eq!(store.panel_rows().await[1..], [0, 0]);
        }
    }
}
