//! Wires the API of the panel from what the configuration turns on.

use std::sync::Arc;

use tempro_api::PanelApi;

use crate::serve::Features;
use crate::system::{SystemClock, SystemEntropy};

/// The API over `store`. Its limits per address are those of the public API,
/// shared with it.
pub(crate) fn build<S>(store: S, features: &Features) -> PanelApi<S> {
    let (clock, entropy) = (Arc::new(SystemClock), Arc::new(SystemEntropy));
    let mut api = PanelApi::new(store, clock, entropy, features.protection.clone());
    if let Some(url) = &features.public_url {
        api = api.with_public_url(url.clone());
    }
    if features.mail.is_some() {
        api = api.with_emails();
    }
    api
}

/// Warns when the address of the server weakens or prevents signing in.
pub(crate) fn explain(features: &Features) {
    let (Some(url), Some(_)) = (&features.public_url, &features.mail) else {
        return;
    };
    if url.is_local_http() {
        tracing::warn!(
            "TEMPRO_PUBLIC_URL is http:// on this machine: the session cookie of the panel is not \
             Secure. Only for development"
        );
    } else if !url.is_https() {
        tracing::warn!(
            "TEMPRO_PUBLIC_URL is not https://: browsers will not keep the session of the panel"
        );
    }
}
