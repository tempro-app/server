//! The customer of a booking: name, phone and optional email.
//!
//! These types hold personal data. Their `Debug` output is redacted and their
//! errors never echo the input, so neither can reach a log by accident.

use core::fmt;

use crate::text::clean;

/// Why a customer detail was rejected. The input is never echoed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CustomerError {
    /// The name is empty, too long or has control characters.
    #[error(
        "the name must have 1 to {} characters and no control characters",
        CustomerName::MAX_CHARS
    )]
    InvalidName,
    /// The phone is not an international number.
    #[error("the phone must be international: `+`, the country code and 8 to 15 digits in total")]
    InvalidPhone,
    /// The email does not look like an address.
    #[error("the email is not a valid address")]
    InvalidEmail,
}

/// A customer's name: trimmed, 1 to 80 characters, no control characters.
#[derive(Clone, PartialEq, Eq)]
pub struct CustomerName(String);

impl CustomerName {
    /// The longest accepted name, in characters.
    pub const MAX_CHARS: usize = 80;

    /// Validates a name.
    ///
    /// # Errors
    /// [`CustomerError::InvalidName`].
    pub fn new(raw: &str) -> Result<Self, CustomerError> {
        clean(raw, Self::MAX_CHARS)
            .map(Self)
            .ok_or(CustomerError::InvalidName)
    }

    /// The name.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A phone number in E.164 form: `+` and 8 to 15 digits.
#[derive(Clone, PartialEq, Eq)]
pub struct PhoneNumber(String);

impl PhoneNumber {
    /// Normalizes a number written with spaces, dashes or parentheses. The
    /// country code is required: there is no default country to guess from.
    ///
    /// # Errors
    /// [`CustomerError::InvalidPhone`].
    pub fn new(raw: &str) -> Result<Self, CustomerError> {
        let invalid = CustomerError::InvalidPhone;
        let rest = raw.trim().strip_prefix('+').ok_or(invalid)?;
        let digits: String = rest
            .chars()
            .filter(|c| !matches!(c, ' ' | '-' | '(' | ')'))
            .collect();
        let valid = (8..=15).contains(&digits.len())
            && digits.bytes().all(|b| b.is_ascii_digit())
            // No country code starts with zero.
            && !digits.starts_with('0');
        if !valid {
            return Err(invalid);
        }
        Ok(Self(format!("+{digits}")))
    }

    /// The number, for example `+34600111222`.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// An email address after a basic check (shape and length only; whether it
/// exists is only known by writing to it).
#[derive(Clone, PartialEq, Eq)]
pub struct EmailAddress(String);

impl EmailAddress {
    /// The longest accepted address, in bytes.
    pub const MAX_LEN: usize = 254;
    const MAX_LOCAL_LEN: usize = 64;

    /// Validates an address.
    ///
    /// # Errors
    /// [`CustomerError::InvalidEmail`].
    pub fn new(raw: &str) -> Result<Self, CustomerError> {
        let invalid = CustomerError::InvalidEmail;
        let address = clean(raw, Self::MAX_LEN).ok_or(invalid)?;
        let (local, domain) = address.split_once('@').ok_or(invalid)?;
        let valid = address.len() <= Self::MAX_LEN
            && !address.contains(char::is_whitespace)
            && (1..=Self::MAX_LOCAL_LEN).contains(&local.len())
            && !domain.contains('@')
            && domain.contains('.')
            && domain.split('.').all(|label| !label.is_empty());
        if !valid {
            return Err(invalid);
        }
        Ok(Self(address))
    }

    /// The address.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

macro_rules! redacted_debug {
    ($($name:ident),+) => {$(
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "(redacted)"))
            }
        }
    )+};
}

redacted_debug!(CustomerName, PhoneNumber, EmailAddress);

