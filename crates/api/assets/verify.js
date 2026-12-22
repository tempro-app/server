// The Cloudflare Turnstile widget, only where the server verifies bookings.

import { $, tell } from './dom.js';

const SCRIPT = 'https://challenges.cloudflare.com/turnstile/v0/api.js?render=explicit';
const LOAD_MS = 15_000;
/** Long enough to solve an interactive challenge. */
const WAIT_MS = 60_000;

/** @returns {any} */
const turnstile = () => /** @type {any} */ (window).turnstile;

function load() {
  return new Promise((resolve, reject) => {
    if (turnstile()) return resolve(null);
    const script = document.createElement('script');
    const fail = () => {
      script.remove();
      reject(new Error('the widget did not load'));
    };
    script.src = SCRIPT;
    script.addEventListener('load', () => (turnstile() ? resolve(null) : fail()));
    script.addEventListener('error', fail);
    setTimeout(fail, LOAD_MS);
    document.head.append(script);
  });
}

/** @param {import('./dom.js').Data} data */
export function createVerifier({ site_key, language, text }) {
  const [box, note, retry] = [$('widget'), $('widget-note'), $('widget-retry')];
  /** @type {string | null} */
  let token = null;
  /** @type {string | null} */
  let widget = null;
  let loading = false;
  /** The widget gave its token away, and gives no other until it is reset. */
  let spent = false;
  /** @type {((token: string | null) => void)[]} */
  let waiting = [];

  /** @param {string | null} result */
  function settle(result) {
    tell(note, result ? null : text.verify_failed);
    retry.hidden = Boolean(result);
    // Whoever waits takes the token, which is good for one use.
    spent = Boolean(result) && waiting.length > 0;
    token = spent ? null : result;
    for (const resolve of waiting) resolve(result);
    waiting = [];
  }

  function working() {
    token = null;
    spent = false;
    tell(note, text.verifying);
    retry.hidden = true;
  }

  async function start() {
    if (spent) return reset();
    if (loading || widget) return;
    loading = true;
    working();
    try {
      await load();
      widget = turnstile().render(box, {
        sitekey: site_key,
        action: 'booking',
        language,
        size: box.clientWidth < 300 ? 'compact' : 'flexible',
        'response-field': false,
        callback: settle,
        'error-callback': () => {
          settle(null);
          return true; // Handled: Turnstile need not log it.
        },
        // It gets another token on its own.
        'expired-callback': working,
        'timeout-callback': working,
        'unsupported-callback': () => settle(null),
      });
    } catch {
      settle(null);
    }
    loading = false;
  }

  /** Asks for another token: the last one is spent. */
  function reset() {
    if (!widget) return void start();
    working();
    turnstile().reset(widget);
  }

  retry.addEventListener('click', reset);

  return {
    start,
    reset,
    /** The next token, for one use; `null` when there is none. @returns {Promise<string | null>} */
    take() {
      if (token) {
        const taken = token;
        token = null;
        spent = true;
        return Promise.resolve(taken);
      }
      if (!retry.hidden) return Promise.resolve(null);
      tell(note, text.verify_first);
      return new Promise((resolve) => {
        waiting.push(resolve);
        setTimeout(() => {
          // The next token is for who asks next.
          waiting = waiting.filter((other) => other !== resolve);
          resolve(null);
        }, WAIT_MS);
      });
    },
  };
}
