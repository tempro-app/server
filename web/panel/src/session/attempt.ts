// The attempt to sign in that waits for its code. Phones may reload a page
// while its user reads the email, so it is kept in the storage of the tab. It
// opens nothing without the code, which is never stored.

import { isObject } from '../api/client';

export interface Attempt {
  readonly email: string;
  /** A secret of this browser: never to be shown, logged or put in an address. */
  readonly challenge: string;
  readonly expires_at: string;
}

const KEY = 'tempro.sign-in';
/** What a code lasts in the server. */
const LONGEST_MS = 10 * 60_000;

let expiry: ReturnType<typeof setTimeout> | undefined;

export function forgetAttempt() {
  clearTimeout(expiry);
  try {
    sessionStorage.removeItem(KEY);
  } catch {
    // Blocked: then there is nothing to remove either.
  }
}

/**
 * Stores it until it expires, in place of any other. The date is that of the
 * server, but never more than 10 minutes from now for this device: a clock that
 * is behind does not keep it longer. With one that is ahead by more than that
 * it has expired already and is not stored. Only a reload notices: whoever has
 * the page open signs in with what is in memory, and the server has the last
 * word about the time.
 */
export function keepAttempt(attempt: Attempt) {
  forgetAttempt();
  const now = Date.now();
  const left = Math.min(Date.parse(attempt.expires_at) - now, LONGEST_MS);
  // Also when the date is not one.
  if (!(left > 0)) return;
  const expires_at = new Date(now + left).toISOString();
  try {
    sessionStorage.setItem(KEY, JSON.stringify({ ...attempt, expires_at }));
  } catch {
    return; // Blocked or full: it lives as long as the page.
  }
  expiry = setTimeout(forgetAttempt, left);
}

const isAttempt = (value: unknown): value is Attempt =>
  isObject(value) &&
  typeof value.email === 'string' &&
  typeof value.challenge === 'string' &&
  /^[0-9a-f]{64}$/.test(value.challenge) &&
  typeof value.expires_at === 'string';

function stored(): Attempt | null {
  try {
    const found: unknown = JSON.parse(sessionStorage.getItem(KEY) ?? 'null');
    return isAttempt(found) ? found : null;
  } catch {
    return null; // Blocked, or edited by hand.
  }
}

/** The one that is stored, if it is still good. Anything else is removed. */
export function recallAttempt(): Attempt | null {
  const found = stored();
  // Storing it again checks the date and sets when to remove it.
  if (found) keepAttempt(found);
  else forgetAttempt();
  return stored();
}
