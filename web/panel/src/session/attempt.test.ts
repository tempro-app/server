import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { CHALLENGE } from '../test/server';
import { forgetAttempt, keepAttempt, recallAttempt } from './attempt';

const NOW = Date.parse('2030-03-04T09:00:00Z');
const MINUTE = 60_000;
const at = (minutes: number) => new Date(NOW + minutes * MINUTE).toISOString();
const attempt = (minutes = 10) => ({
  email: 'ana@mail.example',
  challenge: CHALLENGE,
  expires_at: at(minutes),
});

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
});
afterEach(() => {
  forgetAttempt();
  vi.useRealTimers();
});

describe('the attempt to sign in', () => {
  it('is kept for this tab only, one at a time', () => {
    keepAttempt(attempt());
    expect(recallAttempt()).toEqual(attempt());
    const other = { ...attempt(), challenge: 'aa'.repeat(32) };
    keepAttempt(other);
    expect(recallAttempt()).toEqual(other);
    expect([sessionStorage.length, localStorage.length]).toEqual([1, 0]);
    forgetAttempt();
    expect(recallAttempt()).toBeNull();
    expect(sessionStorage).toHaveLength(0);
  });

  it('leaves the storage when it expires with the page open', () => {
    keepAttempt(attempt());
    vi.advanceTimersByTime(10 * MINUTE - 1);
    expect(sessionStorage).toHaveLength(1);
    vi.advanceTimersByTime(1);
    expect(sessionStorage).toHaveLength(0);
  });

  it('expires as well after a reload', () => {
    keepAttempt(attempt());
    const key = sessionStorage.key(0) ?? '';
    const stored = sessionStorage.getItem(key) ?? '';
    forgetAttempt();
    sessionStorage.setItem(key, stored);
    vi.setSystemTime(NOW + 6 * MINUTE);
    expect(recallAttempt()).toEqual(attempt());
    vi.advanceTimersByTime(4 * MINUTE);
    expect(sessionStorage).toHaveLength(0);
  });

  it('is not extended by the time of the one before', () => {
    keepAttempt(attempt(1));
    keepAttempt(attempt(10));
    vi.advanceTimersByTime(MINUTE);
    expect(sessionStorage).toHaveLength(1);
  });

  it('lasts 10 minutes with a clock that is behind', () => {
    keepAttempt(attempt(120));
    expect(recallAttempt()?.expires_at).toBe(at(10));
    vi.advanceTimersByTime(10 * MINUTE);
    expect(sessionStorage).toHaveLength(0);
  });

  it('is not stored with a clock that is ahead, nor without a date', () => {
    keepAttempt(attempt());
    keepAttempt(attempt(-50));
    expect(sessionStorage).toHaveLength(0);
    keepAttempt({ ...attempt(), expires_at: 'soon' });
    expect(sessionStorage).toHaveLength(0);
  });

  it.each([
    ['expired', JSON.stringify(attempt(0))],
    ['not JSON', '{'],
    ['null', 'null'],
    ['without an email', JSON.stringify({ ...attempt(), email: undefined })],
    ['a short challenge', JSON.stringify({ ...attempt(), challenge: 'ab12' })],
    ['a challenge that is no text', JSON.stringify({ ...attempt(), challenge: 7 })],
    ['a challenge that is not hexadecimal', JSON.stringify({ ...attempt(), challenge: 'zz'.repeat(32) })],
    ['a bad date', JSON.stringify({ ...attempt(), expires_at: 'soon' })],
    ['a date that is no text', JSON.stringify({ ...attempt(), expires_at: NOW + MINUTE })],
  ])('is removed and ignored when it is %s', (_, stored) => {
    keepAttempt(attempt());
    const [key = ''] = Object.keys(sessionStorage);
    sessionStorage.setItem(key, stored);
    expect(recallAttempt()).toBeNull();
    expect(sessionStorage).toHaveLength(0);
  });
});
