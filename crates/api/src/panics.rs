//! A panic while a request is answered costs that request a `500`, not the
//! connection, and nobody else anything.

use std::future::poll_fn;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::pin;
use std::task::Poll;

use axum::extract::Request;
use axum::http::{HeaderValue, header};
use axum::middleware::Next;
use axum::response::{IntoResponse as _, Response};

use crate::error::ApiError;

/// Answers `request`, or says with which error when that panics: after a
/// request that may change something, nobody knows how far it got.
///
/// The message of the panic goes to the standard error output, as always, and
/// nowhere else.
pub(crate) async fn contained(request: Request, next: Next) -> Result<Response, ApiError> {
    let error = if request.method().is_safe() {
        ApiError::INTERNAL
    } else {
        ApiError::OUTCOME_UNKNOWN
    };
    let mut answer = pin!(next.run(request));
    // Unwind safe: the future is not polled again, and what requests share
    // stays usable (locks that ignore poisoning, transactions that roll back).
    let answer = poll_fn(|cx| {
        catch_unwind(AssertUnwindSafe(|| answer.as_mut().poll(cx)))
            .map_or(Poll::Ready(None), |poll| poll.map(Some))
    });
    answer.await.ok_or_else(|| {
        tracing::error!("a request handler panicked");
        error
    })
}

/// Middleware: the error of [`contained`] in the shape of the API.
pub(crate) async fn contain(request: Request, next: Next) -> Response {
    contained(request, next).await.unwrap_or_else(|error| {
        let mut response = error.into_response();
        let no_store = HeaderValue::from_static("no-store");
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, no_store);
        response
    })
}
