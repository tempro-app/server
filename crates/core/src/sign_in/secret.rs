//! The secrets of a sign-in: 32 random bytes each, of which only the hash is
//! stored.

use core::fmt;

use sha2::{Digest, Sha256};

use crate::hex;

/// The SHA-256 of a secret with 256 random bits: there is nothing to guess, so
/// a plain hash is enough.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecretHash([u8; 32]);

impl SecretHash {
    /// Wraps a stored hash.
    #[must_use]
    pub const fn new(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The bytes to store.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

macro_rules! secrets {
    ($($(#[$meta:meta])* $name:ident;)+) => {$(
        $(#[$meta])*
        ///
        /// Written as 64 lower-case hexadecimal characters; `Debug` never
        /// shows it.
        #[derive(Clone)]
        pub struct $name([u8; 32]);

        impl $name {
            /// Wraps bytes from a cryptographically secure generator.
            #[must_use]
            pub const fn from_random(bytes: [u8; 32]) -> Self {
                Self(bytes)
            }

            /// Reads the written form. `None` for anything else.
            #[must_use]
            pub fn parse(text: &str) -> Option<Self> {
                hex::decode(text).map(Self)
            }

            /// The written form. Only for the browser it belongs to.
            #[must_use]
            pub fn reveal(&self) -> String {
                hex::encode(&self.0)
            }

            /// The hash to store and look up.
            #[must_use]
            pub fn hash(&self) -> SecretHash {
                SecretHash(Sha256::digest(self.0).into())
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(concat!(stringify!($name), "(redacted)"))
            }
        }
    )+};
}

secrets! {
    /// Proves that whoever writes a code is who asked for it.
    SignInChallenge;
    /// Opens the panel for as long as the session lasts.
    SessionToken;
    /// Marks a browser that signed in before. It opens nothing.
    DeviceToken;
}
