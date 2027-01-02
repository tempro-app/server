import { cleanup, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { button, heading, open } from '../test/open';
import {
  CHALLENGE,
  DEMO,
  lost,
  ok,
  refused,
  SENT,
  serve,
  session,
  signedOut,
} from '../test/server';

const EMAIL = 'ana@mail.example';
const sent = ok(SENT, 202);

const typeEmail = async (user: ReturnType<typeof open>) => {
  await user.type(await screen.findByLabelText('Email'), `${EMAIL}{Enter}`);
  return screen.findByLabelText('6-digit code');
};

/** Asks for a code. */
async function ask(answers: Parameters<typeof serve>[0] = {}) {
  const server = serve({ 'GET session': signedOut, 'POST sign-in/code': sent, ...answers });
  const user = open();
  return { ...server, user, input: await typeEmail(user) };
}

/** The page starts again, with what the tab had stored. */
function reload(answers: Parameters<typeof serve>[0] = {}) {
  cleanup();
  const server = serve({ 'GET session': signedOut, ...answers });
  return { ...server, user: open() };
}

const expectNothingStored = () =>
  waitFor(() => {
    expect(sessionStorage).toHaveLength(0);
  });

afterEach(() => {
  vi.restoreAllMocks();
});

describe('a reload before writing the code', () => {
  it('goes on with the same attempt', async () => {
    await ask();
    const { user, sent } = reload({ 'POST sign-in': ok(session(DEMO)) });
    const input = await screen.findByLabelText('6-digit code');
    expect(input).toHaveFocus();
    expect(input).toHaveValue('');
    expect(input).toHaveAccessibleDescription(/If ana@mail\.example .* keep it open/);
    await user.type(input, '012345{Enter}');
    await heading('Demo Barbershop');
    expect(sent('sign-in')).toEqual([{ challenge: CHALLENGE, code: '012345' }]);
    await expectNothingStored();
  });

  it('also after a wrong code, and after an outage', async () => {
    const { user, input } = await ask({ 'POST sign-in': refused(422, 'invalid_sign_in_code') });
    await user.type(input, '111111{Enter}');
    await screen.findByRole('alert');
    const again = reload({ 'GET session': [lost, signedOut] });
    await heading('The panel is not available');
    await again.user.click(button('Try again'));
    expect(await screen.findByLabelText('6-digit code')).toBeInTheDocument();
  });

  it('uses the newest one', async () => {
    const other = { ...SENT, challenge: 'aa'.repeat(32) };
    const { user } = await ask({ 'POST sign-in/code': [sent, ok(other, 202)] });
    await user.click(button('Send another code'));
    await screen.findByText(/Only the newest one works/);
    const { sent: sentLater, user: later } = reload({ 'POST sign-in': ok(session(DEMO)) });
    await later.type(await screen.findByLabelText('6-digit code'), '012345{Enter}');
    await heading('Demo Barbershop');
    expect(sentLater('sign-in')).toEqual([{ challenge: other.challenge, code: '012345' }]);
  });
});

describe('the stored attempt is removed', () => {
  it('when the email is changed', async () => {
    const { user } = await ask();
    await user.click(button('Change email'));
    await expectNothingStored();
    reload();
    expect(await screen.findByLabelText('Email')).toBeInTheDocument();
  });

  it('when a sign-in in doubt turns out well', async () => {
    const { user, input } = await ask({
      'GET session': [signedOut, ok(session(DEMO))],
      'POST sign-in': lost,
    });
    await user.type(input, '012345{Enter}');
    await heading('Demo Barbershop');
    await expectNothingStored();
  });

  it('when there is a session on load', async () => {
    await ask();
    reload({ 'GET session': ok(session(DEMO)) });
    await heading('Demo Barbershop');
    await expectNothingStored();
  });

  it('when signing out, whatever put it there', async () => {
    await ask();
    const key = sessionStorage.key(0) ?? '';
    const value = sessionStorage.getItem(key) ?? '';
    const { user } = reload({
      'GET session': ok(session(DEMO)),
      'POST sign-out': ok({ signed_in: false }),
    });
    await heading('Demo Barbershop');
    await expectNothingStored();
    sessionStorage.setItem(key, value);
    await user.click(button('Sign out'));
    expect(await screen.findByLabelText('Email')).toBeInTheDocument();
    expect(sessionStorage).toHaveLength(0);
  });

  it('when it expires while the server does not answer', async () => {
    await ask();
    vi.useFakeTimers({ shouldAdvanceTime: true });
    try {
      reload({ 'GET session': lost });
      await heading('The panel is not available');
      vi.advanceTimersByTime(10 * 60_000);
      expect(sessionStorage).toHaveLength(0);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('without a storage', () => {
  it.each([
    ['blocked', () => vi.spyOn(window, 'sessionStorage', 'get').mockImplementation(refuse)],
    ['full', () => vi.spyOn(Storage.prototype, 'setItem').mockImplementation(refuse)],
  ])('signing in works as long as the page stays: %s', async (_, block) => {
    block();
    const { user, input } = await ask({ 'POST sign-in': ok(session(DEMO)) });
    await user.type(input, '012345{Enter}');
    expect(await heading('Demo Barbershop')).toBeInTheDocument();
  });

  it('a device with its clock ahead can sign in all the same', async () => {
    const past = { ...SENT, expires_at: '2020-01-01T00:00:00Z' };
    const { user, input } = await ask({
      'POST sign-in/code': ok(past, 202),
      'POST sign-in': ok(session(DEMO)),
    });
    expect(sessionStorage).toHaveLength(0);
    await user.type(input, '012345{Enter}');
    expect(await heading('Demo Barbershop')).toBeInTheDocument();
  });
});

function refuse(): never {
  throw new DOMException('no', 'SecurityError');
}
