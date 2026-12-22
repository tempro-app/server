//! The languages of the booking pages. Texts of the templates are here; those
//! the script shows are in `text/*.json`, part of the data of the page.

use axum::http::HeaderMap;
use axum::http::header::ACCEPT_LANGUAGE;
use tempro_core::Locale;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Language {
    English,
    Spanish,
}

impl Language {
    /// Spanish for every Spanish locale, English for the others.
    pub(super) fn of_business(locale: &Locale) -> Self {
        Self::of_tag(locale.as_str()).unwrap_or(Self::English)
    }

    /// The preferred one of the two in `Accept-Language`, English otherwise.
    pub(super) fn of_visitor(headers: &HeaderMap) -> Self {
        let accepted = headers.get(ACCEPT_LANGUAGE).and_then(|v| v.to_str().ok());
        let mut best = (0.0, Self::English);
        for entry in accepted.unwrap_or_default().split(',') {
            let (tag, parameter) = entry.split_once(';').unwrap_or((entry, ""));
            let quality = parameter.trim().strip_prefix("q=");
            let quality = quality.map_or(1.0, |q| q.parse::<f32>().unwrap_or(0.0));
            if let Some(language) = Self::of_tag(tag.trim())
                && quality > best.0
            {
                best = (quality, language);
            }
        }
        best.1
    }

    fn of_tag(tag: &str) -> Option<Self> {
        match tag.split('-').next()?.to_ascii_lowercase().as_str() {
            "es" => Some(Self::Spanish),
            "en" => Some(Self::English),
            _ => None,
        }
    }

    pub(super) const fn tag(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Spanish => "es",
        }
    }

    pub(super) const fn text(self) -> &'static Text {
        match self {
            Self::English => &ENGLISH,
            Self::Spanish => &SPANISH,
        }
    }

    /// The texts of the script, a JSON object.
    pub(super) const fn script_text(self) -> &'static str {
        match self {
            Self::English => include_str!("../../text/en.json"),
            Self::Spanish => include_str!("../../text/es.json"),
        }
    }
}

/// Texts of the templates.
#[derive(Debug)]
pub(super) struct Text {
    pub(super) book_title: &'static str,
    pub(super) book_kicker: &'static str,
    pub(super) with: &'static str,
    pub(super) no_script: &'static str,
    pub(super) no_services: &'static str,
    pub(super) upcoming: &'static str,
    pub(super) back: &'static str,
    pub(super) service: &'static str,
    pub(super) staff: &'static str,
    pub(super) time: &'static str,
    pub(super) day: &'static str,
    pub(super) earlier: &'static str,
    pub(super) later: &'static str,
    pub(super) details: &'static str,
    pub(super) name: &'static str,
    pub(super) phone: &'static str,
    pub(super) email: &'static str,
    pub(super) privacy: &'static str,
    pub(super) forget: &'static str,
    pub(super) forget_hint: &'static str,
    pub(super) verification: &'static str,
    pub(super) summary: &'static str,
    pub(super) next: &'static str,
    pub(super) confirm: &'static str,
    pub(super) booked: &'static str,
    pub(super) no_link: &'static str,
    pub(super) keep_link: &'static str,
    pub(super) calendar: &'static str,
    pub(super) share: &'static str,
    pub(super) view: &'static str,
    pub(super) again: &'static str,
    pub(super) manage_title: &'static str,
    pub(super) manage_kicker: &'static str,
    pub(super) manage_description: &'static str,
    pub(super) manage_no_script: &'static str,
    pub(super) loading: &'static str,
    pub(super) move_it: &'static str,
    pub(super) cancel_it: &'static str,
    pub(super) cancel_title: &'static str,
    pub(super) cancel_hint: &'static str,
    pub(super) cancel_yes: &'static str,
    pub(super) cancel_no: &'static str,
    pub(super) move_title: &'static str,
    pub(super) move_confirm: &'static str,
    pub(super) book_new: &'static str,
    pub(super) retry: &'static str,
    pub(super) missing_title: &'static str,
    pub(super) missing_hint: &'static str,
    pub(super) busy_title: &'static str,
    pub(super) busy_hint: &'static str,
    pub(super) failed_title: &'static str,
    pub(super) failed_hint: &'static str,
}

