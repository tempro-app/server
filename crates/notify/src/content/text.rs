//! The texts, in both languages.

use tempro_core::BookingEmail;
use tempro_locale::Language;

/// What only one of the emails says.
#[derive(Debug)]
pub(super) struct Own {
    /// Followed by the name of the business.
    pub(super) subject: &'static str,
    pub(super) title: &'static str,
    pub(super) intro: &'static str,
}

#[derive(Debug)]
pub(super) struct Text {
    confirmation: Own,
    reminder: Own,
    rescheduled: Own,
    cancelled: Own,
    pub(super) service: &'static str,
    pub(super) staff: &'static str,
    pub(super) date: &'static str,
    pub(super) time: &'static str,
    pub(super) price: &'static str,
    pub(super) zone: &'static str,
    pub(super) manage: &'static str,
    pub(super) again: &'static str,
    pub(super) private: &'static str,
    pub(super) reason: &'static str,
}

impl Text {
    pub(super) const fn of(&self, email: BookingEmail) -> &Own {
        match email {
            BookingEmail::Confirmation => &self.confirmation,
            BookingEmail::Reminder => &self.reminder,
            BookingEmail::Rescheduled => &self.rescheduled,
            BookingEmail::Cancelled => &self.cancelled,
        }
    }
}

pub(super) const fn text(language: Language) -> &'static Text {
    match language {
        Language::English => &ENGLISH,
        Language::Spanish => &SPANISH,
    }
}

static ENGLISH: Text = Text {
    confirmation: Own {
        subject: "Appointment confirmed at",
        title: "You are booked",
        intro: "Your appointment is confirmed.",
    },
    reminder: Own {
        subject: "Reminder of your appointment at",
        title: "Your appointment is coming up",
        intro: "This is a reminder of your appointment.",
    },
    rescheduled: Own {
        subject: "New time for your appointment at",
        title: "Your appointment has changed",
        intro: "This is the new day and time.",
    },
    cancelled: Own {
        subject: "Appointment cancelled at",
        title: "Your appointment is cancelled",
        intro: "This appointment is cancelled. You do not need to do anything else.",
    },
    service: "Service",
    staff: "With",
    date: "Day",
    time: "Time",
    price: "Price",
    zone: "Local time of the business",
    manage: "View, change or cancel",
    again: "Book another appointment",
    private: "This link is private: whoever has it can change or cancel the appointment. Do not forward this email.",
    reason: "You received this email because this address was given when booking. If it was not you, ignore it. For any question, contact the business.",
};

static SPANISH: Text = Text {
    confirmation: Own {
        subject: "Cita confirmada en",
        title: "Cita confirmada",
        intro: "Tu cita está confirmada.",
    },
    reminder: Own {
        subject: "Recordatorio de tu cita en",
        title: "Se acerca tu cita",
        intro: "Te recordamos tu cita.",
    },
    rescheduled: Own {
        subject: "Nueva hora para tu cita en",
        title: "Tu cita ha cambiado",
        intro: "Estos son el nuevo día y la nueva hora.",
    },
    cancelled: Own {
        subject: "Cita cancelada en",
        title: "Tu cita está cancelada",
        intro: "Esta cita está cancelada. No tienes que hacer nada más.",
    },
    service: "Servicio",
    staff: "Con",
    date: "Día",
    time: "Hora",
    price: "Precio",
    zone: "Hora local del negocio",
    manage: "Ver, cambiar o cancelar",
    again: "Reservar otra cita",
    private: "Este enlace es privado: quien lo tenga puede cambiar o cancelar la cita. No reenvíes este correo.",
    reason: "Recibes este correo porque se indicó esta dirección al reservar. Si no has sido tú, ignóralo. Para cualquier duda, contacta con el negocio.",
};
