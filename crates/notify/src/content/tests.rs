use tempro_core::{CustomerName, EntryStatus};
use uuid::Uuid;

use super::*;
use crate::testing::{HOSTILE, Links, booking, name, settings, start};

fn token() -> ManageToken {
    ManageToken::from_random([7; 32])
}

fn written(
    email: BookingEmail,
    booking: &BookingDetails,
    business: &BusinessSettings,
) -> EmailMessage {
    let token = token();
    let draft = Draft {
        job: JobId::new(Uuid::from_u128(9)),
        email,
        to: booking.customer.email.clone().expect("email"),
        booking,
        business,
        token: email.has_manage_link().then_some(&token),
        now: start() - jiff::SignedDuration::from_hours(24),
    };
    draft.write(&Links).expect("templates")
}

fn write(email: BookingEmail, locale: &str) -> EmailMessage {
    written(email, &booking(), &settings(locale))
}

#[test]
fn a_confirmation_in_spanish_has_every_fact_and_the_link() {
    let message = write(BookingEmail::Confirmation, "es-ES");
    assert_eq!(message.job, JobId::new(Uuid::from_u128(9)));
    assert_eq!(message.to.as_str(), "ana@mail.example");
    assert_eq!(message.sender_name, "Peluquería Luna");
    assert_eq!(message.subject, "Cita confirmada en Peluquería Luna");
    let expected = format!(
        "Cita confirmada
Peluquería Luna

Tu cita está confirmada.

Servicio: Corte de pelo
Con: Marta
Día: Lunes, 4 de marzo de 2030
Hora: 10:00
Precio: 18,50\u{a0}€

Hora local del negocio (Europe/Madrid).

Ver, cambiar o cancelar:
https://book.example/b/luna/booking#{}

Este enlace es privado: quien lo tenga puede cambiar o cancelar la cita. No reenvíes este correo.

--
Recibes este correo porque se indicó esta dirección al reservar. Si no has sido tú, ignóralo. Para cualquier duda, contacta con el negocio.",
        token().reveal()
    );
    assert_eq!(message.text.trim_end(), expected);
}

#[test]
fn a_cancellation_in_english_leads_to_a_new_booking() {
    let mut booking = booking();
    booking.appointment.status = EntryStatus::Cancelled;
    booking.staff_name = None;
    let message = written(BookingEmail::Cancelled, &booking, &settings("en-GB"));
    assert_eq!(message.subject, "Appointment cancelled at Peluquería Luna");
    let expected = "Your appointment is cancelled
Peluquería Luna

This appointment is cancelled. You do not need to do anything else.

Service: Corte de pelo
Day: Monday, 4 March 2030
Time: 10:00
Price: €18.50

Local time of the business (Europe/Madrid).

Book another appointment:
https://book.example/b/luna

--
You received this email because this address was given when booking. If it was not you, ignore it. For any question, contact the business.";
    assert_eq!(message.text.trim_end(), expected);
    assert_eq!(message.calendar, None);
}

#[test]
fn both_bodies_say_the_same_in_every_email() {
    for locale in ["es-MX", "en-US"] {
        let mut titles = Vec::new();
        for email in BookingEmail::ALL {
            let message = write(email, locale);
            let language = &locale[..2];
            assert!(
                message
                    .html
                    .contains(&format!("<html lang=\"{language}\">"))
            );
            for line in message.text.lines().filter(|line| line.len() > 2) {
                let value = line.split_once(": ").map_or(line, |(_, value)| value);
                let value = value.trim_end_matches(':');
                assert!(message.html.contains(value), "{email:?} {locale}: {value}");
            }
            titles.push(message.text.lines().next().expect("title").to_owned());
            titles.push(message.subject);
        }
        titles.sort_unstable();
        titles.dedup();
        assert_eq!(titles.len(), 8, "every email is recognisable: {titles:?}");
    }
}

#[test]
fn only_news_about_the_times_carries_a_calendar_file() {
    for email in BookingEmail::ALL {
        let message = write(email, "es");
        assert_eq!(
            message.calendar.is_some(),
            email.has_calendar(),
            "{email:?}"
        );
        if let Some(calendar) = message.calendar {
            assert!(calendar.contains("SUMMARY:Corte de pelo · Peluquería Luna\r\n"));
            assert!(!calendar.contains(&token().reveal()));
            assert!(!calendar.contains("booking#"));
        }
    }
}

#[test]
fn nothing_of_the_customer_is_repeated() {
    let mut booking = booking();
    let advert = "Win money at evil.example";
    booking.customer.name = CustomerName::new(advert).expect("name");
    for email in BookingEmail::ALL {
        let message = written(email, &booking, &settings("en"));
        let calendar = message.calendar.unwrap_or_default();
        for part in [message.subject, message.text, message.html, calendar] {
            for private in [advert, "evil", "600111222", "ana@mail.example"] {
                assert!(!part.contains(private), "{email:?}: {private}");
            }
        }
    }
}

#[test]
fn names_are_text_in_html_and_nothing_is_loaded_from_elsewhere() {
    let mut booking = booking();
    booking.service.name = name(HOSTILE);
    booking.staff_name = Some(name(HOSTILE));
    let mut business = settings("es");
    business.name = name(HOSTILE);
    for email in BookingEmail::ALL {
        let html = written(email, &booking, &business).html;
        assert_eq!(html.matches("alert(1)").count(), 3, "all three are shown");
        assert_eq!(html.matches("{{ 7*7 }}").count(), 3, "as they are");
        for active in [
            "<script", "<img", "<link", "<iframe", "src=", "url(", "@import", "onerror",
        ] {
            assert!(!html.contains(active), "{email:?}: {active}");
        }
        assert_eq!(html.matches("http").count(), 1, "the only address is ours");
        assert_eq!(html.matches("<a ").count(), 1);
    }
}
