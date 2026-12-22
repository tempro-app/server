// The public API (`api/openapi.yaml`) and safe repetition of its writes.

import { fill } from './dom.js';

const TIMEOUT_MS = 20_000;
/** Refusals that say nothing about an earlier try with the same key. */
const BUSY = ['rate_limited', 'temporarily_unavailable'];

/** A refused or lost request. `code` is one of the contract, or `network`. */
export class ApiError extends Error {
  /**
   * @param {string} code
   * @param {{ openings?: import('./dom.js').Day, wait?: number, saved?: boolean | null }} more
   */
  constructor(code, { openings, wait, saved = null } = {}) {
    super(code);
    this.code = code;
    this.openings = openings;
    /** Seconds until trying again can help. */
    this.wait = wait ?? 0;
    /** Whether the server may have done it; `null` when this says nothing. */
    this.saved = saved;
  }
}

/**
 * What to tell the customer about a failure.
 * @param {ApiError} error
 * @param {import('./dom.js').Text} text
 */
export const explain = (error, text) =>
  fill(text.errors[error.code] ?? text.errors.internal_error ?? '', { seconds: error.wait });

/** @param {string} slug */
export function createApi(slug) {
  /**
   * @param {string} path
   * @param {{ token?: string, signal?: AbortSignal, key?: string, body?: unknown, method?: string }} options
   */
  async function call(path, { token, signal, key, body, method = 'GET' }) {
    /** @type {Record<string, string>} */
    const headers = {};
    if (token) headers.Authorization = `Bearer ${token}`;
    if (key) headers['Idempotency-Key'] = key;
    if (body) headers['Content-Type'] = 'application/json';
    const timeout = new AbortController();
    const abort = () => timeout.abort();
    const timer = setTimeout(abort, TIMEOUT_MS);
    signal?.addEventListener('abort', abort);
    try {
      const response = await fetch(`/v1/businesses/${slug}${path}`, {
        method,
        headers,
        body: body ? JSON.stringify(body) : null,
        cache: 'no-store',
        credentials: 'omit',
        signal: timeout.signal,
      });
      // Also when only the body is lost: it may hold the token.
      const text = await response.text();
      const wait = Number(response.headers.get('Retry-After')) || 0;
      /** @type {any} */
      let answer = null;
      try {
        answer = JSON.parse(text);
      } catch {
        // A proxy answered.
      }
      if (response.ok && answer) return answer;
      const { code, openings } = answer?.error ?? { code: 'internal_error' };
      const saved = BUSY.includes(code)
        ? null
        : code === 'internal_error' || (response.status >= 500 && code !== 'verification_unavailable');
      throw new ApiError(code, { openings, wait, saved });
    } catch (error) {
      if (error instanceof ApiError) throw error;
      throw new ApiError(signal?.aborted ? 'aborted' : 'network', { saved: true });
    } finally {
      clearTimeout(timer);
      signal?.removeEventListener('abort', abort);
    }
  }

  return {
    /** @param {URLSearchParams} query @param {AbortSignal} signal @returns {Promise<{ days: import('./dom.js').Day[] }>} */
    availability: (query, signal) => call(`/availability?${query}`, { signal }),
    /** @param {unknown} body @param {string} key @returns {Promise<{ booking: import('./dom.js').Booking, manage_token: string | null }>} */
    book: (body, key) => call('/bookings', { method: 'POST', body, key }),
    /** @param {string} token @returns {Promise<import('./dom.js').Booking>} */
    view: (token) => call('/booking', { token }),
    /** @param {string} token @param {string} key @returns {Promise<import('./dom.js').Booking>} */
    cancel: (token, key) => call('/booking/cancel', { method: 'POST', token, key }),
    /** @param {string} token @param {string} start @param {string} key @returns {Promise<import('./dom.js').Booking>} */
    move: (token, start, key) =>
      call('/booking/reschedule', { method: 'POST', token, body: { start }, key }),
  };
}

/** @typedef {ReturnType<typeof createApi>} Api */

/** Not `crypto.randomUUID`: it is missing on plain HTTP, as inside a shop. */
export const uuid = () =>
  'xxxxxxxx-xxxx-4xxx-8xxx-xxxxxxxxxxxx'.replace(/x/g, () => {
    const [random = 0] = crypto.getRandomValues(new Uint8Array(1));
    return (random % 16).toString(16);
  });

/** The server forgets a key after 24 hours. */
const KEY_MS = 23 * 3_600_000;

/**
 * The `Idempotency-Key` of a write: the same one while its content is the
 * same and it has not succeeded, so repeating it never acts twice. It
 * survives a reload of the page, and so does the doubt about its result.
 * @param {string} name
 */
export function createAttempt(name) {
  /** @type {{ what: any, key: string, at: number, unsure: boolean } | null} */
  let last = null;
  /** @param {(storage: Storage) => string | null | void} use */
  const stored = (use) => {
    try {
      return use(sessionStorage);
    } catch {
      return null; // Blocked: the key lives as long as the page.
    }
  };
  try {
    last = JSON.parse(stored((s) => s.getItem(name)) || 'null');
  } catch {
    // Edited by hand.
  }
  /** @param {NonNullable<typeof last>} next */
  function save(next) {
    last = next;
    stored((s) => s.setItem(name, JSON.stringify(next)));
    return next.key;
  }
  /** Also without a valid time, or with one to come. */
  const old = () => !(Math.abs(Date.now() - (last?.at ?? 0)) < KEY_MS);
  return {
    old,
    /**
     * A key in doubt is never replaced in silence: ask `old` first.
     * @param {unknown} what
     */
    key: (what) =>
      last?.key && (last.unsure || !old()) && JSON.stringify(last.what) === JSON.stringify(what)
        ? last.key
        : save({ what, key: uuid(), at: Date.now(), unsure: false }),
    exists: () => last !== null,
    /** The content that may have been carried out, if any. */
    unsure: () => (last?.unsure ? last.what : null),
    /** @param {boolean} unsure */
    doubt(unsure) {
      if (last) save({ ...last, unsure });
    },
    done() {
      last = null;
      stored((s) => s.removeItem(name));
    },
  };
}
