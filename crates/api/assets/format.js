// Pure functions: dates, prices, phone numbers and calendar files.

const NO_DECIMALS = /^(BIF|CLP|DJF|GNF|ISK|JPY|KMF|KRW|PYG|RWF|UGX|UYI|VND|VUV|XAF|XOF|XPF)$/;
const THREE_DECIMALS = /^(BHD|IQD|JOD|KWD|LYD|OMR|TND)$/;
const DAY_MS = 86_400_000;

/** @param {string} text */
const capital = (text) => text.charAt(0).toUpperCase() + text.slice(1);

/**
 * Everything is written in the time zone of the business, wherever the device
 * is. Dates are `YYYY-MM-DD`, instants RFC 3339.
 * @param {string} locale
 * @param {string} timeZone
 */
export function createFormat(locale, timeZone) {
  /** @param {Intl.DateTimeFormatOptions} options */
  const inZone = (options) => new Intl.DateTimeFormat(locale, { timeZone, ...options });
  /** @param {Intl.DateTimeFormatOptions} options */
  const civil = (options) => new Intl.DateTimeFormat(locale, { timeZone: 'UTC', ...options });
  /** @type {Intl.DateTimeFormatOptions} */
  const long = { weekday: 'long', day: 'numeric', month: 'long' };
  const time = inZone({ hour: 'numeric', minute: '2-digit' });
  const date = inZone(long);
  const civilLong = civil(long);
  const weekday = civil({ weekday: 'short' });
  const range = civil({ day: 'numeric', month: 'long' });
  /** @param {string} day */
  const noon = (day) => new Date(`${day}T12:00:00Z`);

  return {
    /** @param {string} instant */
    time: (instant) => time.format(new Date(instant)),
    /** "Thursday 4 January, 10:30" @param {string} instant */
    moment: (instant) =>
      `${capital(date.format(new Date(instant)))}, ${time.format(new Date(instant))}`,
    /** @param {string} day */
    day: (day) => capital(civilLong.format(noon(day))),
    /** @param {string} day */
    weekday: (day) => weekday.format(noon(day)),
    /** @param {string} from @param {string} to */
    range: (from, to) => range.formatRange(noon(from), noon(to)),
    /** Today at the business. @param {Date} now */
    today: (now) => {
      const parts = new Intl.DateTimeFormat('en', {
        timeZone,
        calendar: 'iso8601',
        numberingSystem: 'latn',
        year: 'numeric',
        month: '2-digit',
        day: '2-digit',
      }).formatToParts(now);
      /** @param {string} type */
      const part = (type) => parts.find((p) => p.type === type)?.value ?? '';
      return `${part('year')}-${part('month')}-${part('day')}`;
    },
    /** Whether a clock on this device shows another time. @param {Date} now */
    differsFrom: (/** @type {string | undefined} */ device, now = new Date()) => {
      /** @param {string | undefined} zone @param {number} at */
      const wall = (zone, at) =>
        new Intl.DateTimeFormat('en', { timeZone: zone, dateStyle: 'short', timeStyle: 'short' })
          .format(at);
      return [0, 180].some((days) => {
        const at = now.getTime() + days * DAY_MS;
        return wall(device, at) !== wall(timeZone, at);
      });
    },
    /** @param {{ amount_minor: number, currency: string }} price */
    money: ({ amount_minor, currency }) => {
      // Not what Intl says: it hides the decimals of some currencies.
      const digits = NO_DECIMALS.test(currency) ? 0 : THREE_DECIMALS.test(currency) ? 3 : 2;
      return new Intl.NumberFormat(locale, {
        style: 'currency',
        currency,
        minimumFractionDigits: digits,
        maximumFractionDigits: digits,
      }).format(amount_minor / 10 ** digits);
    },
  };
}

/** @typedef {ReturnType<typeof createFormat>} Format */

/** @param {number} minutes */
export function duration(minutes) {
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return [hours && `${hours} h`, rest && `${rest} min`].filter(Boolean).join(' ');
}

/** @param {string} day @param {number} count */
export const addDays = (day, count) =>
  new Date(Date.parse(`${day}T12:00:00Z`) + count * DAY_MS).toISOString().slice(0, 10);

/**
 * The international form of what the customer typed, or `null` when it cannot
 * be one. A number without a country code gets `callingCode`.
 * @param {string} typed
 * @param {string | null} callingCode
 * @param {boolean} dropsZero whether local numbers start with a zero that is
 *   not dialled after the country code
 */
export function phoneNumber(typed, callingCode, dropsZero) {
  let digits = typed.replace(/[\s().\-/\u2010-\u2015]/g, '').replace(/^00/, '+');
  if (!digits.startsWith('+')) {
    if (!callingCode) return null;
    // In North America the code is also what is dialled before the number.
    if (callingCode === '1') digits = digits.replace(/^1(?=\d{10}$)/, '');
    digits = `+${callingCode}${digits}`;
  }
  // Also in "+44 (0)20 ...": the zero is only for calls inside the country.
  if (dropsZero) digits = digits.replace(`+${callingCode}0`, `+${callingCode}`);
  return /^\+[1-9]\d{7,14}$/.test(digits) ? digits : null;
}

/** @param {string} email */
export const isEmail = (email) =>
  email.length <= 254 && /^[^\s@]{1,64}@[^\s@.]+(\.[^\s@.]+)+$/.test(email);

/** @param {string} text */
const escapeIcs = (text) => text.replace(/[\\;,]/g, '\\$&').replace(/\r\n|\r|\n/g, '\\n');

/**
 * Lines of at most 75 bytes, never cut inside a character (RFC 5545, 3.1).
 * @param {string} line
 */
function fold(line) {
  const encoder = new TextEncoder();
  let [folded, bytes] = ['', 0];
  for (const char of line) {
    const size = encoder.encode(char).length;
    if (bytes + size > 75) {
      folded += '\r\n ';
      bytes = 1;
    }
    folded += char;
    bytes += size;
  }
  return folded;
}

/**
 * A calendar file with one appointment.
 * @param {{ id: string, start: string, end: string, title: string, details: string }} event
 * @param {Date} now
 */
export function calendarFile({ id, start, end, title, details }, now) {
  /** @param {string | Date} instant */
  const utc = (instant) => new Date(instant).toISOString().replace(/[-:]|\.\d+/g, '');
  const lines = [
    'BEGIN:VCALENDAR',
    'VERSION:2.0',
    'PRODID:-//tempro//booking//EN',
    'BEGIN:VEVENT',
    `UID:${id}@tempro`,
    `DTSTAMP:${utc(now)}`,
    `DTSTART:${utc(start)}`,
    `DTEND:${utc(end)}`,
    `SUMMARY:${escapeIcs(title)}`,
    `DESCRIPTION:${escapeIcs(details)}`,
    'END:VEVENT',
    'END:VCALENDAR',
  ];
  return lines.map((line) => `${fold(line)}\r\n`).join('');
}
