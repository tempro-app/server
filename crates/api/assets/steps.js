// One step of the page at a time, each an entry of the browser history, so
// "back" goes one step back.

import { $, alertUser } from './dom.js';

/**
 * @param {string[]} names the sections `#step-…`, the first one is the start
 * @param {(step: string) => boolean} possible whether a step of the history
 *   still makes sense
 * @param {(step: string) => void} entered
 */
export function createSteps(names, possible, entered) {
  let current = '';
  /** @type {(() => void) | null} */
  let arrived = null;

  /** @param {string} step @param {boolean} focus */
  function show(step, focus = true) {
    current = step;
    for (const name of names) $(`step-${name}`).hidden = name !== step;
    alertUser(null);
    if (focus) {
      scrollTo(0, 0);
      $(`title-${step}`).focus({ preventScroll: true });
    }
    entered(step);
    arrived?.();
    arrived = null;
  }

  addEventListener('popstate', (event) => {
    // A new fragment is not a step.
    if (event.state === null) return;
    const step = event.state.step;
    show(names.includes(step) && possible(step) ? step : (names[0] ?? ''));
  });
  for (const back of document.querySelectorAll('.back, .back-button')) {
    back.addEventListener('click', () => history.back());
  }

  return {
    get current() {
      return current;
    },
    /** @param {string} step */
    go(step) {
      history.pushState({ step }, '');
      show(step);
    },
    /**
     * Returns from the step after `step`, then does something there.
     * @param {string} step
     * @param {() => void} then
     */
    back(step, then) {
      if (current === step) return then();
      arrived = then;
      history.back();
    },
    /** Shows a step in the place of the current one. @param {string} step @param {boolean} focus */
    replace(step, focus = true) {
      history.replaceState({ step }, '');
      show(step, focus);
    },
  };
}
