use proptest::prelude::*;
use uuid::Uuid;

use super::*;

fn at(seconds: i64) -> Timestamp {
    Timestamp::from_second(1_900_000_000 + seconds).expect("timestamp")
}

fn random(numbers: &[u32]) -> [u8; 32] {
    let mut bytes = [0xff; 32];
    for (chunk, number) in bytes.chunks_exact_mut(4).zip(numbers) {
        chunk.copy_from_slice(&number.to_be_bytes());
    }
    bytes
}

fn code(text: &str) -> SignInCode {
    SignInCode::parse(text).expect("code")
}

#[test]
fn a_code_is_six_digits_with_leading_zeros() {
    for (number, expected) in [
        (0, "000000"),
        (42, "000042"),
        (999_999, "999999"),
        (1_000_000, "000000"),
        (0x0102_0304, "909060"),
        (4_293_999_999, "999999"),
    ] {
        let made = SignInCode::from_random(&random(&[number])).expect("code");
        assert_eq!(made.reveal(), expected, "{number}");
    }
}

/// 4 294 967 296 is no multiple of a million: the numbers past the last whole
/// one would make the first codes more likely.
#[test]
fn numbers_that_would_bias_the_code_are_thrown_away() {
    let made = SignInCode::from_random(&random(&[4_294_000_000, u32::MAX, 7]));
    assert_eq!(made.expect("code").reveal(), "000007");
    assert!(SignInCode::from_random(&[0xff; 32]).is_none());
}

#[test]
fn only_six_digits_are_a_code() {
    assert_eq!(code(" 012345\n").reveal(), "012345");
    for text in ["", "12345", "1234567", "12345a", "123 45", "１２", "-12345"] {
        assert!(SignInCode::parse(text).is_none(), "{text}");
    }
}

#[test]
fn nothing_secret_is_in_debug_output() {
    let secret = [0xab; 32];
    assert_eq!(format!("{:?}", code("123456")), "SignInCode(redacted)");
    let shown = format!("{:?}", pending());
    assert!(shown.contains("CodeHash(redacted)"), "{shown}");
    for (shown, name) in [
        (
            format!("{:?}", SignInChallenge::from_random(secret)),
            "SignInChallenge",
        ),
        (
            format!("{:?}", SessionToken::from_random(secret)),
            "SessionToken",
        ),
        (
            format!("{:?}", DeviceToken::from_random(secret)),
            "DeviceToken",
        ),
    ] {
        assert_eq!(shown, format!("{name}(redacted)"));
    }
}

#[test]
fn a_secret_round_trips_and_is_stored_as_its_sha256() {
    let token = SessionToken::from_random([0; 32]);
    assert_eq!(token.reveal(), "0".repeat(64));
    // SHA-256 of 32 zero bytes.
    assert_eq!(token.hash().as_bytes()[..4], [0x66, 0x68, 0x7a, 0xad]);
    let read = SessionToken::parse(&"0f".repeat(32)).expect("token");
    assert_eq!(read.hash(), SessionToken::from_random([0x0f; 32]).hash());
    assert!(SessionToken::parse("0f").is_none());
    let hash = SecretHash::new([3; 32]);
    assert_eq!(hash.as_bytes(), &[3; 32]);
}

#[test]
fn a_code_only_matches_with_its_own_challenge() {
    let [mine, other] = [1, 2].map(|byte| SignInChallenge::from_random([byte; 32]).hash());
    let stored = CodeHash::new(*code("123456").hash(&mine).as_bytes());
    assert!(stored.matches(&code("123456").hash(&mine)));
    assert!(!stored.matches(&code("123457").hash(&mine)));
    assert!(!stored.matches(&code("123456").hash(&other)));
}

#[test]
fn a_difference_anywhere_is_a_difference() {
    let zero = CodeHash::new([0; 32]);
    for place in 0..32 {
        let mut bytes = [0; 32];
        bytes[place] = 1;
        assert!(!zero.matches(&CodeHash::new(bytes)), "{place}");
        // Two that would cancel out.
        bytes[(place + 1) % 32] = 1;
        assert!(!zero.matches(&CodeHash::new(bytes)), "{place}");
    }
}

#[test]
fn strangers_share_a_slot_and_a_known_browser_has_its_own() {
    let email = |text| MemberEmail::new(text).expect("email");
    let ana = CodeSlot::of_email(&email("ana@example.com"));
    assert_eq!(ana, CodeSlot::of_email(&email("ANA@example.com")));
    assert_ne!(ana, CodeSlot::of_email(&email("eva@example.com")));
    let [one, two] = [1, 2].map(|byte| SecretHash::new([byte; 32]));
    assert_eq!(CodeSlot::of_device(&one), CodeSlot::of_device(&one));
    assert_ne!(CodeSlot::of_device(&one), CodeSlot::of_device(&two));
    assert_ne!(CodeSlot::of_device(&one).as_bytes(), one.as_bytes());
}

