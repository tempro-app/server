// The page of one booking, opened with the secret in the fragment of its
// address: `#<token>`, and maybe `&move` or `&cancel` to go straight there.

import { ApiError, createApi, createAttempt, explain } from './api.js';
import { downloadCalendar, manageUrl, shareLink, showBooking } from './booked.js';
import { $, alertUser, announce, disable, isDisabled, readData, tell } from './dom.js';
import { createFormat } from './format.js';
import { createPicker } from './picker.js';
import { createSteps } from './steps.js';
import { openStore } from './store.js';

/** @typedef {import('./dom.js').Booking} Booking */

const data = readData();
const { text } = data;
const api = createApi(data.slug);
const format = createFormat(data.format_locale, data.time_zone);
const store = openStore(data.slug);
const attempt = createAttempt(`tempro:${data.slug}:change`);

let token = '';
/** @type {Booking | null} */
let booking = null;
/** @type {string | null} */
let start = null;
let sending = false;

const picker = createPicker(data, api, format, (chosen) => {
  start = chosen;
  summarize();
});

const steps = createSteps(
  ['view', 'cancel', 'move'],
  (step) => step === 'view' || changeable(),
  (step) => {
    if (step === 'view') show();
    if (step === 'cancel' && booking) $('cancel-what').textContent = format.moment(booking.start);
    if (step !== 'move') picker.stop();
    else if (booking) void picker.open(booking.service.id, booking.staff.id, start);
    summarize();
  },
);

const changeable = () =>
  booking?.status === 'confirmed' && Date.parse(booking.start) > Date.now();

/** Openings are only listed for a service and a professional still offered. */
const offered = () =>
  data.services.some((s) => s.id === booking?.service.id) &&
  data.staff.some(
    (s) => s.id === booking?.staff.id && s.service_ids.includes(booking.service.id),
  );

function summarize() {
  $('summary').hidden = steps.current !== 'move' || !start || !picker.sure;
  $('chosen-what').textContent = booking?.service.name ?? '';
  tell($('chosen-when'), start && format.moment(start));
}

function show() {
  if (!booking) return;
  const cancelled = booking.status === 'cancelled';
  const open = changeable();
  $('title-view').textContent = cancelled ? text.cancelled : open ? text.active : text.past;
  showBooking($('booking'), booking, data, format);
  $('cancel').hidden = !open;
  $('move').hidden = !open || !offered();
  $('calendar').hidden = $('share').hidden = !open;
  tell($('view-note'), open && !offered() ? text.service_gone : null);
  tell($('link'), null);
  $('book-new').hidden = open;
}

/** Hides the booking. @param {boolean} loading */
function blank(loading) {
  for (const step of ['view', 'cancel', 'move']) $(`step-${step}`).hidden = true;
  $('summary').hidden = true;
  $('loading').hidden = !loading;
  $('reload').hidden = true;
}

/** The link opens nothing: unknown and expired ones look the same. */
function refused() {
  store.drop(token);
  booking = null;
  blank(false);
  $('book-new').hidden = false;
  alertUser(text.errors.invalid_manage_token ?? '');
}

async function load() {
  const [, secret = '', intent] = /^#([0-9a-f]{64})(?:&(move|cancel))?$/i.exec(location.hash) ?? [];
  token = secret;
  [booking, start] = [null, null];
  alertUser(null);
  if (!secret) return refused();
  blank(true);
  try {
    const found = await api.view(secret);
    // Another link was opened meanwhile.
    if (token !== secret) return;
    booking = found;
  } catch (error) {
    if (token !== secret) return;
    if (!(error instanceof ApiError)) throw error;
    if (error.code === 'invalid_manage_token') return refused();
    blank(false);
    $('reload').hidden = false;
    disable($('reload'), error.wait > 0);
    setTimeout(() => disable($('reload'), false), error.wait * 1000);
    return alertUser(explain(error, text));
  }
  store.keep(booking, secret);
  $('loading').hidden = true;
  history.replaceState(null, '', `#${secret}`);
  steps.replace('view', false);
  if (intent === 'cancel' && changeable()) steps.go('cancel');
  if (intent === 'move' && changeable() && offered()) steps.go('move');
}

/**
 * Sends a change once and shows its result.
 * @param {HTMLElement} pressed
 * @param {unknown} what
 * @param {(key: string) => Promise<Booking>} send
 * @param {string} done
 */
async function change(pressed, what, send, done) {
  if (sending || isDisabled(pressed)) return;
  sending = true;
  disable(pressed, true);
  alertUser(null);
  announce(text.sending);
  let wait = 0;
  const mine = token;
  try {
    const changed = await send(attempt.key([booking?.id, what]));
    attempt.done();
    store.keep(changed, mine);
    // Another link was opened meanwhile.
    if (token !== mine) return;
    booking = changed;
    start = null;
    picker.clear();
    steps.back('view', () => {
      show();
      announce(done);
      $('title-view').focus();
    });
  } catch (error) {
    if (!(error instanceof ApiError)) throw error;
    if (token !== mine) return;
    wait = error.wait;
    failed(error);
  } finally {
    sending = false;
    setTimeout(() => disable(pressed, sending), wait * 1000);
  }
}

/** @param {ApiError} error */
function failed(error) {
  const problem = explain(error, text);
  const reopen = () => {
    if (booking) void picker.open(booking.service.id, booking.staff.id, start);
    alertUser(problem);
  };
  switch (error.code) {
    case 'invalid_manage_token':
      return refused();
    case 'slot_unavailable':
      if (error.openings) picker.patch(error.openings);
      else picker.clear();
      return reopen();
    case 'outside_booking_window':
      picker.clear();
      return reopen();
    case 'booking_cancelled':
      if (booking) booking = { ...booking, status: 'cancelled' };
      if (booking) store.keep(booking, token);
      return steps.back('view', () => {
        show();
        alertUser(problem);
      });
    case 'notice_too_short':
      return steps.back('view', () => alertUser(problem));
    case 'idempotency_key_reused':
      attempt.done();
      return alertUser(problem);
    default:
      return alertUser(problem);
  }
}

$('move').addEventListener('click', () => steps.go('move'));
$('cancel').addEventListener('click', () => steps.go('cancel'));
$('calendar').addEventListener('click', () => {
  if (booking) downloadCalendar(booking, data);
});
$('share').addEventListener('click', () => {
  void shareLink(manageUrl(data.slug, token), data, $('link'));
});
$('cancel-yes').addEventListener('click', () => {
  void change($('cancel-yes'), 'cancel', (key) => api.cancel(token, key), text.cancelled);
});
$('next').addEventListener('click', () => {
  const chosen = start;
  if (!chosen) return;
  void change($('next'), chosen, (key) => api.move(token, chosen, key), text.moved);
});
$('reload').addEventListener('click', () => {
  if (!isDisabled($('reload'))) void load();
});
addEventListener('hashchange', () => void load());
void load();
