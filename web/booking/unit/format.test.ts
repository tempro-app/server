import { describe, expect, test } from 'vitest';

import {
  addDays,
  calendarFile,
  createFormat,
  duration,
  isEmail,
  phoneNumber,
} from '../../../crates/api/assets/format.js';

const plain = (text: string) => text.replace(/[\u00a0\u202f\u2009]/g, ' ');

describe('phone numbers', () => {
  test.each([
    // Typed, calling code, drops the zero, expected.
    ['600 111 222', '34', false, '+34600111222'],
    ['600-11.12/22', '34', false, '+34600111222'],
    ['0034 600111222', '34', false, '+34600111222'],
    ['+34 600 111 222', '34', false, '+34600111222'],
    ['+44 7700 900123', '34', false, '+447700900123'],
    ['07700 900123', '44', true, '+447700900123'],
    ['+44 (0)7700 900123', '44', true, '+447700900123'],
    ['06 1234 5678', '39', false, '+390612345678'],
    ['(415) 555-0123', '1', false, '+14155550123'],
    ['1 415 555 0123', '1', false, '+14155550123'],
    ['1-415-555-0123', '1', false, '+14155550123'],
    ['+1 415 555 0123', '1', false, '+14155550123'],
    ['+34600111222', null, false, '+34600111222'],
    ['0044 7700900123', null, false, '+447700900123'],
    // Nobody can guess the country.
    ['600111222', null, false, null],
    ['', '34', false, null],
    ['12', '34', false, null],
    ['600 111 222 ext 3', '34', false, null],
    ['+0600111222', '34', false, null],
    ['+3460011122233445', '34', false, null],
  ])('%s with %s', (typed, code, dropsZero, expected) => {
    expect(phoneNumber(typed, code, dropsZero)).toBe(expected);
  });
});

test('email addresses have a shape', () => {
  for (const email of ['a@b.co', 'ana.maria+x@mail.example']) expect(isEmail(email)).toBe(true);
  const wrong = ['a', 'a@b', '@b.co', 'a@b..co', 'a@b.', 'a b@c.de', 'a@b@c.de', `${'a'.repeat(65)}@b.co`];
  for (const email of wrong) expect(isEmail(email), email).toBe(false);
});

describe('dates and times', () => {
  const madrid = createFormat('es-ES', 'Europe/Madrid');
  const newYork = createFormat('en-US', 'America/New_York');

  test('are those of the business, not of the device', () => {
    const start = '2030-01-10T10:30:00+01:00';
    expect(plain(madrid.moment(start))).toBe('Jueves, 10 de enero, 10:30');
    expect(plain(newYork.moment(start))).toBe('Thursday, January 10, 4:30 AM');
    expect(madrid.time('2030-07-10T08:00:00Z')).toBe('10:00');
  });

  test('today changes at the midnight of the business', () => {
    const now = new Date('2030-01-10T23:30:00Z');
    expect(madrid.today(now)).toBe('2030-01-11');
    expect(newYork.today(now)).toBe('2030-01-10');
    expect(createFormat('en', 'Pacific/Kiritimati').today(now)).toBe('2030-01-11');
  });

  test('dates have no time zone', () => {
    expect(madrid.day('2030-03-31')).toBe('Domingo, 31 de marzo');
    expect(newYork.weekday('2030-03-31')).toBe('Sun');
    expect(addDays('2030-03-30', 2)).toBe('2030-04-01');
    expect(addDays('2028-02-28', 1)).toBe('2028-02-29');
    expect(plain(madrid.range('2030-01-28', '2030-02-03'))).toMatch(/28 de enero.*3 de febrero/);
  });

  test('another time zone is noticed only when its clocks differ', () => {
    const now = new Date('2030-01-10T12:00:00Z');
    expect(madrid.differsFrom('Europe/Paris', now)).toBe(false);
    expect(madrid.differsFrom('Europe/London', now)).toBe(true);
    // The same time in January, not in July.
    expect(madrid.differsFrom('Africa/Lagos', now)).toBe(true);
  });
});

test('prices have the decimals of their currency', () => {
  const written = (locale: string, currency: string, amount_minor: number) =>
    plain(createFormat(locale, 'UTC').money({ amount_minor, currency }));
  expect(written('es-ES', 'EUR', 1500)).toBe('15,00 €');
  expect(written('en-US', 'USD', 150000)).toBe('$1,500.00');
  expect(written('en-JP', 'JPY', 1500)).toBe('¥1,500');
  expect(written('en-KW', 'KWD', 1500)).toBe('KWD 1.500');
  // Intl alone would hide these.
  expect(written('es-CO', 'COP', 150050)).toBe('$ 1.500,50');
});

test('durations use hours from one on', () => {
  expect([20, 60, 135].map(duration)).toEqual(['20 min', '1 h', '2 h 15 min']);
});

describe('calendar files', () => {
  const event = {
    id: '7f3c',
    start: '2030-03-04T10:00:00+01:00',
    end: '2030-03-04T10:30:00+01:00',
    title: 'Corte; barba, y \\ más',
    details: 'uno\ndos\r\nBEGIN:VALARM',
  };
  const now = new Date('2030-01-01T00:00:00.123Z');
  const file = calendarFile(event, now);

  test('use UTC instants', () => {
    expect(file).toContain('\r\nDTSTAMP:20300101T000000Z\r\n');
    expect(file).toContain('\r\nDTSTART:20300304T090000Z\r\n');
    expect(file).toContain('\r\nDTEND:20300304T093000Z\r\n');
  });

  test('rank with those of the emails: seconds since 2025', () => {
    // The same instant and number as in the test of the emails.
    const sequence = (now: string) =>
      /\r\nSEQUENCE:(.*)\r\n/.exec(calendarFile(event, new Date(now)))?.[1];
    expect(sequence('2030-03-02T09:00:00Z')).toBe('162982800');
    expect(sequence('2025-01-01T00:00:01.9Z')).toBe('1');
    // A device with a wrong clock.
    expect(sequence('1970-01-01T00:00:00Z')).toBe('0');
  });

  test('escape text', () => {
    expect(file).toContain('\r\nSUMMARY:Corte\\; barba\\, y \\\\ más\r\n');
    expect(file).toContain('\r\nDESCRIPTION:uno\\ndos\\nBEGIN:VALARM\r\n');
  });

  test('fold long lines without cutting characters', () => {
    const title = '💈ñ'.repeat(60);
    const long = calendarFile({ ...event, title }, now);
    for (const line of long.split('\r\n')) {
      expect(new TextEncoder().encode(line).length).toBeLessThanOrEqual(75);
      expect(line).not.toContain('\ufffd');
    }
    expect(long.replaceAll('\r\n ', '')).toContain(`SUMMARY:${title}\r\n`);
    expect(long.endsWith('END:VCALENDAR\r\n')).toBe(true);
    expect(long.replaceAll('\r\n', '')).not.toMatch(/[\r\n]/);
  });
});
