// Small helpers over the DOM. Text only ever becomes a text node.

/**
 * @typedef {{ amount_minor: number, currency: string }} Price
 * @typedef {{ id: string, name: string, duration_minutes: number, price: Price }} Service
 * @typedef {{ id: string, name: string, service_ids: string[] }} Staff
 * @typedef {{ date: string, starts: string[] }} Day
 * @typedef {{
 *   id: string, status: 'confirmed' | 'cancelled', start: string, end: string,
 *   service: Service, staff: { id: string, name: string | null },
 *   customer: { name: string, phone: string, email: string | null },
 *   manage_token_expires_at: string,
 * }} Booking
 * @typedef {{
 *   slug: string, name: string, time_zone: string, services: Service[], staff: Staff[],
 *   language: string, format_locale: string, calling_code: string | null,
 *   drops_zero: boolean, site_key: string | null, text: Text,
 * }} Data
 * @typedef {{
 *   anyone: string, anyone_hint: string, unavailable: string, searching: string,
 *   no_openings: string, no_more: string, start_gone: string, zone: string,
 *   parts: { until: number, name: string }[],
 *   phone_hint: string, phone_plus: string, phone_result: string,
 *   name_error: string, phone_error: string, email_error: string,
 *   what: string, when: string, who: string, price: string, contact: string,
 *   change: string, cancel: string, saved_forgotten: string,
 *   sending: string, can_retry: string, copied: string, copy_this: string,
 *   share_title: string, active: string, cancelled: string, past: string, moved: string,
 *   service_gone: string, verifying: string, verify_first: string, verify_failed: string,
 *   unsure: string, unsure_check: string, unsure_anyway: string, unsure_not: string,
 *   see_booking: string, reload: string, errors: Record<string, string>,
 * }} Text
 */

/** @param {string} id */
export function $(id) {
  const found = document.getElementById(id);
  if (!found) throw new Error(`#${id} is missing`);
  return found;
}

/** @param {string} id */
export const input = (id) => /** @type {HTMLInputElement} */ ($(id));

/** @returns {Data} */
export const readData = () => JSON.parse($('data').textContent ?? '');

/**
 * @param {string} tag
 * @param {Record<string, string>} attributes
 * @param {(Node | string)[]} children
 */
export function el(tag, attributes = {}, ...children) {
  const node = document.createElement(tag);
  for (const [name, value] of Object.entries(attributes)) node.setAttribute(name, value);
  node.append(...children);
  return node;
}

/**
 * @param {string} label
 * @param {string} style
 * @param {() => void} act
 */
export function button(label, style, act) {
  const node = el('button', { type: 'button', class: style }, label);
  node.addEventListener('click', act);
  return node;
}

/**
 * Shows `text` in `node`, or hides it when there is none.
 * @param {HTMLElement} node
 * @param {string | null} text
 */
export function tell(node, text) {
  node.textContent = text;
  node.hidden = !text;
}

/**
 * Puts values in the `{placeholders}` of a text.
 * @param {string} text
 * @param {Record<string, string | number>} values
 */
export const fill = (text, values) =>
  text.replace(/\{(\w+)\}/g, (whole, name) => String(values[name] ?? whole));

/**
 * Says something to screen readers without moving the focus.
 * @param {string} text
 */
export function announce(text) {
  $('live').textContent = text;
}

/**
 * The one place for problems: focused, so nobody misses it.
 * @param {string | null} text
 * @param {Node[]} actions
 */
export function alertUser(text, ...actions) {
  const node = $('alert');
  tell(node, text);
  node.append(...actions);
  if (text) {
    node.focus();
    node.scrollIntoView({ block: 'nearest' });
  }
}

/**
 * Keeps `node` from being used, without taking the focus from it.
 * @param {HTMLElement} node
 * @param {boolean} off
 */
export const disable = (node, off) => node.setAttribute('aria-disabled', String(off));

/** @param {HTMLElement} node */
export const isDisabled = (node) => node.getAttribute('aria-disabled') === 'true';
