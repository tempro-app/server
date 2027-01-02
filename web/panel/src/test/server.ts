// A server that answers what the test tells it to, in order.

import { vi } from 'vitest';

export const DEMO = { slug: 'demo', name: 'Demo Barbershop', role: 'owner', staff_id: null };
export const LUNA = { slug: 'luna', name: 'Luna Salon', role: 'professional', staff_id: null };

export const session = (...businesses: object[]) => ({ email: 'ana@mail.example', businesses });
/** Somebody else, who signed in from another tab. */
export const bea = (...businesses: object[]) => ({ email: 'bea@mail.example', businesses });

/** Not a real one: the tests check that nobody shows it. */
export const CHALLENGE = '0f'.repeat(32);
export const SENT = { challenge: CHALLENGE, expires_at: '2030-03-04T09:10:00Z' };

type Reply = () => Response | Promise<Response>;

export const ok =
  (body: unknown, status = 200): Reply =>
  () =>
    Response.json(body, { status });

export const refused =
  (status: number, code: string, headers: Record<string, string> = {}): Reply =>
  () =>
    Response.json({ error: { code, message: 'For developers.' } }, { status, headers });

export const signedOut = refused(401, 'not_signed_in');

/** The connection is lost. */
export const lost: Reply = () => Promise.reject(new TypeError('Failed to fetch'));

/** A reply that waits until the test lets it go. */
export function held(reply: Reply) {
  let release = () => {};
  const free = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { reply: () => free.then(reply), release };
}

/** `answers` has the replies of each `METHOD path`; the last one repeats. */
export function serve(answers: Record<string, Reply | Reply[]>) {
  const left = new Map(Object.entries(answers).map(([key, value]) => [key, [value].flat()]));
  const fetch = vi.fn((path: string, init: RequestInit = {}) => {
    const key = `${init.method ?? 'GET'} ${path.replace('/v1/panel/', '')}`;
    const replies = left.get(key) ?? [];
    const reply = replies.length > 1 ? replies.shift() : replies[0];
    if (!reply) throw new Error(`the test has no answer for ${key}`);
    return Promise.resolve(reply());
  });
  vi.stubGlobal('fetch', fetch);
  return {
    fetch,
    /** The bodies sent to a path. */
    sent: (path: string) =>
      fetch.mock.calls
        .filter(([to]) => to === `/v1/panel/${path}`)
        .map(([, init]) => (typeof init?.body === 'string' ? (JSON.parse(init.body) as unknown) : null)),
  };
}