#[test]
fn five_codes_an_hour_and_fifteen_a_day() {
    let minutes = |n: i64| SignedDuration::from_mins(n);
    assert_eq!(code_wait(&[], at(0)), None);
    let burst: Vec<_> = (0..5).map(|n| at(n * 60)).collect();
    assert_eq!(code_wait(&burst[..4], at(240)), None);
    // The first of the five leaves the hour.
    assert_eq!(code_wait(&burst, at(240)), Some(minutes(56)));
    assert_eq!(
        code_wait(&burst, at(3599)),
        Some(SignedDuration::from_secs(1))
    );
    assert_eq!(code_wait(&burst, at(3600)), None);
    // The order does not matter.
    let mut reversed = burst.clone();
    reversed.reverse();
    assert_eq!(code_wait(&reversed, at(240)), Some(minutes(56)));
    // Six: two have to leave.
    let six: Vec<_> = (0..6).map(|n| at(n * 60)).collect();
    assert_eq!(code_wait(&six, at(300)), Some(minutes(56)));

    let day: Vec<_> = (0..15).map(|n| at(n * 3600)).collect();
    let now = at(14 * 3600 + 1800);
    assert_eq!(code_wait(&day[1..], now), None);
    assert_eq!(code_wait(&day, now), Some(minutes(9 * 60 + 30)));
    // Both limits at once: the longer wait.
    let mut both = day[..10].to_vec();
    both.extend((0..5).map(|n| at(14 * 3600 + n)));
    assert_eq!(code_wait(&both, now), Some(minutes(9 * 60 + 30)));
}

fn pending() -> PendingCode {
    let challenge = SignInChallenge::from_random([1; 32]).hash();
    PendingCode {
        code: Some(code("123456").hash(&challenge)),
        wrong: 0,
        asked: at(0),
        closed: false,
    }
}

fn check(request: PendingCode, text: &str, now: Timestamp) -> CodeVerdict {
    let challenge = SignInChallenge::from_random([1; 32]).hash();
    request.check(&code(text).hash(&challenge), now)
}

#[test]
fn a_code_works_for_ten_minutes_and_five_wrong_ones() {
    let request = pending();
    assert_eq!(check(request, "123456", at(599)), CodeVerdict::Right);
    assert_eq!(check(request, "123456", at(600)), CodeVerdict::Closed);
    assert_eq!(check(request, "654321", at(1)), CodeVerdict::Wrong);
    let wrong = |wrong| PendingCode { wrong, ..request };
    assert_eq!(check(wrong(4), "123456", at(1)), CodeVerdict::Right);
    assert_eq!(check(wrong(5), "123456", at(1)), CodeVerdict::Closed);
    assert_eq!(check(wrong(6), "123456", at(1)), CodeVerdict::Closed);
}

#[test]
fn a_closed_request_takes_no_code() {
    let request = PendingCode {
        closed: true,
        ..pending()
    };
    assert_eq!(check(request, "123456", at(1)), CodeVerdict::Closed);
}

/// The same answers as for a code that exists, so nothing tells them apart.
#[test]
fn without_a_code_every_one_is_wrong() {
    let request = PendingCode {
        code: None,
        ..pending()
    };
    assert_eq!(check(request, "123456", at(1)), CodeVerdict::Wrong);
    assert_eq!(check(request, "123456", at(600)), CodeVerdict::Closed);
}

#[test]
fn the_periods_are_those_of_the_documentation() {
    let day = 86_400;
    let seconds = [
        CODE_TTL,
        SESSION_IDLE,
        SESSION_MAX,
        SESSION_TOUCH,
        DEVICE_TTL,
    ];
    let expected = [600, 7 * day, 30 * day, 3_600, 180 * day];
    assert_eq!(seconds.map(|period| period.as_secs()), expected);
}

#[test]
fn a_session_ends_after_a_week_idle_or_a_month() {
    const DAY: i64 = 24 * 3600;
    let session = |used| SessionTimes {
        created: at(0),
        used: at(used),
    };
    assert!(session(0).is_live(at(7 * DAY - 1)));
    assert!(!session(0).is_live(at(7 * DAY)));
    assert!(session(29 * DAY).is_live(at(30 * DAY - 1)));
    assert!(!session(29 * DAY).is_live(at(30 * DAY)));
    assert!(!session(0).is_stale(at(3599)));
    assert!(session(0).is_stale(at(3600)));
}

#[test]
fn a_sign_in_is_recent_for_ten_minutes() {
    assert!(is_recent_sign_in(at(0), at(0)));
    assert!(is_recent_sign_in(at(0), at(600)));
    assert!(!is_recent_sign_in(at(0), at(601)));
}

/// Another server, whose clock is a little ahead, may have written it.
#[test]
fn a_sign_in_of_the_future_is_recent_for_a_minute_only() {
    assert!(is_recent_sign_in(at(60), at(0)));
    assert!(!is_recent_sign_in(at(61), at(0)));
}

#[test]
fn the_job_only_names_the_request() {
    let (id, request) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let job = sign_in_job(JobId::new(id), SignInId::new(request), at(0)).expect("job");
    assert_eq!(job.id.as_uuid(), id);
    assert_eq!(job.kind.as_str(), "panel.sign_in_code");
    assert_eq!(
        job.payload.as_json(),
        format!("{{\"sign_in_id\":\"{request}\"}}")
    );
    assert_eq!((job.run_at, job.max_attempts.get()), (at(0), 6));
}

proptest! {
    #[test]
    fn every_code_reads_back(bytes in any::<[u8; 32]>()) {
        let made = SignInCode::from_random(&bytes).expect("code");
        prop_assert_eq!(SignInCode::parse(&made.reveal()), Some(made));
    }
}
