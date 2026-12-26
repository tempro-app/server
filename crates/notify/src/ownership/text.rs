//! What the emails about a transfer say, in each language.

use tempro_core::{OwnershipEmail, OwnershipNotice, PreviousOwner, TRANSFER_TTL};
use tempro_locale::Language;

/// The words of one email.
pub(super) struct Words {
    /// Also the subject.
    pub(super) title: String,
    pub(super) lines: Vec<String>,
    /// What to do if it was not them.
    pub(super) warning: Option<&'static str>,
    pub(super) reason: String,
}

pub(super) fn words(language: Language, email: OwnershipEmail, notice: &OwnershipNotice) -> Words {
    match language {
        Language::English => english(email, notice),
        Language::Spanish => spanish(email, notice),
    }
}

fn days() -> i64 {
    TRANSFER_TTL.as_hours() / 24
}

fn english(email: OwnershipEmail, notice: &OwnershipNotice) -> Words {
    let business = notice.business.as_str();
    let new = notice.parties.recipient.as_str();
    let leaves = notice.parties.previous_owner == PreviousOwner::Leaves;
    let days = days();
    match email {
        OwnershipEmail::Invitation => Words {
            title: format!("The ownership of {business} is offered to you"),
            lines: vec![
                format!("The owner of {business} wants you to be the new owner."),
                format!(
                    "To accept or decline, sign in to the panel with this address within {days} \
                     days of the offer. Nothing changes until you accept."
                ),
                if leaves {
                    "If you accept, the current owner stops being a member of the business."
                } else {
                    "If you accept, the current owner stays as an admin."
                }
                .to_owned(),
            ],
            warning: None,
            reason: format!("You received this email because you are a member of {business}."),
        },
        OwnershipEmail::OfferNotice => Words {
            title: format!("The ownership of {business} was offered"),
            lines: vec![
                format!(
                    "The ownership of {business} was offered to {new}. Nothing changes until they \
                     accept, for which they have {days} days."
                ),
                if leaves {
                    "If they accept, you stop being a member of the business."
                } else {
                    "If they accept, you stay as an admin."
                }
                .to_owned(),
            ],
            warning: Some(
                "If it was not you, sign in to the panel now, cancel the offer and sign out \
                 everywhere.",
            ),
            reason: format!("You received this email because you are the owner of {business}."),
        },
        OwnershipEmail::NewOwner => Words {
            title: format!("You are the new owner of {business}"),
            lines: vec![
                format!(
                    "You are the owner of {business} now. You manage everything about it, its \
                     admins included."
                ),
                if leaves {
                    "The previous owner is no longer a member of the business."
                } else {
                    "The previous owner stays as an admin."
                }
                .to_owned(),
            ],
            warning: None,
            reason: format!("You received this email because {business} has changed owner."),
        },
        OwnershipEmail::PreviousOwner => Words {
            title: format!("You are no longer the owner of {business}"),
            lines: vec![
                format!("The owner of {business} is {new} now."),
                if leaves {
                    "You are no longer a member of the business."
                } else {
                    "You stay as an admin."
                }
                .to_owned(),
            ],
            warning: Some("If you did not expect this, contact whoever runs this tempro server."),
            reason: format!("You received this email because {business} has changed owner."),
        },
    }
}

fn spanish(email: OwnershipEmail, notice: &OwnershipNotice) -> Words {
    let business = notice.business.as_str();
    let new = notice.parties.recipient.as_str();
    let leaves = notice.parties.previous_owner == PreviousOwner::Leaves;
    let days = days();
    match email {
        OwnershipEmail::Invitation => Words {
            title: format!("Te ofrecen la titularidad de {business}"),
            lines: vec![
                format!("La persona titular de {business} quiere que pases a serlo tú."),
                format!(
                    "Para aceptar o rechazar, entra en el panel con esta dirección en los {days} \
                     días siguientes a la oferta. Nada cambia hasta que aceptes."
                ),
                if leaves {
                    "Si aceptas, la persona titular actual deja de ser miembro del negocio."
                } else {
                    "Si aceptas, la persona titular actual se queda como administradora."
                }
                .to_owned(),
            ],
            warning: None,
            reason: format!("Recibes este correo porque eres miembro de {business}."),
        },
        OwnershipEmail::OfferNotice => Words {
            title: format!("Se ha ofrecido la titularidad de {business}"),
            lines: vec![
                format!(
                    "Se ha ofrecido la titularidad de {business} a {new}. Nada cambia hasta que \
                     acepte, y tiene {days} días para hacerlo."
                ),
                if leaves {
                    "Si acepta, dejas de ser miembro del negocio."
                } else {
                    "Si acepta, te quedas con el rol de administración."
                }
                .to_owned(),
            ],
            warning: Some(
                "Si no has sido tú, entra ahora en el panel, cancela la oferta y cierra todas las \
                 sesiones.",
            ),
            reason: format!("Recibes este correo porque {business} está a tu nombre."),
        },
        OwnershipEmail::NewOwner => Words {
            title: format!("La titularidad de {business} es tuya"),
            lines: vec![
                format!(
                    "La titularidad de {business} es tuya desde ahora. Gestionas todo el negocio, \
                     también quién lo administra."
                ),
                if leaves {
                    "La persona titular anterior ya no es miembro del negocio."
                } else {
                    "La persona titular anterior se queda como administradora."
                }
                .to_owned(),
            ],
            warning: None,
            reason: format!("Recibes este correo porque {business} ha cambiado de titular."),
        },
        OwnershipEmail::PreviousOwner => Words {
            title: format!("La titularidad de {business} ya no es tuya"),
            lines: vec![
                format!("La titularidad de {business} es ahora de {new}."),
                if leaves {
                    "Ya no eres miembro del negocio."
                } else {
                    "Te quedas con el rol de administración."
                }
                .to_owned(),
            ],
            warning: Some(
                "Si no lo esperabas, habla con quien administra este servidor de tempro.",
            ),
            reason: format!("Recibes este correo porque {business} ha cambiado de titular."),
        },
    }
}