static ENGLISH: Text = Text {
    book_title: "Book an appointment at",
    book_kicker: "Book online",
    with: "With",
    no_script: "Booking online needs JavaScript. Turn it on in your browser, or contact the business.",
    no_services: "This business does not take bookings online at the moment.",
    upcoming: "Your next appointment",
    back: "Back",
    service: "Choose a service",
    staff: "Who would you like?",
    time: "Choose a day and time",
    day: "Day",
    earlier: "Earlier dates",
    later: "Later dates",
    details: "Your details",
    name: "Name",
    phone: "Phone",
    email: "Email (optional)",
    privacy: "Your details go to the business to manage your appointment. This device also remembers them for next time.",
    forget: "Forget my details on this device",
    forget_hint: "This also removes the links to your bookings from this device. The bookings stay.",
    verification: "Security check",
    summary: "Your appointment",
    next: "Continue",
    confirm: "Confirm booking",
    booked: "You are booked",
    no_link: "This booking was already made, and its private link can only be shown once. To change or cancel it, contact the business.",
    keep_link: "Keep the link: it is the only way to change or cancel the booking online.",
    calendar: "Add to calendar",
    share: "Save the link of my booking",
    view: "View or change the booking",
    again: "Book another appointment",
    manage_title: "Your appointment at",
    manage_kicker: "Your appointment",
    manage_description: "View, move or cancel your appointment.",
    manage_no_script: "Managing your appointment needs JavaScript. Turn it on in your browser, or contact the business.",
    loading: "Loading…",
    move_it: "Change day or time",
    cancel_it: "Cancel appointment",
    cancel_title: "Cancel this appointment?",
    cancel_hint: "The time becomes free for someone else. This cannot be undone.",
    cancel_yes: "Yes, cancel it",
    cancel_no: "No, keep it",
    move_title: "Choose the new day and time",
    move_confirm: "Move appointment",
    book_new: "Book an appointment",
    retry: "Try again",
    missing_title: "Page not found",
    missing_hint: "Check the link or ask the business for it again.",
    busy_title: "Too many visits",
    busy_hint: "Wait a moment and try again.",
    failed_title: "Something went wrong",
    failed_hint: "It is not you. Try again in a few minutes.",
};

static SPANISH: Text = Text {
    book_title: "Reserva cita en",
    book_kicker: "Reserva online",
    with: "Con",
    no_script: "Para reservar online hace falta JavaScript. Actívalo en tu navegador o contacta con el negocio.",
    no_services: "Este negocio no admite reservas online en este momento.",
    upcoming: "Tu próxima cita",
    back: "Atrás",
    service: "Elige un servicio",
    staff: "¿Con quién?",
    time: "Elige día y hora",
    day: "Día",
    earlier: "Fechas anteriores",
    later: "Fechas posteriores",
    details: "Tus datos",
    name: "Nombre",
    phone: "Teléfono",
    email: "Correo electrónico (opcional)",
    privacy: "Tus datos se envían al negocio para gestionar tu cita. Este dispositivo también los recuerda para la próxima vez.",
    forget: "Olvidar mis datos en este dispositivo",
    forget_hint: "También se borran de este dispositivo los enlaces a tus citas. Las citas se mantienen.",
    verification: "Comprobación de seguridad",
    summary: "Tu cita",
    next: "Continuar",
    confirm: "Confirmar reserva",
    booked: "Cita confirmada",
    no_link: "Esta cita ya estaba hecha y su enlace privado solo se muestra una vez. Para cambiarla o cancelarla, contacta con el negocio.",
    keep_link: "Guarda el enlace: es la única forma de cambiar o cancelar la cita online.",
    calendar: "Añadir al calendario",
    share: "Guardar el enlace de mi cita",
    view: "Ver o cambiar la cita",
    again: "Reservar otra cita",
    manage_title: "Tu cita en",
    manage_kicker: "Tu cita",
    manage_description: "Consulta, cambia o cancela tu cita.",
    manage_no_script: "Para gestionar tu cita hace falta JavaScript. Actívalo en tu navegador o contacta con el negocio.",
    loading: "Cargando…",
    move_it: "Cambiar día u hora",
    cancel_it: "Cancelar cita",
    cancel_title: "¿Cancelar esta cita?",
    cancel_hint: "La hora quedará libre para otra persona. No se puede deshacer.",
    cancel_yes: "Sí, cancelar",
    cancel_no: "No, mantenerla",
    move_title: "Elige el nuevo día y hora",
    move_confirm: "Cambiar cita",
    book_new: "Reservar una cita",
    retry: "Volver a intentarlo",
    missing_title: "Página no encontrada",
    missing_hint: "Revisa el enlace o pídeselo de nuevo al negocio.",
    busy_title: "Demasiadas visitas",
    busy_hint: "Espera un momento y vuelve a intentarlo.",
    failed_title: "Algo ha fallado",
    failed_hint: "No es cosa tuya. Vuelve a intentarlo en unos minutos.",
};

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    /// Every path to a text and the placeholders in it.
    fn shape(value: &Value, at: &str, found: &mut Vec<String>) {
        match value {
            Value::Object(fields) => {
                for (name, value) in fields {
                    shape(value, &format!("{at}.{name}"), found);
                }
            }
            Value::String(text) => {
                assert!(!text.trim().is_empty(), "{at}");
                let mut names: Vec<_> = text
                    .split('{')
                    .skip(1)
                    .filter_map(|rest| rest.split('}').next())
                    .collect();
                names.sort_unstable();
                found.push(format!("{at} {names:?}"));
            }
            _ => found.push(at.to_owned()),
        }
    }

    #[test]
    fn both_languages_have_the_same_texts() {
        let [english, spanish] = [Language::English, Language::Spanish].map(|language| {
            let value: Value = serde_json::from_str(language.script_text()).expect("JSON");
            let mut found = Vec::new();
            shape(&value, "", &mut found);
            found
        });
        assert!(english.len() > 30);
        assert_eq!(english, spanish);
    }
}
