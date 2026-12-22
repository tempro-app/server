//! The clock and the randomness of the operating system.

use jiff::Timestamp;
use tempro_core::{Clock, Entropy, EntropyError};

/// The system clock.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Timestamp {
        Timestamp::now()
    }
}

/// The CSPRNG of the operating system.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SystemEntropy;

impl Entropy for SystemEntropy {
    fn random(&self) -> Result<[u8; 32], EntropyError> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(|_| EntropyError)?;
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_system_provides_time_and_fresh_bytes() {
        let before = Timestamp::now();
        assert!(SystemClock.now() >= before);
        let (first, second) = (SystemEntropy.random(), SystemEntropy.random());
        assert!(first.is_ok() && second.is_ok());
        assert_ne!(first, second);
    }
}
