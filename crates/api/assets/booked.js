// A booking that exists: its details, its calendar file and its link.

import { el, fill, tell } from './dom.js';
import { calendarFile, duration } from './format.js';

/**
 * @param {HTMLElement} list
 * @param {import('./dom.js').Booking} booking
 * @param {import('./dom.js').Data} data
 * @param {import('./format.js').Format} format
 */
export function showBooking(list, booking, { text, time_zone }, format) {
  const { service, staff, customer } = booking;
  /** @type {[string, (string | null)[]][]} */
  const facts = [
    [text.when, [format.moment(booking.start), zoneNote(text, time_zone, format)]],
    [text.what, [`${service.name}, ${duration(service.duration_minutes)}`]],
    [text.who, [staff.name]],
    [text.price, [format.money(service.price)]],
    [text.contact, [customer.name, customer.phone, customer.email]],
  ];
  list.replaceChildren(
    ...facts
      .map(([name, lines]) => ({ name, lines: lines.filter((line) => line !== null) }))
      .filter(({ lines }) => lines.length)
      .map(({ name, lines }) =>
        el('div', {}, el('dt', {}, name), ...lines.map((line) => el('dd', {}, line))),
      ),
  );
}

/**
 * Whose time it is, when the device is somewhere else.
 * @param {import('./dom.js').Text} text
 * @param {string} zone
 * @param {import('./format.js').Format} format
 */
export const zoneNote = (text, zone, format) =>
  format.differsFrom(undefined) ? fill(text.zone, { zone: zone.replaceAll('_', ' ') }) : null;

/**
 * @param {import('./dom.js').Booking} booking
 * @param {import('./dom.js').Data} data
 */
export function downloadCalendar(booking, data) {
  const { service, staff } = booking;
  const file = calendarFile(
    {
      ...booking,
      title: `${service.name} · ${data.name}`,
      details: [service.name, staff.name].filter(Boolean).join(' · '),
    },
    new Date(),
  );
  const url = URL.createObjectURL(new Blob([file], { type: 'text/calendar;charset=utf-8' }));
  el('a', { href: url, download: `${data.slug}.ics` }).click();
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

/** @param {string} slug @param {string} token */
export const manageUrl = (slug, token) => `/b/${slug}/booking#${token}`;

/**
 * Hands the link to another app, the clipboard or, at worst, to the eyes.
 * @param {string} path
 * @param {import('./dom.js').Data} data
 * @param {HTMLElement} result
 */
export async function shareLink(path, data, result) {
  const url = new URL(path, location.href).href;
  if (navigator.share) {
    try {
      return await navigator.share({ title: fill(data.text.share_title, { name: data.name }), url });
    } catch (error) {
      if (error instanceof Error && error.name === 'AbortError') return;
    }
  }
  try {
    await navigator.clipboard.writeText(url);
    tell(result, data.text.copied);
  } catch {
    tell(result, `${data.text.copy_this} ${url}`);
    getSelection()?.selectAllChildren(result);
  }
}