/// Who a booking is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Customer {
    /// The name to call at the salon.
    pub name: CustomerName,
    /// The phone; also the key of the limit of active bookings.
    pub phone: PhoneNumber,
    /// The email, when the customer gave one.
    pub email: Option<EmailAddress>,
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn names_are_trimmed_and_bounded() {
        assert_eq!(CustomerName::new("  Ana  ").expect("valid").as_str(), "Ana");
        assert!(CustomerName::new(&"ñ".repeat(80)).is_ok());
        for raw in ["", "  ", "a\nb", &"a".repeat(81)] {
            assert_eq!(CustomerName::new(raw), Err(CustomerError::InvalidName));
        }
    }

    #[test]
    fn phones_are_normalized_to_e164() {
        for raw in [
            "+34600111222",
            " +34 600 111 222 ",
            "+34-600-111-222",
            "+(34) 600111222",
        ] {
            assert_eq!(
                PhoneNumber::new(raw).expect(raw).as_str(),
                "+34600111222",
                "{raw}"
            );
        }
    }

    #[test]
    fn phone_length_bounds_are_inclusive() {
        for (digits, valid) in [(7, false), (8, true), (15, true), (16, false)] {
            let raw = format!("+{}", "1".repeat(digits));
            assert_eq!(PhoneNumber::new(&raw).is_ok(), valid, "{digits} digits");
        }
    }

    #[test]
    fn phones_that_are_not_international_are_rejected() {
        for raw in [
            "",
            "+",
            "600111222",
            "0034600111222",
            "+0346001112",
            "++34600111222",
            "+34600+111222",
            "+34600111a22",
            "+34.600.111.222",
            "+٣٤٦٠٠١١١",
        ] {
            assert_eq!(
                PhoneNumber::new(raw),
                Err(CustomerError::InvalidPhone),
                "{raw}"
            );
        }
    }

    #[test]
    fn emails_get_a_basic_check() {
        for raw in ["a@b.co", " ana.maria+salon@mail.example.com "] {
            assert_eq!(
                EmailAddress::new(raw).expect(raw).as_str(),
                raw.trim(),
                "{raw}"
            );
        }
        for raw in [
            "", "ana", "@b.co", "a@", "a@b", "a@b.", "a@.co", "a@b..co", "a@b@c.co", "a b@c.co",
            "a@b.c\no",
        ] {
            assert_eq!(
                EmailAddress::new(raw),
                Err(CustomerError::InvalidEmail),
                "{raw}"
            );
        }
    }

    #[test]
    fn email_length_bounds_are_inclusive() {
        let with_local = |n: usize| format!("{}@b.co", "a".repeat(n));
        assert!(EmailAddress::new(&with_local(64)).is_ok());
        assert!(EmailAddress::new(&with_local(65)).is_err());
        let with_total = |n: usize| format!("a@{}.co", "b".repeat(n - 5));
        assert!(EmailAddress::new(&with_total(254)).is_ok());
        assert!(EmailAddress::new(&with_total(255)).is_err());
        // The limit is in bytes: `ñ` takes two.
        let wide = format!("a@{}.co", "ñ".repeat(125));
        assert_eq!(wide.len(), 255);
        assert!(EmailAddress::new(&wide).is_err());
    }

    #[test]
    fn debug_output_and_errors_hold_no_personal_data() {
        let customer = Customer {
            name: CustomerName::new("Ana").expect("name"),
            phone: PhoneNumber::new("+34600111222").expect("phone"),
            email: Some(EmailAddress::new("ana@mail.example").expect("email")),
        };
        assert_eq!(
            format!("{customer:?}"),
            "Customer { name: CustomerName(redacted), phone: PhoneNumber(redacted), \
             email: Some(EmailAddress(redacted)) }"
        );
        assert_eq!(
            CustomerError::InvalidName.to_string(),
            "the name must have 1 to 80 characters and no control characters"
        );
    }

    proptest! {
        #[test]
        fn normalizing_a_phone_is_idempotent(raw in "\\+[1-9]([ ()-]{0,2}[0-9]){7,14}") {
            let phone = PhoneNumber::new(&raw).expect("8 to 15 digits");
            prop_assert_eq!(PhoneNumber::new(phone.as_str()), Ok(phone));
        }

        #[test]
        fn accepted_phones_are_always_e164(raw in "\\+[1-9]([ ()-]?[0-9]){5,17}[+a]?") {
            if let Ok(phone) = PhoneNumber::new(&raw) {
                let digits = phone.as_str().strip_prefix('+').expect("plus");
                prop_assert!((8..=15).contains(&digits.len()));
                prop_assert!(digits.bytes().all(|b| b.is_ascii_digit()));
            }
        }
    }
}
