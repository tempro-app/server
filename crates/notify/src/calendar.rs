//! A calendar file with one appointment (RFC 5545).

use jiff::Timestamp;
use tempro_core::BookingDetails;

/// The most bytes of a line, without its end.
const LINE: usize = 75;

/// The appointment of a booking, without the token that manages it: calendars
/// are shared and synchronised.
///
/// The identifier is the one the booking page uses, and each file has a higher
/// sequence than those before it, so opening a newer one moves the event
/// instead of adding another.
pub(crate) fn calendar_file(booking: &BookingDetails, business: &str, now: Timestamp) -> String {
    let service = booking.service.name.as_str();
    let appointment = &booking.appointment.appointment;
    let staff = booking
        .staff_name
        .as_ref()
        .map(tempro_core::DisplayName::as_str);
    let details = staff.map_or(service.to_owned(), |staff| format!("{service} · {staff}"));
    let mut file = String::new();
    for (name, value) in [
        ("BEGIN", "VCALENDAR".to_owned()),
        ("VERSION", "2.0".to_owned()),
        ("PRODID", "-//tempro//booking//EN".to_owned()),
        ("BEGIN", "VEVENT".to_owned()),
        (
            "UID",
            format!("{}@tempro", booking.appointment.booking.as_uuid()),
        ),
        ("SEQUENCE", sequence(now).to_string()),
        ("DTSTAMP", utc(now)),
        ("DTSTART", utc(appointment.start())),
        ("DTEND", utc(appointment.service_range().end())),
        ("SUMMARY", escaped(&format!("{service} · {business}"))),
        ("DESCRIPTION", escaped(&details)),
        ("END", "VEVENT".to_owned()),
        ("END", "VCALENDAR".to_owned()),
    ] {
        line(&mut file, name, &value);
    }
    file
}

/// Seconds since 2025, when there were no bookings yet. Changes of a booking
/// are not counted anywhere, and a file is always about the last one.
fn sequence(now: Timestamp) -> i32 {
    const START: i64 = 1_735_689_600;
    i32::try_from((now.as_second() - START).max(0)).unwrap_or(i32::MAX)
}

fn utc(instant: Timestamp) -> String {
    instant.strftime("%Y%m%dT%H%M%SZ").to_string()
}

/// Names have no line breaks ([`tempro_core::DisplayName`]).
fn escaped(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | ';' | ',') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// Adds a line, folded between characters: what follows a line break and a
/// space continues it.
fn line(file: &mut String, name: &str, value: &str) {
    let mut length = 0;
    for c in name.chars().chain([':']).chain(value.chars()) {
        if length + c.len_utf8() > LINE {
            file.push_str("\r\n ");
            length = 1;
        }
        file.push(c);
        length += c.len_utf8();
    }
    file.push_str("\r\n");
}

#[cfg(test)]
mod tests {
    use jiff::SignedDuration;

    use super::*;
    use crate::testing::{HOSTILE, booking, name, start};

    fn now() -> Timestamp {
        start() - SignedDuration::from_hours(48)
    }

    #[test]
    fn it_has_one_event_in_utc() {
        let file = calendar_file(&booking(), "Peluquería Luna", now());
        let expected = [
            "BEGIN:VCALENDAR",
            "VERSION:2.0",
            "PRODID:-//tempro//booking//EN",
            "BEGIN:VEVENT",
            "UID:00000000-0000-0000-0000-000000000002@tempro",
            "SEQUENCE:162982800",
            "DTSTAMP:20300302T090000Z",
            "DTSTART:20300304T090000Z",
            "DTEND:20300304T093000Z",
            "SUMMARY:Corte de pelo · Peluquería Luna",
            "DESCRIPTION:Corte de pelo · Marta",
            "END:VEVENT",
            "END:VCALENDAR",
            "",
        ];
        assert_eq!(file.split("\r\n").collect::<Vec<_>>(), expected);
        assert_eq!(file.matches('\n').count(), file.matches("\r\n").count());
    }

    #[test]
    fn without_a_professional_only_the_service_is_described() {
        let mut booking = booking();
        booking.staff_name = None;
        let file = calendar_file(&booking, "Luna", now());
        assert!(file.contains("\r\nDESCRIPTION:Corte de pelo\r\n"), "{file}");
    }

    #[test]
    fn a_later_file_replaces_an_earlier_one() {
        let sequence = |now: Timestamp| {
            let file = calendar_file(&booking(), "Luna", now);
            let line = file.lines().find_map(|l| l.strip_prefix("SEQUENCE:"));
            line.expect("sequence").parse::<i32>().expect("an integer")
        };
        let first = sequence("2026-12-23T00:00:00Z".parse().expect("timestamp"));
        assert!(first > 0, "the file of the page has none, which means zero");
        assert!(sequence(now() + SignedDuration::from_secs(1)) > sequence(now()));
        // The limits hold: RFC 5545 allows no more than an `i32`.
        assert_eq!(sequence(Timestamp::MIN), 0);
        assert_eq!(sequence(Timestamp::MAX), i32::MAX);
    }

    #[test]
    fn names_cannot_add_lines_and_long_lines_are_folded() {
        let mut booking = booking();
        booking.service.name = name(HOSTILE);
        let long = "ñ€😀".repeat(30);
        let file = calendar_file(&booking, &long, now());
        assert_eq!(file.lines().filter(|l| l.starts_with("END:")).count(), 2);
        for line in file.split("\r\n") {
            assert!(line.len() <= LINE, "{} bytes", line.len());
        }
        let unfolded = file.replace("\r\n ", "");
        let escaped = HOSTILE
            .replace('\\', "\\\\")
            .replace(';', "\\;")
            .replace(',', "\\,");
        let summary = format!("\r\nSUMMARY:{escaped} · {long}\r\n");
        assert!(unfolded.contains(&summary), "{unfolded}");
    }

    #[test]
    fn a_line_of_the_longest_length_is_not_folded() {
        let folded = |text: &str| {
            let mut file = String::new();
            line(&mut file, "X", text);
            file
        };
        let fits = "a".repeat(LINE - 2);
        assert_eq!(folded(&fits), format!("X:{fits}\r\n"));
        assert_eq!(folded(&format!("{fits}b")), format!("X:{fits}\r\n b\r\n"));
        let twice = "a".repeat(LINE - 2 + LINE - 1);
        let (first, second) = twice.split_at(LINE - 2);
        assert_eq!(folded(&twice), format!("X:{first}\r\n {second}\r\n"));
    }
}
