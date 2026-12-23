// The page to book: service, professional, day and time, details, done.

import { ApiError, createApi, createAttempt, explain } from './api.js';
import { downloadCalendar, manageUrl, shareLink, showBooking } from './booked.js';
import {
  $, alertUser, announce, button, disable, el, fill, input, isDisabled, readData, tell,
} from './dom.js';
import { createFormat, isEmail, phoneNumber } from './format.js';
import { createPicker } from './picker.js';
import { createSteps } from './steps.js';
import { openStore } from './store.js';
import { createVerifier } from './verify.js';

/** @typedef {import('./dom.js').Booking} Booking */

const data = readData();
const { text } = data;
const api = createApi(data.slug);
const format = createFormat(data.format_locale, data.time_zone);
const store = openStore(data.slug);
const attempt = createAttempt(`tempro:${data.slug}:booking`);
const verifier = data.site_key ? createVerifier(data) : null;
const confirm = $('confirm');

/** @type {import('./dom.js').Service | null} */
let service = null;
/** Anyone when `null`. @type {import('./dom.js').Staff | null} */
let staff = null;
/** @type {string | null} */
let start = null;
/** @type {Booking | null} */
let booked = null;
/** One booking at a time, whatever is tapped. */
let sending = false;

const picker = createPicker(data, api, format, (chosen) => {
  start = chosen;
  summarize();
});

const steps = createSteps(
  ['service', 'staff', 'time', 'details', 'done'],
  (step) =>
    step === 'service' ||
    (step === 'done' ? booked !== null : service !== null && (step !== 'details' || start !== null)),
  (step) => {
    if (step !== 'time') picker.stop();
    else openPicker();
    if (step === 'details') void verifier?.start();
    showUpcoming();
    showStored();
    summarize();
  },
);

function openPicker() {
  if (service) void picker.open(service.id, staff?.id ?? null, start);
}

function summarize() {
  const step = steps.current;
  $('summary').hidden = !['staff', 'time', 'details'].includes(step);
  $('chosen-what').textContent = [
    service?.name,
    step === 'staff' ? null : (staff?.name ?? text.anyone),
    service && format.money(service.price),
  ].filter(Boolean).join(' · ');
  tell($('chosen-when'), start && step !== 'staff' ? format.moment(start) : null);
  $('next').hidden = step !== 'time' || !start || !picker.sure;
  confirm.hidden = step !== 'details';
}

// ------------------------------------------------------------------ choices

for (const node of document.querySelectorAll('[data-service]')) {
  node.addEventListener('click', () => {
    const id = node.getAttribute('data-service');
    const chosen = data.services.find((s) => s.id === id);
    if (!chosen) return;
    if (service !== chosen) [staff, start] = [null, null];
    service = chosen;
    const performers = data.staff.filter((s) => s.service_ids.includes(chosen.id));
    if (performers.length === 1) {
      staff = performers[0] ?? null;
      steps.go('time');
      return;
    }
    $('staff').replaceChildren(...[null, ...performers].map(staffOption));
    steps.go('staff');
  });
}

/** @param {import('./dom.js').Staff | null} member */
function staffOption(member) {
  const node = button('', 'choice', () => {
    staff = member;
    steps.go('time');
  });
  node.append(el('span', { class: 'what' }, member?.name ?? text.anyone));
  if (!member) node.append(el('span', { class: 'more' }, text.anyone_hint));
  return el('li', {}, node);
}

$('next').addEventListener('click', () => {
  if (start) steps.go('details');
});

// ------------------------------------------------------------------ details

const international = () =>
  phoneNumber(input('phone').value, data.calling_code, data.drops_zero);

function showPhoneHint() {
  const typed = input('phone').value.trim();
  const number = typed.startsWith('+') ? null : international();
  $('phone-hint').textContent = number
    ? fill(text.phone_result, { number })
    : data.calling_code
      ? fill(text.phone_hint, { code: `+${data.calling_code}` })
      : text.phone_plus;
}

/** @param {string} name @param {string | null} problem */
function mark(name, problem) {
  tell($(`${name}-error`), problem);
  if (problem) input(name).setAttribute('aria-invalid', 'true');
  else input(name).removeAttribute('aria-invalid');
}

const FIELDS = ['name', 'phone', 'email'];

