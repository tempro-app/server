// Choosing a day and a time among the openings of a service.

import { ApiError, explain } from './api.js';
import { zoneNote } from './booked.js';
import { $, announce, disable, el, isDisabled, tell } from './dom.js';
import { addDays } from './format.js';

const WEEK = 7;
/** Dates asked for at once: one request is enough for most customers. */
const BATCH = 28;
/** Batches without openings after which there are none. */
const EMPTY_BATCHES = 3;
/** Away for longer than this, the openings are asked for again. */
const AWAY_MS = 30_000;

/** @typedef {{ days: import('./dom.js').Day[], ended: boolean }} Openings */

/**
 * @param {import('./dom.js').Data} data
 * @param {import('./api.js').Api} api
 * @param {import('./format.js').Format} format
 * @param {(start: string | null) => void} chosen
 */
export function createPicker(data, api, format, chosen) {
  const { text } = data;
  const [root, strip, times, note, retry] = [
    $('picker'), $('days'), $('times'), $('picker-note'), $('picker-retry'),
  ];
  const [earlier, later] = [$('earlier'), $('later')];
  /** What is known, by service and professional. @type {Map<string, Openings>} */
  const known = new Map();
  /** @type {{ service: string, staff: string | null } | null} */
  let query = null;
  /** @type {string | null} */
  let start = null;
  let sure = false;
  /** The first of the seven dates shown. */
  let first = 0;
  let controller = new AbortController();

  tell($('zone'), zoneNote(text, data.time_zone, format));

  /** @returns {Openings} */
  function openings() {
    const key = `${query?.service} ${query?.staff}`;
    const found = known.get(key) ?? { days: [], ended: false };
    known.set(key, found);
    return found;
  }

  /** @param {Openings} found @param {AbortSignal} signal */
  async function loadMore(found, signal) {
    const from = found.days[0]?.date ?? format.today(new Date());
    const search = new URLSearchParams({
      service_id: query?.service ?? '',
      from: addDays(from, found.days.length),
      days: String(BATCH),
    });
    if (query?.staff) search.set('staff_id', query.staff);
    const { days } = await api.availability(search, signal);
    // An answer nobody waits for any more changes nothing.
    if (signal.aborted) throw new ApiError('aborted');
    found.days.push(...days);
  }

  /**
   * The first date with openings from `index` on, or -1.
   * @param {number} index
   * @param {AbortSignal} signal
   */
  async function nextOpen(index, signal) {
    const found = openings();
    const search = () => found.days.findIndex((day, i) => i >= index && day.starts.length > 0);
    for (let empty = 0; search() < 0 && !found.ended; empty += 1) {
      if (empty === EMPTY_BATCHES) found.ended = true;
      else await loadMore(found, signal);
    }
    return search();
  }

  /**
   * Runs one search at a time; a newer one cancels it.
   * @param {(signal: AbortSignal) => Promise<void>} work
   */
  async function run(work) {
    controller.abort();
    controller = new AbortController();
    const { signal } = controller;
    root.setAttribute('aria-busy', 'true');
    tell(note, strip.childElementCount ? null : text.searching);
    retry.hidden = true;
    try {
      await work(signal);
    } catch (error) {
      if (!(error instanceof ApiError)) throw error;
      if (signal.aborted) return;
      tell(note, explain(error, text));
      announce(note.textContent ?? '');
      retry.hidden = false;
      retry.onclick = () => {
        if (!isDisabled(retry)) void run(work);
      };
      disable(retry, error.wait > 0);
      setTimeout(() => disable(retry, false), error.wait * 1000);
    }
    if (!signal.aborted) root.setAttribute('aria-busy', 'false');
  }

  function blank() {
    strip.replaceChildren();
    times.replaceChildren();
    $('week').textContent = '';
  }

  /** @param {string | null} value */
  function choose(value) {
    start = value;
    chosen(value);
  }

  /**
   * One option of a group of radio buttons.
   * @param {string} group
   * @param {string} value
   * @param {string} label
   * @param {boolean} checked
   * @param {(Node | string)[]} shown
   */
  function option(group, value, label, checked, ...shown) {
    const radio = /** @type {HTMLInputElement} */ (
      el('input', { type: 'radio', name: group, value, 'aria-label': label })
    );
    radio.checked = checked;
    return { radio, node: el('label', { class: group }, radio, el('span', {}, ...shown)) };
  }

  /** @param {import('./dom.js').Day} day */
  function showTimes(day) {
    /** @type {Map<string, HTMLElement[]>} */
    const parts = new Map();
    for (const value of day.starts) {
      // An instant starts with the date and time of the business.
      const hour = Number(value.slice(11, 13));
      const part = text.parts.find(({ until }) => hour < until)?.name ?? '';
      const time = format.time(value);
      const { radio, node } = option('time', value, time, value === start, time);
      radio.addEventListener('change', () => choose(value));
      parts.set(part, [...(parts.get(part) ?? []), node]);
    }
    times.replaceChildren(
      el('h3', {}, format.day(day.date)),
      ...[...parts].map(([name, nodes]) =>
        el('fieldset', {}, el('legend', {}, name), el('div', { class: 'grid' }, ...nodes)),
      ),
    );
  }

  /** Shows the week of a date. @param {number} index */
  function showWeek(index) {
    const { days, ended } = openings();
    first = index - (index % WEEK);
    const week = days.slice(first, first + WEEK);
    const last = week[week.length - 1];
    if (!week[0] || !last) return;
    sure = true;
    $('week').textContent = format.range(week[0].date, last.date);
    strip.replaceChildren(
      ...week.map((day, i) => {
        const open = day.starts.length > 0;
        const label = open ? format.day(day.date) : `${format.day(day.date)}, ${text.unavailable}`;
        const { radio, node } = option(
          'day', day.date, label, first + i === index,
          el('small', {}, format.weekday(day.date)), el('b', {}, String(Number(day.date.slice(8)))),
        );
        radio.disabled = !open;
        radio.addEventListener('change', () => {
          choose(null);
          showTimes(day);
        });
        return node;
      }),
    );
    disable(earlier, !days.some((day, i) => i < first && day.starts.length));
    disable(later, ended && !days.some((day, i) => i >= first + WEEK && day.starts.length));
    const day = days[index];
    if (day) showTimes(day);
  }

  /** Shows the wanted start if it is still open, or else the first opening. */
  function showFirst() {
    sure = false;
    choose(start);
    return run(async (signal) => {
      const wanted = start;
      let index = await nextOpen(0, signal);
      if (wanted) {
        const { days } = openings();
        while (days.length && (days[days.length - 1]?.date ?? '') < wanted.slice(0, 10)) {
          await loadMore(openings(), signal);
        }
        const found = days.findIndex((day) => day.starts.includes(wanted));
        const sameDay = days.findIndex((d) => d.date === wanted.slice(0, 10) && d.starts.length);
        if (found < 0) {
          choose(null);
          announce(text.start_gone);
        }
        index = sameDay < 0 ? index : sameDay;
      }
      tell(note, index < 0 ? text.no_openings : null);
      $('weeks').hidden = $('dates').hidden = index < 0;
      if (index < 0) times.replaceChildren();
      else showWeek(index);
      choose(start);
    });
  }

  /** @param {number} index */
  function turnTo(index) {
    choose(null);
    showWeek(index);
    announce($('week').textContent ?? '');
  }

  later.addEventListener('click', () => {
    if (isDisabled(later)) return;
    void run(async (signal) => {
      const index = await nextOpen(first + WEEK, signal);
      if (index < 0) {
        disable(later, true);
        tell(note, text.no_more);
        announce(text.no_more);
        return;
      }
      turnTo(index);
    });
  });

  earlier.addEventListener('click', () => {
    if (isDisabled(earlier)) return;
    const { days } = openings();
    // The first opening of the closest earlier week that has any.
    for (let week = first - WEEK; week >= 0; week -= WEEK) {
      const index = days.findIndex((d, i) => i >= week && i < week + WEEK && d.starts.length);
      if (index < 0) continue;
      controller.abort();
      root.setAttribute('aria-busy', 'false');
      tell(note, null);
      turnTo(index);
      return;
    }
  });

  let left = 0;
  document.addEventListener('visibilitychange', () => {
    if (document.hidden) left = Date.now();
    else if (left && Date.now() - left > AWAY_MS) {
      known.clear();
      if (query && !root.closest('[hidden]')) void showFirst();
    }
  });

  return {
    /** Whether the openings shown, and so the chosen start, are known now. */
    get sure() {
      return sure;
    },
    /**
     * @param {string} service
     * @param {string | null} staff anyone when `null`
     * @param {string | null} wanted the start chosen before
     */
    open(service, staff, wanted) {
      if (query?.service !== service || query.staff !== staff) {
        blank();
      }
      query = { service, staff };
      start = wanted;
      return showFirst();
    },
    /** Nobody looks any more: a late answer must not change the choice. */
    stop: () => controller.abort(),
    /** Replaces what is known of a date. @param {import('./dom.js').Day} day */
    patch(day) {
      const { days } = openings();
      const index = days.findIndex(({ date }) => date === day.date);
      if (index >= 0) days[index] = day;
      // Another professional may be free, or not: ask again when needed.
      const current = openings();
      known.clear();
      known.set(`${query?.service} ${query?.staff}`, current);
    },
    /** Forgets every opening, also those on the screen. */
    clear() {
      known.clear();
      blank();
    },
  };
}
