import { describe, expect, it, vi } from 'vitest';

import { CHALLENGE, DEMO, lost, ok, refused, SENT, serve, session } from '../test/server';
import { ApiError } from './client';
import { readSession, requestCode, sessionNow, signIn, signOut, signOutEverywhere } from './panel';

async function failure(request: Promise<unknown>) {
  const error = await request.then(
    () => null,
    (error: unknown) => error,
  );
  if (!(error instanceof ApiError)) throw new Error('it did not fail as expected');
  return error;
}

describe('requests', () => {
  it('reads the session without a body', async () => {
    const { fetch } = serve({ 'GET session': ok(session(DEMO)) });
    await expect(readSession()).resolves.toEqual(session(DEMO));
    const [path, init] = fetch.mock.calls[0] ?? [];
    expect(path).toBe('/v1/panel/session');
    expect(init).toMatchObject({ cache: 'no-store', credentials: 'same-origin' });
    expect(init?.body).toBeUndefined();
  });

  it('declares JSON in every change, also in those without content', async () => {
    const { fetch, sent } = serve({
      'POST sign-in/code': ok(SENT, 202),
      'POST sign-in': ok(session(DEMO)),
      'POST sign-out': ok({ signed_in: false }),
      'POST sign-out/everywhere': ok({ signed_in: false }),
    });
    await expect(requestCode('ana@mail.example')).resolves.toEqual(SENT);
    await signIn(CHALLENGE, '012345');
    await signOut();
    await signOutEverywhere();
    expect(sent('sign-in/code')).toEqual([{ email: 'ana@mail.example' }]);
    expect(sent('sign-in')).toEqual([{ challenge: CHALLENGE, code: '012345' }]);
    expect(sent('sign-out')).toEqual([{}]);
    for (const [path, init] of fetch.mock.calls) {
      expect(init?.headers).toEqual({ 'Content-Type': 'application/json' });
      expect(path).not.toContain(CHALLENGE);
    }
  });
});

describe('failures', () => {
  it('keeps the code of the contract and when to try again', async () => {
    serve({ 'POST sign-in/code': refused(429, 'too_many_codes', { 'Retry-After': '120' }) });
    const error = await failure(requestCode('ana@mail.example'));
    expect(error).toMatchObject({ code: 'too_many_codes', wait: 120, uncertain: false });
  });

  it.each([
    [refused(500, 'outcome_unknown'), 'outcome_unknown', true],
    [refused(500, 'internal_error'), 'internal_error', true],
    [refused(503, 'temporarily_unavailable'), 'temporarily_unavailable', false],
    [refused(503, 'sign_in_unavailable'), 'sign_in_unavailable', false],
    [refused(422, 'invalid_sign_in_code'), 'invalid_sign_in_code', false],
    [refused(418, 'something_new'), 'internal_error', false],
    [lost, 'network', true],
    // A proxy answers for the server.
    [() => new Response('<h1>Bad gateway</h1>', { status: 502 }), 'internal_error', true],
    [() => new Response('<h1>Welcome</h1>'), 'internal_error', true],
    [ok({ email: 'ana@mail.example' }), 'internal_error', true],
    [ok(session({ ...DEMO, role: 'king' })), 'internal_error', true],
    [ok(null), 'internal_error', true],
  ])('tells whether it may have been done (%#)', async (reply, code, uncertain) => {
    serve({ 'POST sign-in': reply });
    await expect(failure(signIn(CHALLENGE, '012345'))).resolves.toMatchObject({ code, uncertain });
  });

  it('does not accept a sent code without its challenge', async () => {
    serve({ 'POST sign-in/code': ok({}, 202) });
    await expect(failure(requestCode('a@b.example'))).resolves.toMatchObject({ uncertain: true });
  });

  it('gives up when the server does not answer', async () => {
    const expired = new AbortController();
    const timeout = vi.spyOn(AbortSignal, 'timeout').mockReturnValue(expired.signal);
    vi.stubGlobal('fetch', (_: string, { signal }: RequestInit) => {
      return new Promise((_, reject) => {
        signal?.addEventListener('abort', () => {
          reject(new DOMException('late', 'TimeoutError'));
        });
      });
    });
    const waiting = failure(readSession());
    expired.abort();
    await expect(waiting).resolves.toMatchObject({ code: 'network' });
    timeout.mockRestore();
  });
});

describe('sessionNow', () => {
  it('tells no session from not knowing', async () => {
    serve({
      'GET session': [ok(session(DEMO)), refused(401, 'not_signed_in'), lost],
    });
    await expect(sessionNow()).resolves.toEqual(session(DEMO));
    await expect(sessionNow()).resolves.toBeNull();
    await expect(sessionNow()).resolves.toBe('unknown');
  });
});
