//! The API of the business panel: signing in with a code sent by email, the
//! session, who may act on which business, managing it ([`configuration`],
//! [`settings`]), its members ([`team`]) and its owner ([`ownership`]).
//!
//! A session travels in a cookie, so every request that changes something is
//! checked against forgery by other sites first ([`guard`]).

mod access;
mod configuration;
mod cookies;
mod dto;
mod guard;
mod ownership;
mod settings;
mod team;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{from_fn_with_state, map_response};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use tempro_core::{
    Clock, CodeOutcome, CodeRequest, ConfigurationStore, DeviceToken, Entropy, JobId, LiveSession,
    MemberEmail, MemberStore, OwnershipStore, SessionToken, SignIn, SignInChallenge, SignInId,
    SignInStore,
};
use tokio::time::{Instant, sleep_until};

use self::access::SignedIn;
use self::cookies::Cookies;
use self::dto::{CodeBody, CodeSentDto, SessionDto, SignInBody, SignedOutDto};
use crate::business::extract::Body;
use crate::business::{MAX_BODY_BYTES, no_store};
use crate::error::ApiError;
use crate::protection::{Protection, limit};
use crate::public_url::PublicUrl;
use crate::random;

/// How long the answer to a request for a code takes at least. A member costs
/// one more row than anybody else; this hides the difference.
const CODE_REPLY_TIME: Duration = Duration::from_millis(250);

/// The storage ports the panel needs.
pub trait PanelStore:
    SignInStore + MemberStore + OwnershipStore + ConfigurationStore + Clone + 'static
{
}

impl<T> PanelStore for T where
    T: SignInStore + MemberStore + OwnershipStore + ConfigurationStore + Clone + 'static
{
}

/// The API of the panel over a storage adapter, a clock and a source of
/// randomness, with its protection against abuse.
#[derive(Clone)]
pub struct PanelApi<S> {
    store: S,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
    protection: Protection,
    public_url: Option<PublicUrl>,
    /// Whether somebody sends the codes this API leaves in the queue, the emails
    /// about a transfer and those to the customers.
    emails: bool,
    code_reply_time: Duration,
}

impl<S> PanelApi<S> {
    /// Wires the API. Its clients share the limits of `protection` with
    /// whoever else it protects.
    pub fn new(
        store: S,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
        protection: Protection,
    ) -> Self {
        Self {
            store,
            clock,
            entropy,
            protection,
            public_url: None,
            emails: false,
            code_reply_time: CODE_REPLY_TIME,
        }
    }

    /// Tells the API the address the panel is opened at. The cookies need
    /// HTTPS, except when that address is `http://` on this very machine.
    #[must_use]
    pub fn with_public_url(mut self, url: PublicUrl) -> Self {
        self.public_url = Some(url);
        self
    }

    /// Lets members sign in. Only for a server whose workers send the codes.
    #[must_use]
    pub fn with_emails(mut self) -> Self {
        self.emails = true;
        self
    }

    /// Changes how long the answer to a request for a code takes at least.
    #[must_use]
    pub fn with_code_reply_time(mut self, time: Duration) -> Self {
        self.code_reply_time = time;
        self
    }

    fn cookies(&self) -> Cookies {
        let local = self
            .public_url
            .as_ref()
            .is_some_and(PublicUrl::is_local_http);
        Cookies::new(local)
    }

    fn random(&self) -> Result<[u8; 32], ApiError> {
        random::bytes(&*self.entropy)
    }
}

impl<S> fmt::Debug for PanelApi<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PanelApi").finish_non_exhaustive()
    }
}

pub(crate) fn routes<S: PanelStore>(api: PanelApi<S>) -> Router {
    let routes = Router::new()
        .route("/v1/panel/sign-in/code", post(request_code::<S>))
        .route("/v1/panel/sign-in", post(sign_in::<S>))
        .route("/v1/panel/session", get(session::<S>))
        .route("/v1/panel/sign-out", post(sign_out::<S>))
        .route(
            "/v1/panel/sign-out/everywhere",
            post(sign_out_everywhere::<S>),
        )
        .merge(configuration::routes())
        .merge(settings::routes())
        .merge(team::routes())
        .merge(ownership::routes());
    protected(routes, api)
}