/** @returns {Wanted['customer'] | null} */
function validated() {
  const [name = '', , email = ''] = FIELDS.map((field) => input(field).value.trim());
  const phone = international();
  mark('name', name ? null : text.name_error);
  mark('phone', phone ? null : text.phone_error);
  mark('email', !email || isEmail(email) ? null : text.email_error);
  const wrong = FIELDS.find((field) => input(field).hasAttribute('aria-invalid'));
  if (wrong) input(wrong).focus();
  return wrong || !phone ? null : { name, phone, email: email || null };
}

for (const field of FIELDS) input(field).addEventListener('input', () => mark(field, null));
input('phone').addEventListener('input', showPhoneHint);

/** @param {boolean} on */
function busy(on) {
  sending = on;
  disable(confirm, on);
  $('form').setAttribute('aria-busy', String(on));
  if (on) announce(text.sending);
  showStored();
}

/** @param {number} seconds */
function hold(seconds) {
  disable(confirm, true);
  setTimeout(() => {
    disable(confirm, sending);
    announce(text.can_retry);
  }, seconds * 1000);
}

$('form').addEventListener('submit', (event) => {
  event.preventDefault();
  submit();
});

/** @param {boolean} anyway whatever became of an earlier booking */
function submit(anyway = false) {
  // The history can bring back the form without a start.
  if (sending || isDisabled(confirm) || !service || !start) return;
  const customer = validated();
  if (!customer) return;
  const what = {
    service_id: service.id,
    staff_id: staff?.id ?? null,
    start,
    customer,
  };
  const earlier = attempt.unsure();
  const same = !attempt.old() && JSON.stringify(earlier) === JSON.stringify(what);
  if (anyway || !earlier || same) void send(what, anyway);
  else ask(earlier);
}

/** What to do about a booking that may exist. @param {Wanted} earlier */
function ask(earlier) {
  const old = attempt.old();
  const check = button(text.unsure_check, 'button', () => {
    if (attempt.old()) ask(earlier);
    else void send(earlier, false, true);
  });
  alertUser(
    fill(old ? text.unsure_old : text.unsure, {
      when: format.moment(earlier.start),
      details: Object.values(earlier.customer).filter(Boolean).join(', '),
    }),
    ...(old ? [] : [check]),
    button(text.unsure_anyway, 'button', () => submit(true)),
  );
}

/**
 * @typedef {{ service_id: string, staff_id: string | null, start: string, customer: { name: string, phone: string, email: string | null } }} Wanted
 * @param {Wanted} what
 * @param {boolean} anyway in the place of an earlier one in doubt
 * @param {boolean} checking whether it is an earlier one, not what the form says
 */
async function send(what, anyway, checking = false) {
  if (sending || isDisabled(confirm)) return;
  alertUser(null);
  busy(true);
  let unsure = attempt.unsure() !== null;
  try {
    const turnstile_token = verifier ? await verifier.take() : null;
    // The server repeats the answer to an earlier try before it verifies.
    if (verifier && !turnstile_token && (anyway || !unsure)) throw new ApiError('verification_failed');
    if (anyway) {
      attempt.done();
      unsure = false;
    }
    const key = attempt.key(what);
    // Also if the page is closed before the answer.
    attempt.doubt(true);
    const { booking, manage_token } = await api.book({ ...what, turnstile_token }, key);
    attempt.done();
    // A page that does not ask for the address keeps the one it knows.
    store.keepCustomer({ ...what.customer, email: what.customer.email ?? (input('email').hidden && store.read().customer?.email || '') });
    finish(booking, manage_token);
  } catch (error) {
    if (!(error instanceof ApiError)) throw error;
    attempt.doubt(error.saved ?? unsure);
    // The token may be spent, whatever went wrong.
    verifier?.reset();
    if (checking && error.saved === false) alertUser(text.unsure_not);
    else failed(error, what);
  } finally {
    busy(false);
  }
  if (held) hold(held);
  held = 0;
}

/** Seconds to wait before the next try. */
let held = 0;

