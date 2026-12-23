//! Dates and times of day.

use jiff::civil::{Date, Time};

use crate::Language;

/// Where people who write in Spanish use a clock of twelve hours.
const SPANISH_TWELVE_HOURS: [&str; 20] = [
    "AR", "BO", "CL", "CO", "CR", "CU", "DO", "EC", "GT", "HN", "MX", "NI", "PA", "PE", "PR", "PY",
    "SV", "US", "UY", "VE",
];

/// Where English is written with the day before the month and a clock of
/// twenty-four hours.
const ENGLISH_DAY_FIRST: [&str; 29] = [
    "AD", "AT", "BE", "CH", "CZ", "DE", "DK", "EE", "ES", "FI", "FR", "GB", "HU", "IE", "IL", "IT",
    "LT", "LU", "LV", "MT", "NL", "NO", "PL", "PT", "RO", "SE", "SI", "SK", "ZA",
];

/// The same with a clock of twelve hours.
const ENGLISH_DAY_FIRST_TWELVE_HOURS: [&str; 4] = ["AU", "CY", "IN", "NZ"];

/// A date with its day of the week: `Monday, 4 March 2030`.
#[must_use]
pub fn date(date: Date, language: Language, region: Option<&str>) -> String {
    let (day, year) = (date.day(), date.year());
    let weekday = usize::from(date.weekday().to_monday_zero_offset().unsigned_abs());
    let month = usize::from(date.month().unsigned_abs()) - 1;
    match language {
        Language::Spanish => {
            let (weekday, month) = (SPANISH_DAYS[weekday], SPANISH_MONTHS[month]);
            format!("{weekday}, {day} de {month} de {year}")
        }
        Language::English => {
            let (weekday, month) = (ENGLISH_DAYS[weekday], ENGLISH_MONTHS[month]);
            let region = region.unwrap_or_default();
            if ENGLISH_DAY_FIRST.contains(&region)
                || ENGLISH_DAY_FIRST_TWELVE_HOURS.contains(&region)
            {
                format!("{weekday}, {day} {month} {year}")
            } else {
                format!("{weekday}, {month} {day}, {year}")
            }
        }
    }
}

/// A time of day: `15:05`, or `3:05 PM` where clocks have twelve hours.
#[must_use]
pub fn time(time: Time, language: Language, region: Option<&str>) -> String {
    let region = region.unwrap_or_default();
    let halves = match language {
        Language::Spanish if SPANISH_TWELVE_HOURS.contains(&region) => ["a.\u{a0}m.", "p.\u{a0}m."],
        Language::Spanish => return format!("{}:{:02}", time.hour(), time.minute()),
        Language::English if ENGLISH_DAY_FIRST.contains(&region) => {
            return format!("{}:{:02}", time.hour(), time.minute());
        }
        Language::English if ENGLISH_DAY_FIRST_TWELVE_HOURS.contains(&region) => ["am", "pm"],
        Language::English => ["AM", "PM"],
    };
    let half = halves[usize::from(time.hour() >= 12)];
    let hour = match time.hour() % 12 {
        0 => 12,
        hour => hour,
    };
    format!("{hour}:{:02}\u{a0}{half}", time.minute())
}

const SPANISH_DAYS: [&str; 7] = [
    "Lunes",
    "Martes",
    "Miércoles",
    "Jueves",
    "Viernes",
    "Sábado",
    "Domingo",
];
const ENGLISH_DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
const SPANISH_MONTHS: [&str; 12] = [
    "enero",
    "febrero",
    "marzo",
    "abril",
    "mayo",
    "junio",
    "julio",
    "agosto",
    "septiembre",
    "octubre",
    "noviembre",
    "diciembre",
];
const ENGLISH_MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Expected values from `Intl.DateTimeFormat` (Node 24), with the plain
    /// space it writes inside `p. m.` and a capital at the start.
    #[test]
    fn dates_and_times_are_written_like_intl_does() {
        use Language::{English, Spanish};
        for (language, regions, day, times) in [
            (
                Spanish,
                &["", "ES", "FR"][..],
                "Lunes, 4 de marzo de 2030",
                ["9:05", "15:05", "0:05", "12:00"],
            ),
            (
                Spanish,
                &["AR", "CO", "MX", "US"],
                "Lunes, 4 de marzo de 2030",
                ["9:05 a. m.", "3:05 p. m.", "12:05 a. m.", "12:00 p. m."],
            ),
            (
                English,
                &["", "US", "MX"],
                "Monday, March 4, 2030",
                ["9:05 AM", "3:05 PM", "12:05 AM", "12:00 PM"],
            ),
            (
                English,
                &["GB", "ES", "DE"],
                "Monday, 4 March 2030",
                ["9:05", "15:05", "0:05", "12:00"],
            ),
            (
                English,
                &["IN", "NZ"],
                "Monday, 4 March 2030",
                ["9:05 am", "3:05 pm", "12:05 am", "12:00 pm"],
            ),
        ] {
            for region in regions {
                let region = Some(*region).filter(|region| !region.is_empty());
                let on = Date::constant(2030, 3, 4);
                assert_eq!(date(on, language, region), day, "{region:?}");
                let clock = [(9, 5), (15, 5), (0, 5), (12, 0)];
                let written = clock.map(|(hour, minute)| {
                    let at = Time::constant(hour, minute, 0, 0);
                    time(at, language, region).replace('\u{a0}', " ")
                });
                assert_eq!(written, times, "{language:?} {region:?}");
            }
        }
    }

    #[test]
    fn every_day_and_month_has_its_name() {
        let spanish: Vec<String> = (1..=12)
            .map(|n| date(Date::constant(2030, n, 5 + n), Language::Spanish, None))
            .collect();
        for (n, name) in [
            (0, "Domingo, 6 de enero"),
            (1, "Jueves, 7 de febrero"),
            (2, "Viernes, 8 de marzo"),
            (3, "Martes, 9 de abril"),
            (4, "Viernes, 10 de mayo"),
            (5, "Martes, 11 de junio"),
            (6, "Viernes, 12 de julio"),
            (7, "Martes, 13 de agosto"),
            (8, "Sábado, 14 de septiembre"),
            (9, "Martes, 15 de octubre"),
            (10, "Sábado, 16 de noviembre"),
            (11, "Martes, 17 de diciembre"),
        ] {
            assert_eq!(spanish[n], format!("{name} de 2030"));
        }
        let week: Vec<String> = (6..=12)
            .map(|day| date(Date::constant(2030, 5, day), Language::Spanish, None))
            .map(|date| date.split(',').next().unwrap_or_default().to_owned())
            .collect();
        let names = [
            "Lunes",
            "Martes",
            "Miércoles",
            "Jueves",
            "Viernes",
            "Sábado",
            "Domingo",
        ];
        assert_eq!(week, names);
    }
}
