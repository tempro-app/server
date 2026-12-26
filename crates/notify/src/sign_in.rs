//! The job that sends a code to sign in to the panel.
//!
//! The code is made here, when it is about to be sent: until then it does not
//! exist, and afterwards storage only has its hash. So it is never in a job,
//! nor readable in the database. The price is that a repetition of the job
//! sends another code, and only the last one works.

#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::Arc;

use askama::Template;
use tempro_core::{
    CODE_TTL, ClaimedJob, Clock, CodeEmail, CodeToIssue, EmailMessage, EmailSender, Entropy, JobId,
    SIGN_IN_CODE, SIGN_IN_FIELD, SignInCode, SignInId, SignInStore,
};
use tempro_jobs::{HandlerFuture, JobFailure, JobHandler, JobRegistry, RegistryError};
use tempro_locale::Language;
use uuid::Builder;

use crate::handler::{ENTROPY, PAYLOAD, delivery_failure, id_in, storage_failure};
use crate::smtp::CONTENT;

/// The sender of the emails about an account. Not a business: one code opens
/// all those of the member.
pub(crate) const PRODUCT: &str = "tempro";

/// Sends the codes.
pub struct SignInEmails<S> {
    store: S,
    sender: Arc<dyn EmailSender>,
    clock: Arc<dyn Clock>,
    entropy: Arc<dyn Entropy>,
}

impl<S> fmt::Debug for SignInEmails<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignInEmails").finish_non_exhaustive()
    }
}

impl<S: SignInStore + 'static> SignInEmails<S> {
    /// Stores hashes in `store` and sends with `sender`.
    pub fn new(
        store: S,
        sender: Arc<dyn EmailSender>,
        clock: Arc<dyn Clock>,
        entropy: Arc<dyn Entropy>,
    ) -> Self {
        Self {
            store,
            sender,
            clock,
            entropy,
        }
    }

    /// Adds the handler.
    ///
    /// # Errors
    /// [`RegistryError::Duplicate`] when the kind has one.
    pub fn register(self, registry: &mut JobRegistry) -> Result<(), RegistryError> {
        registry.register(SIGN_IN_CODE, Arc::new(self))
    }

    fn random(&self) -> Result<[u8; 32], JobFailure> {
        let random = self.entropy.random();
        random.map_err(|_| JobFailure::Retry(ENTROPY))
    }

    async fn run(&self, job: &ClaimedJob) -> Result<(), JobFailure> {
        let request = id_in(job, SIGN_IN_FIELD).ok_or(JobFailure::Permanent(PAYLOAD))?;
        let code = SignInCode::from_random(&self.random()?).ok_or(JobFailure::Retry(ENTROPY))?;
        // Not that of the job: mail programs show one of two messages with the
        // same identifier, and it could be the one whose code does not work.
        let random = self.random()?;
        let bytes = core::array::from_fn(|i| random[i]);
        let message = JobId::new(Builder::from_random_bytes(bytes).into_uuid());
        let issued = self.store.issue_code(CodeToIssue {
            tenant: job.tenant,
            request: SignInId::new(request),
            code: code.clone(),
            now: self.clock.now(),
        });
        let issued = issued.await.map_err(|error| storage_failure(&error))?;
        let Some(to) = issued else {
            tracing::info!("a code to sign in is not sent: it would not work any more");
            return Ok(());
        };
        let message = write(message, to, &code);
        let message = message.map_err(|_| JobFailure::Permanent(CONTENT))?;
        self.sender.send(&message).await.map_err(delivery_failure)
    }
}

impl<S: SignInStore + 'static> JobHandler for SignInEmails<S> {
    fn handle<'a>(&'a self, job: &'a ClaimedJob) -> HandlerFuture<'a> {
        Box::pin(self.run(job))
    }
}

struct Content {
    language: Language,
    product: &'static str,
    code: String,
    minutes: i64,
    t: &'static Text,
}

#[derive(Template)]
#[template(path = "sign_in.html")]
struct Html<'a> {
    c: &'a Content,
}

#[derive(Template)]
#[template(path = "sign_in.txt", escape = "none")]
struct Plain<'a> {
    c: &'a Content,
}

/// The subject does not have the code: phones show it while they are locked.
fn write(job: JobId, to: CodeEmail, code: &SignInCode) -> Result<EmailMessage, askama::Error> {
    let language = to.locale.as_ref();
    let language = language.map_or(Language::English, Language::of_business);
    let content = Content {
        language,
        product: PRODUCT,
        code: code.reveal(),
        minutes: CODE_TTL.as_mins(),
        t: text(language),
    };
    Ok(EmailMessage {
        job,
        to: to.to,
        sender_name: PRODUCT.to_owned(),
        subject: content.t.subject.to_owned(),
        text: Plain { c: &content }.render()?,
        html: Html { c: &content }.render()?,
        calendar: None,
    })
}

struct Text {
    subject: &'static str,
    title: &'static str,
    intro: &'static str,
    /// Around the number of minutes.
    expires: (&'static str, &'static str),
    secret: &'static str,
    reason: &'static str,
}

const fn text(language: Language) -> &'static Text {
    match language {
        Language::English => &ENGLISH,
        Language::Spanish => &SPANISH,
    }
}

static ENGLISH: Text = Text {
    subject: "Your code to sign in",
    title: "Your code to sign in",
    intro: "Write it on the page where you asked for it.",
    expires: ("It stops working", "minutes after you asked for it."),
    secret: "Do not give it to anybody. Nobody from tempro will ever ask you for it.",
    reason: "You received this email because somebody wrote this address to sign in. If it was not you, ignore it: nobody can sign in without the code.",
};

static SPANISH: Text = Text {
    subject: "Tu código para entrar",
    title: "Tu código para entrar",
    intro: "Escríbelo en la página donde lo has pedido.",
    expires: ("Deja de funcionar", "minutos después de pedirlo."),
    secret: "No se lo des a nadie. Nadie de tempro te lo pedirá nunca.",
    reason: "Recibes este correo porque alguien ha escrito esta dirección para entrar. Si no has sido tú, ignóralo: nadie puede entrar sin el código.",
};
