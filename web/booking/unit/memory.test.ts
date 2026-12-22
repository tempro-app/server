import { afterEach, beforeEach, expect, test, vi } from 'vitest';

import { createAttempt, uuid } from '../../../crates/api/assets/api.js';
import type { Booking } from '../../../crates/api/assets/dom.js';
import { openStore } from '../../../crates/api/assets/store.js';

const NOW = Date.parse('2030-01-01T00:00:00Z');
const token = (digit: string) => digit.repeat(64);

function storage() {
  const items = new Map<string, string>();
  return {
    getItem: (name: string) => items.get(name) ?? null,
    setItem: (name: string, value: string) => void items.set(name, value),
    removeItem: (name: string) => void items.delete(name),
    items,
  };
}

const booking = (id: string, start: string, status: Booking['status'] = 'confirmed'): Booking => ({
  id,
  status,
  start,
  end: start.replace(':00:', ':30:'),
  service: {
    id: 's',
    name: 'Haircut',
    duration_minutes: 30,
    price: { amount_minor: 1500, currency: 'EUR' },
  },
  staff: { id: 'm', name: 'Marta' },
  customer: { name: 'Ana', phone: '+34600111222', email: null },
  manage_token_expires_at: new Date(Date.parse(start) + 7 * 86_400_000).toISOString(),
});

let local = storage();
beforeEach(() => {
  local = storage();
  vi.stubGlobal('localStorage', local);
  vi.stubGlobal('sessionStorage', storage());
});
afterEach(() => vi.unstubAllGlobals());

const open = (now = NOW) => openStore('demo', () => now);

test('upcoming bookings come back, the next one first', () => {
  const store = open();
  store.keep(booking('b', '2030-01-09T10:00:00Z'), token('b'));
  store.keep(booking('a', '2030-01-05T10:00:00Z'), token('a'));
  expect(open().upcoming().map((b) => b.id)).toEqual(['a', 'b']);
  expect(open().tokenOf('b')).toBe(token('b'));
  // Moved, not added.
  store.keep(booking('a', '2030-01-10T10:00:00Z'), token('a'));
  expect(open().upcoming().map((b) => b.id)).toEqual(['b', 'a']);
  expect(openStore('other').read().bookings).toEqual([]);
});

test('cancelled, refused and expired bookings are forgotten', () => {
  const store = open();
  for (const id of ['a', 'b', 'c']) store.keep(booking(id, '2030-01-05T10:00:00Z'), token(id));
  store.keep(booking('a', '2030-01-05T10:00:00Z', 'cancelled'), token('a'));
  store.drop(token('b'));
  expect(store.read().bookings.map((b) => b.id)).toEqual(['c']);
  // Past, but its link still works.
  const past = open(Date.parse('2030-01-06T00:00:00Z'));
  expect(past.upcoming()).toEqual([]);
  expect(past.tokenOf('c')).toBe(token('c'));
  open(Date.parse('2030-01-13T00:00:00Z'));
  expect(local.items.size).toBe(0);
});

test('nothing stays after forgetting', () => {
  const store = open();
  store.keep(booking('a', '2030-01-05T10:00:00Z'), token('a'));
  store.keepCustomer({ name: 'Ana', phone: '+34600111222', email: '' });
  store.forget();
  expect(local.items.size).toBe(0);
});

test('a corrupt or blocked storage is an empty one', () => {
  for (const corrupt of [
    '{', '7', '[]', 'null', '{"bookings":7,"customer":[]}', '{"bookings":[null,1,{"token":"x"}]}',
  ]) {
    local.items.set('tempro:demo', corrupt);
    expect(open().read()).toEqual({ bookings: [], customer: null });
  }
  const refuse = () => {
    throw new DOMException('denied', 'SecurityError');
  };
  vi.stubGlobal('localStorage', { getItem: refuse, setItem: refuse, removeItem: refuse });
  const store = open();
  store.keep(booking('a', '2030-01-05T10:00:00Z'), token('a'));
  expect(store.upcoming()).toEqual([]);
});

test('a key is kept for the same content until it succeeds', () => {
  const attempt = createAttempt('x');
  const first = attempt.key({ start: 1 });
  expect(attempt.key({ start: 1 })).toBe(first);
  // Also after a reload of the page.
  expect(createAttempt('x').key({ start: 1 })).toBe(first);
  const second = attempt.key({ start: 2 });
  expect(second).not.toBe(first);
  attempt.done();
  expect(attempt.key({ start: 2 })).not.toBe(second);
});

test('content that may have been carried out is known until that is settled', () => {
  const attempt = createAttempt('x');
  expect(attempt.exists()).toBe(false);
  const key = attempt.key({ start: 1 });
  expect(attempt.exists()).toBe(true);
  expect(attempt.unsure()).toBeNull();
  attempt.doubt(true);
  expect(createAttempt('x').unsure()).toEqual({ start: 1 });
  expect(attempt.key({ start: 1 })).toBe(key);
  expect(attempt.unsure()).toEqual({ start: 1 });
  attempt.doubt(false);
  expect(createAttempt('x').unsure()).toBeNull();
  attempt.done();
  expect(createAttempt('x').exists()).toBe(false);
});

test('a key is too old before the server forgets it', () => {
  const HOUR = 3_600_000;
  vi.useFakeTimers({ now: NOW });
  const attempt = createAttempt('x');
  const key = attempt.key(1);
  vi.setSystemTime(NOW + 22 * HOUR);
  expect(attempt.old()).toBe(false);
  expect(attempt.key(1)).toBe(key);
  vi.setSystemTime(NOW + 23 * HOUR);
  expect(createAttempt('x').old()).toBe(true);
  expect(attempt.key(1)).not.toBe(key);
  expect(attempt.old()).toBe(false);
  for (const at of [undefined, null, 'x', NOW + 99 * HOUR]) {
    sessionStorage.setItem('x', JSON.stringify({ what: 1, key, unsure: true, at }));
    expect(createAttempt('x').old(), String(at)).toBe(true);
  }
  vi.useRealTimers();
});

test('identifiers are random UUIDs', () => {
  const ids = Array.from({ length: 100 }, uuid);
  expect(new Set(ids).size).toBe(100);
  for (const id of ids) {
    expect(id).toMatch(/^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  }
});
