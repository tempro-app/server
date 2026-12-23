//! Secrets and identifiers from the source of randomness.

use tempro_core::Entropy;
use uuid::{Builder, Uuid};

use crate::error::ApiError;

/// 32 bytes that nobody can guess.
pub(crate) fn bytes(entropy: &dyn Entropy) -> Result<[u8; 32], ApiError> {
    let random = entropy.random();
    random.map_err(|error| ApiError::internal(&error))
}

/// Two fresh identifiers.
pub(crate) fn ids(entropy: &dyn Entropy) -> Result<[Uuid; 2], ApiError> {
    let random = bytes(entropy)?;
    Ok([0, 16].map(|half| {
        let bytes = core::array::from_fn(|i| random[half + i]);
        Builder::from_random_bytes(bytes).into_uuid()
    }))
}
