//! The secret a customer without an account manages a booking with.
//!
//! The token is shown once, when the booking is created; storage only keeps
//! its hash. It never appears in `Debug` output.

use core::fmt;

use jiff::{SignedDuration, Timestamp};
use sha2::{Digest, Sha256};

/// How long a manage token keeps working after the appointment ends: seven
/// days, enough to look a visit up afterwards without leaving a permanent key
/// to personal data. It is applied to the *current* end of the appointment,
/// so rescheduling moves the expiry with it.
pub const MANAGE_TOKEN_GRACE: SignedDuration = SignedDuration::from_hours(7 * 24);

/// The instant a token of an appointment ending at `service_end` expires.
#[must_use]
pub fn manage_token_expiry(service_end: Timestamp) -> Timestamp {
    service_end
        .checked_add(MANAGE_TOKEN_GRACE)
        .unwrap_or(Timestamp::MAX)
}

/// A manage token: 32 random bytes, written as 64 lower-case hexadecimal
/// characters (safe in URLs, headers and emails without escaping).
#[derive(Clone)]
pub struct ManageToken([u8; 32]);

impl ManageToken {
    /// Wraps bytes from a cryptographically secure generator.
    #[must_use]
    pub const fn from_random(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Reads the written form. `None` for anything [`ManageToken::reveal`]
    /// does not produce.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let digits: &[u8; 64] = text.as_bytes().try_into().ok()?;
        let mut bytes = [0; 32];
        for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
            *byte = nibble(pair[0])? * 16 + nibble(pair[1])?;
        }
        Some(Self(bytes))
    }

    /// The written form of the secret. Only for handing it to the customer.
    #[must_use]
    pub fn reveal(&self) -> String {
        self.0
            .iter()
            .flat_map(|byte| [byte / 16, byte % 16])
            .filter_map(|nibble| char::from_digit(u32::from(nibble), 16))
            .collect()
    }

    /// The hash to store and look up.
    #[must_use]
    pub fn hash(&self) -> ManageTokenHash {
        ManageTokenHash(Sha256::digest(self.0).into())
    }
}

fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

impl fmt::Debug for ManageToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ManageToken(redacted)")
    }
}

/// The SHA-256 of a [`ManageToken`]. A plain hash is enough: the token has
/// 256 bits of entropy, so there is nothing to guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ManageTokenHash([u8; 32]);

impl ManageTokenHash {
    /// The digest bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn the_written_form_is_url_safe_hexadecimal() {
        let mut bytes = [0; 32];
        bytes[0] = 0x0f;
        bytes[1] = 0xa9;
        let text = ManageToken::from_random(bytes).reveal();
        assert_eq!(text, format!("0fa9{}", "0".repeat(60)));
    }

    #[test]
    fn anything_else_is_not_a_token() {
        let valid = "0123456789abcdef".repeat(4);
        assert!(ManageToken::parse(&valid).is_some());
        for text in [
            String::new(),
            valid[1..].to_owned(),
            format!("{valid}0"),
            valid.to_uppercase(),
            valid.replacen('0', "g", 1),
            valid.replacen('1', "/", 1),
            valid.replacen('0', ":", 1),
            valid.replacen('0', "`", 1),
        ] {
            assert!(ManageToken::parse(&text).is_none(), "{text}");
        }
    }

    #[test]
    fn the_hash_is_the_sha256_of_the_bytes() {
        // SHA-256 of 32 zero bytes.
        let hash = ManageToken::from_random([0; 32]).hash();
        assert_eq!(hash.as_bytes()[..4], [0x66, 0x68, 0x7a, 0xad]);
        assert_ne!(hash, ManageToken::from_random([1; 32]).hash());
    }

    #[test]
    fn debug_output_never_shows_the_token() {
        let token = ManageToken::from_random([0xab; 32]);
        assert_eq!(format!("{token:?}"), "ManageToken(redacted)");
    }

    #[test]
    fn a_token_expires_a_week_after_the_appointment_ends() {
        let end: Timestamp = "2030-03-04T10:00:00Z".parse().expect("timestamp");
        assert_eq!(manage_token_expiry(end).to_string(), "2030-03-11T10:00:00Z");
        assert_eq!(manage_token_expiry(Timestamp::MAX), Timestamp::MAX);
    }

    proptest! {
        #[test]
        fn the_written_form_round_trips(bytes in any::<[u8; 32]>()) {
            let token = ManageToken::from_random(bytes);
            let read = ManageToken::parse(&token.reveal()).expect("round trip");
            prop_assert_eq!(read.0, bytes);
        }
    }
}
