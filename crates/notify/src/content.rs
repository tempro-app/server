//! What the emails say.

mod text;

#[cfg(test)]
mod tests;

use askama::Template;
use jiff::Timestamp;
use tempro_core::{
    BookingDetails, BookingEmail, BookingLinks, BusinessSettings, EmailAddress, EmailMessage,
    JobId, ManageToken,
};
use tempro_locale::{Language, date, price, region, time};

use self::text::{Own, Text, text};
use crate::calendar::calendar_file;

/// What both bodies show. The name of the customer is not here on purpose:
/// whoever books types it, and the address too, so it would let anybody send
/// a text of their own to somebody else.
struct Content {
    language: Language,
    t: &'static Text,
    own: &'static Own,
    business: String,
    service: String,
    staff: Option<String>,
    date: String,
    time: String,
    zone: String,
    price: String,
    link: String,
    action: &'static str,
    /// Whether the link gives access to the booking.
    private: bool,
}

#[derive(Template)]
#[template(path = "email.html")]
struct Html<'a> {
    c: &'a Content,
}

#[derive(Template)]
#[template(path = "email.txt", escape = "none")]
struct Plain<'a> {
    c: &'a Content,
}

/// What an email is written from.
pub(crate) struct Draft<'a> {
    pub(crate) job: JobId,
    pub(crate) email: BookingEmail,
    pub(crate) to: EmailAddress,
    pub(crate) booking: &'a BookingDetails,
    pub(crate) business: &'a BusinessSettings,
    /// The token of the link, for the emails that have one.
    pub(crate) token: Option<&'a ManageToken>,
    pub(crate) now: Timestamp,
}

impl Draft<'_> {
    /// Writes the email.
    ///
    /// # Errors
    /// None in practice: the templates are checked when they are compiled.
    pub(crate) fn write(self, links: &dyn BookingLinks) -> Result<EmailMessage, askama::Error> {
        let content = self.content(links);
        let calendar = self
            .email
            .has_calendar()
            .then(|| calendar_file(self.booking, &content.business, self.now));
        Ok(EmailMessage {
            job: self.job,
            subject: format!("{} {}", content.own.subject, content.business),
            text: Plain { c: &content }.render()?,
            html: Html { c: &content }.render()?,
            calendar,
            to: self.to,
            sender_name: content.business,
        })
    }

    fn content(&self, links: &dyn BookingLinks) -> Content {
        let (booking, business) = (self.booking, self.business);
        let language = Language::of_business(&business.locale);
        let region = region(&business.locale);
        let region = region.as_deref();
        let zone = &business.time_zone;
        let start = booking.appointment.appointment.start();
        let start = zone.zone().to_datetime(start);
        let t = text(language);
        let (action, link) = match self.token {
            Some(token) => (t.manage, links.manage_page(&business.slug, token)),
            None => (t.again, links.booking_page(&business.slug)),
        };
        Content {
            language,
            t,
            own: t.of(self.email),
            business: business.name.as_str().to_owned(),
            service: booking.service.name.as_str().to_owned(),
            staff: booking.staff_name.as_ref().map(|n| n.as_str().to_owned()),
            date: date(start.date(), language, region),
            time: time(start.time(), language, region),
            zone: zone.name().replace('_', " "),
            price: price(&booking.service.price, language, region),
            link,
            action,
            private: self.token.is_some(),
        }
    }
}
