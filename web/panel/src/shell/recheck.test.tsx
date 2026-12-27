import { act, fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { address, button, heading, open } from '../test/open';
import {
  bea,
  DEMO,
  held,
  lost,
  LUNA,
  ok,
  refused,
  serve,
  session,
  signedOut,
} from '../test/server';

/** Somebody looks at the tab again. */
const look = () => fireEvent(document, new Event('visibilitychange'));

function restore(persisted: boolean) {
  fireEvent(window, Object.assign(new Event('pageshow'), { persisted }));
}

/** Lets the answers that are ready arrive. */
const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 20)));

async function openDemo(answers: Parameters<typeof serve>[0]) {
  const server = serve(answers);
  const user = open('/demo');
  await heading('Demo Barbershop');
  return { ...server, user, reads: () => server.sent('session').length };
}

afterEach(() => {
  vi.restoreAllMocks();
});

describe('looking at the panel again', () => {
  it('changes nothing, and leaves the focus, when all is the same', async () => {
    const { reads } = await openDemo({ 'GET session': ok(session(DEMO)) });
    button('Sign out').focus();
    look();
    await settle();
    expect(reads()).toBe(2);
    expect(button('Sign out')).toHaveFocus();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('shows who is signed in now', async () => {
    await openDemo({ 'GET session': [ok(session(DEMO)), ok(bea(DEMO))] });
    look();
    expect(await screen.findByRole('alert')).toHaveTextContent(
      /^This browser is now signed in as bea@mail\.example\.$/,
    );
    expect(screen.getByRole('banner')).toHaveTextContent('bea@mail.example');
  });

  it('closes the question that somebody else was asked', async () => {
    const { user } = await openDemo({ 'GET session': [ok(session(DEMO)), ok(bea(DEMO))] });
    await user.click(button('Sign out everywhere'));
    look();
    await screen.findByRole('alert');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('shows the businesses of now', async () => {
    await openDemo({ 'GET session': [ok(session(DEMO)), ok(session(DEMO, LUNA)), ok(session())] });
    look();
    expect(await screen.findByRole('link', { name: 'Switch business' })).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    look();
    expect(await heading('You have no business here')).toBeInTheDocument();
  });

  it('asks to sign in when the session ended, for the same address', async () => {
    await openDemo({ 'GET session': [ok(session(DEMO)), signedOut] });
    look();
    expect(await screen.findByLabelText('Email')).toHaveAccessibleDescription(
      /Your session ended\. Sign in again\./,
    );
    expect(address()).toBe('/demo');
  });

  it.each([lost, refused(503, 'temporarily_unavailable'), refused(500, 'internal_error')])(
    'does not show an outage (%#)',
    async (reply) => {
      const { reads } = await openDemo({ 'GET session': [ok(session(DEMO)), reply] });
      look();
      await settle();
      expect(reads()).toBe(2);
      expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('Demo Barbershop');
      expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    },
  );

  it('asks once at a time, and only while somebody looks', async () => {
    const { reply, release } = held(ok(session(DEMO)));
    const { reads } = await openDemo({ 'GET session': [ok(session(DEMO)), reply] });
    restore(false);
    const visible = vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden');
    look();
    expect(reads()).toBe(1);
    visible.mockReturnValue('visible');
    restore(true);
    look();
    expect(reads()).toBe(2);
    release();
    await settle();
    look();
    expect(reads()).toBe(3);
  });

  it('does not get in the way of signing out', async () => {
    const answer = held(signedOut);
    const signingOut = held(refused(503, 'temporarily_unavailable'));
    const { user, reads } = await openDemo({
      'GET session': [ok(session(DEMO)), answer.reply],
      'POST sign-out': signingOut.reply,
    });
    look();
    await user.click(button('Sign out'));
    look();
    expect(reads()).toBe(2);
    answer.release();
    await settle();
    expect(button('Signing out…')).toBeInTheDocument();
    signingOut.release();
    await waitFor(() => {
      expect(screen.getByRole('alert')).toHaveTextContent('The server is busy.');
    });
  });

  it('forgets an answer older than what was done since', async () => {
    const { reply, release } = held(ok(session(DEMO)));
    const { user } = await openDemo({
      'GET session': [ok(session(DEMO)), reply],
      'POST sign-out': ok({ signed_in: false }),
    });
    look();
    await user.click(button('Sign out'));
    await screen.findByLabelText('Email');
    release();
    await settle();
    expect(screen.getByLabelText('Email')).toBeInTheDocument();
  });
});
