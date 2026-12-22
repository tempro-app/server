//! Ports for what the domain needs from the process: the current time and
//! randomness. Injecting them keeps every flow deterministic in tests.

use jiff::Timestamp;

/// The current instant.
pub trait Clock: Send + Sync {
    /// Now.
    fn now(&self) -> Timestamp;
}

/// The generator failed; nothing secret can be created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the random number generator is unavailable")]
pub struct EntropyError;

/// Cryptographically secure randomness, for secrets and identifiers.
pub trait Entropy: Send + Sync {
    /// 32 fresh random bytes.
    ///
    /// # Errors
    /// [`EntropyError`] when the source fails; never predictable bytes.
    fn random(&self) -> Result<[u8; 32], EntropyError>;
}