/// What every route of the panel goes through, also those with a session.
fn protected<S: PanelStore>(routes: Router<PanelApi<S>>, api: PanelApi<S>) -> Router {
    let forgery = guard::Guard::new(api.public_url.clone());
    routes
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(from_fn_with_state(forgery, guard::check))
        // Before the body is read and before the handlers use the store.
        .layer(from_fn_with_state(api.protection.clone(), limit))
        .layer(map_response(no_store))
        .with_state(api)
}

async fn request_code<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    headers: HeaderMap,
    Body(body): Body<CodeBody>,
) -> Result<(StatusCode, Json<CodeSentDto>), ApiError> {
    if !api.emails {
        return Err(ApiError::SIGN_IN_UNAVAILABLE);
    }
    let email = MemberEmail::new(&body.email)?;
    let answer_at = Instant::now() + api.code_reply_time;
    let answer = api.ask(email, &headers).await;
    sleep_until(answer_at).await;
    answer.map(|sent| (StatusCode::ACCEPTED, Json(sent)))
}

impl<S: PanelStore> PanelApi<S> {
    async fn ask(&self, email: MemberEmail, headers: &HeaderMap) -> Result<CodeSentDto, ApiError> {
        let [id, job] = random::ids(&*self.entropy)?;
        let challenge = SignInChallenge::from_random(self.random()?);
        let device = self.cookies().device(headers);
        let now = self.clock.now();
        let request = CodeRequest {
            id: SignInId::new(id),
            job: JobId::new(job),
            email,
            challenge: challenge.hash(),
            device: device.map(|device| device.hash()),
            now,
        };
        match self.store.request_code(request).await? {
            CodeOutcome::Accepted => Ok(CodeSentDto::new(&challenge, now)),
            CodeOutcome::TooMany { wait } => {
                // Up: a second less would be refused again.
                let seconds = wait.as_secs() + i64::from(wait.subsec_nanos() > 0);
                let seconds = u64::try_from(seconds).unwrap_or_default().max(1);
                Err(ApiError::TOO_MANY_CODES.retry_after(seconds))
            }
        }
    }
}

async fn sign_in<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    headers: HeaderMap,
    Body(body): Body<SignInBody>,
) -> Result<Response, ApiError> {
    let (challenge, code) = body.parse().ok_or(ApiError::INVALID_SIGN_IN_CODE)?;
    // Always new ones: a token that somebody planted in the browser is worth
    // nothing afterwards.
    let session = SessionToken::from_random(api.random()?);
    let device = DeviceToken::from_random(api.random()?);
    let cookies = api.cookies();
    let now = api.clock.now();
    let request = SignIn {
        challenge: challenge.hash(),
        code,
        session: session.hash(),
        device: device.hash(),
        old_session: cookies.session(&headers).map(|old| old.hash()),
        old_device: cookies.device(&headers).map(|old| old.hash()),
        now,
    };
    let opened = api.store.sign_in(request).await?;
    // The code is spent: from here on nothing may fail.
    let opened = opened.ok_or(ApiError::INVALID_SIGN_IN_CODE)?;
    tracing::info!("somebody signed in to the panel");
    let body = SessionDto::new(&opened.email, &opened.memberships);
    Ok((cookies.signed_in(&session, &device), Json(body)).into_response())
}

async fn session<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    SignedIn(LiveSession { email, .. }): SignedIn,
) -> Result<Json<SessionDto>, ApiError> {
    let memberships = api.store.memberships(email.clone()).await?;
    Ok(Json(SessionDto::new(&email, &memberships)))
}

/// Works without a session too: the outcome is the same.
async fn sign_out<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let cookies = api.cookies();
    if let Some(session) = cookies.session(&headers) {
        api.store.sign_out(session.hash()).await?;
    }
    Ok((cookies.signed_out(), Json(SignedOutDto::new())).into_response())
}

async fn sign_out_everywhere<S: PanelStore>(
    State(api): State<PanelApi<S>>,
    SignedIn(LiveSession { email, .. }): SignedIn,
) -> Result<Response, ApiError> {
    api.store
        .sign_out_everywhere(email, api.clock.now())
        .await?;
    let cookies = api.cookies().signed_out_everywhere();
    Ok((cookies, Json(SignedOutDto::new())).into_response())
}
