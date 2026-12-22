use uuid::Uuid;

use super::*;

const REMINDER: JobKind = JobKind::from_static("booking.reminder");
const DOWN: JobErrorCode = JobErrorCode::new("smtp_unavailable");

#[test]
fn a_kind_is_a_short_plain_name() {
    let longest = "a".repeat(MAX_JOB_NAME_LEN);
    for name in ["a", "z", "booking.reminder", "a_1.b2", "a0", "a9", &longest] {
        let kind = JobKind::parse(name.to_owned()).expect(name);
        assert_eq!(kind.as_str(), name);
        assert_eq!(kind.to_string(), name);
    }
    let too_long = "a".repeat(MAX_JOB_NAME_LEN + 1);
    for name in [
        "", "1a", ".a", "_a", "A", "aB", "a b", "a-b", "a/b", "ñ", "a\n", "`", "{", "a:", &too_long,
    ] {
        assert_eq!(
            JobKind::parse(name.to_owned()),
            Err(JobError::InvalidName),
            "{name:?}"
        );
    }
    assert_eq!(REMINDER.as_str(), "booking.reminder");
    // Also outside a constant.
    assert_eq!(JobKind::from_static("booking.reminder"), REMINDER);
}

#[test]
#[should_panic(expected = "invalid job name")]
fn an_invalid_constant_kind_does_not_compile_or_panics() {
    let _ = JobKind::from_static("Not a name");
}

#[test]
#[should_panic(expected = "invalid job name")]
fn an_invalid_error_code_does_not_compile_or_panics() {
    let _ = JobErrorCode::new("ana@example.com");
}

#[test]
fn an_error_code_shows_its_name() {
    assert_eq!(DOWN.as_str(), "smtp_unavailable");
    assert_eq!(JobErrorCode::new("smtp_unavailable"), DOWN);
    assert_eq!(DOWN.to_string(), "smtp_unavailable");
    assert_eq!(JobErrorCode::LEASE_EXPIRED.as_str(), "lease_expired");
}

#[test]
fn a_payload_is_a_json_object_of_identifiers() {
    let (booking, appointment) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let payload = JobPayload::of_ids(&[("booking_id", booking), ("appointment_id", appointment)]);
    assert_eq!(
        payload.expect("valid").as_json(),
        "{\"appointment_id\":\"00000000-0000-0000-0000-000000000002\",\
         \"booking_id\":\"00000000-0000-0000-0000-000000000001\"}"
    );
    assert_eq!(JobPayload::of_ids(&[]).expect("empty").as_json(), "{}");
    assert_eq!(
        JobPayload::of_ids(&[("a\"b", booking)]),
        Err(JobError::InvalidName)
    );
}

#[test]
fn debug_output_never_shows_a_payload() {
    let new = JobPayload::of_ids(&[("booking_id", Uuid::from_u128(1))]).expect("valid");
    assert_eq!(format!("{new:?}"), "JobPayload(redacted)");
    let payload = StoredPayload::new("{\"name\":\"Ana\"}".to_owned());
    assert_eq!(payload.as_json(), "{\"name\":\"Ana\"}");
    assert_eq!(format!("{payload:?}"), "StoredPayload(redacted)");
    let job = claimed(1, 3, payload);
    assert!(!format!("{job:?}").contains("Ana"), "{job:?}");
}

fn claimed(attempt: u32, max_attempts: u32, payload: StoredPayload) -> ClaimedJob {
    ClaimedJob {
        id: JobId::new(Uuid::from_u128(7)),
        tenant: TenantId::new(Uuid::from_u128(8)),
        kind: REMINDER,
        payload,
        run_at: Timestamp::UNIX_EPOCH,
        attempt,
        max_attempts,
    }
}

#[test]
fn a_claimed_job_knows_its_fence_and_its_last_attempt() {
    let payload = StoredPayload::new("{}".to_owned());
    let job = claimed(2, 3, payload.clone());
    let fence = JobClaim {
        id: job.id,
        attempt: 2,
    };
    assert_eq!(job.claim(), fence);
    assert!(!job.is_last_attempt());
    assert!(claimed(3, 3, payload.clone()).is_last_attempt());
    assert!(claimed(4, 3, payload).is_last_attempt());
}

#[test]
fn errors_describe_themselves() {
    assert_eq!(
        JobError::InvalidName.to_string(),
        "a job name has 1 to 64 characters: a lower-case letter, then a-z, 0-9, `_` or `.`"
    );
}