/** @param {ApiError} error @param {Wanted} what */
function failed(error, what) {
  const problem = explain(error, text);
  // The customer may have gone back meanwhile, and chosen something else.
  const same = service?.id === what.service_id && (staff?.id ?? null) === what.staff_id;
  const toTime = () => {
    if (error.openings && same) picker.patch(error.openings);
    else picker.clear();
    if (steps.current === 'details') return steps.back('time', () => alertUser(problem));
    if (steps.current === 'time') openPicker();
    alertUser(problem);
  };
  held = error.wait;
  switch (error.code) {
    case 'invalid_name':
    case 'invalid_phone':
    case 'invalid_email': {
      const field = error.code.slice('invalid_'.length);
      mark(field, problem);
      return steps.current === 'details' ? input(field).focus() : alertUser(problem);
    }
    case 'slot_unavailable':
    case 'outside_booking_window':
      return toTime();
    case 'business_not_found':
    case 'service_not_found':
    case 'staff_not_found':
      return alertUser(problem, button(text.reload, 'button', () => location.reload()));
    case 'too_many_active_bookings': {
      const [next] = store.upcoming();
      const link = next && manageUrl(data.slug, next.token);
      return alertUser(problem, ...(link ? [el('a', { href: link }, text.see_booking)] : []));
    }
    default:
      if (error.code === 'idempotency_key_reused') attempt.done();
      return alertUser(problem);
  }
}

// --------------------------------------------------------------------- done

/** @param {Booking} booking @param {string | null} fresh */
function finish(booking, fresh) {
  if (fresh) store.keep(booking, fresh);
  // A repeated request shows no token, but this device may have it.
  const token = fresh ?? store.tokenOf(booking.id);
  booked = booking;
  [service, staff, start] = [null, null, null];
  picker.clear();
  showBooking($('booking'), booking, data, format);
  $('no-link').hidden = token !== null;
  for (const id of ['share', 'keep-link', 'view']) $(id).hidden = token === null;
  tell($('link'), null);
  const path = manageUrl(data.slug, token ?? '');
  $('view').setAttribute('href', path);
  $('share').onclick = () => void shareLink(path, data, $('link'));
  $('calendar').onclick = () => downloadCalendar(booking, data);
  steps.replace('done');
}

$('again').addEventListener('click', () => steps.go('service'));

// -------------------------------------------------------- what is remembered

function showUpcoming() {
  $('upcoming-list').replaceChildren(
    ...store.upcoming().map((saved) => {
      const when = format.moment(saved.start);
      /** @param {string} label @param {string} intent */
      const link = (label, intent) =>
        el(
          'a',
          { href: `${manageUrl(data.slug, saved.token)}&${intent}` },
          label,
          el('span', { class: 'unseen' }, `: ${when}`),
        );
      return el(
        'li',
        {},
        el('p', { class: 'when' }, when),
        el('p', {}, [saved.service, saved.staff].filter(Boolean).join(' · ')),
        el('p', { class: 'links' }, link(text.change, 'move'), ' ', link(text.cancel, 'cancel')),
      );
    }),
  );
  $('upcoming').hidden = steps.current !== 'service' || !$('upcoming-list').childElementCount;
}

function showStored() {
  const { bookings, customer } = store.read();
  // The answer would bring back what is forgotten meanwhile.
  $('stored').hidden =
    sending ||
    !(bookings.length || customer || attempt.exists()) || !['service', 'details'].includes(steps.current);
}

/** Bookings may have changed elsewhere since this device saw them. */
async function checkUpcoming() {
  for (const { id, token } of store.upcoming()) {
    try {
      const booking = await api.view(token);
      // Forgotten while it was asked for.
      if (!store.tokenOf(id)) return;
      store.keep(booking, token);
    } catch (error) {
      if (error instanceof ApiError && error.code === 'invalid_manage_token') store.drop(token);
      else return; // Not now: what is remembered stays.
    }
  }
  showUpcoming();
  showStored();
}

$('forget').addEventListener('click', () => {
  store.forget();
  attempt.done();
  booked = null;
  $('booking').replaceChildren();
  $('view').removeAttribute('href');
  $('share').onclick = $('calendar').onclick = null;
  for (const node of [$('link'), $('alert')]) tell(node, null);
  for (const field of FIELDS) input(field).value = '';
  showPhoneHint();
  showUpcoming();
  showStored();
  announce(text.saved_forgotten);
  $(`title-${steps.current}`).focus();
});

const { customer } = store.read();
if (customer) for (const field of FIELDS) {
  input(field).value = customer[/** @type {'name'} */ (field)];
}
showPhoneHint();
steps.replace('service', false);
void checkUpcoming();
