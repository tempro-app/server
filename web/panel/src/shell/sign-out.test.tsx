import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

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

const done = ok({ signed_in: false });

async function openSignedIn(answers: Parameters<typeof serve>[0]) {
  const server = serve({ 'GET session': [ok(session(DEMO)), signedOut], ...answers });
  const user = open();
  await heading('Demo Barbershop');
  return { ...server, user };
}

async function expectNote(note: string) {
  const input = await screen.findByLabelText('Email');
  expect(input).toHaveFocus();
  expect(input).toHaveAccessibleDescription(new RegExp(note));
  expect(input).toHaveValue('');
}

describe('signing out here', () => {
  it('ends the session once and forgets the address', async () => {
    const { reply, release } = held(done);
    const { user, sent } = await openSignedIn({ 'POST sign-out': reply });
    await user.dblClick(button('Sign out'));
    await user.click(button('Signing out…'));
    await user.click(button('Sign out everywhere'));
    release();
    await expectNote('You signed out\\.');
    expect(sent('sign-out')).toHaveLength(1);
    expect(address()).toBe('/');
  });

  it('is done when the answer is lost but there is no session', async () => {
    const { user } = await openSignedIn({ 'POST sign-out': lost });
    await user.click(button('Sign out'));
    await expectNote('You signed out\\.');
  });

  it.each([
    [refused(500, 'outcome_unknown'), 'We could not confirm that you signed out.'],
    [refused(503, 'temporarily_unavailable'), 'The server is busy.'],
    [refused(429, 'rate_limited', { 'Retry-After': '6' }), 'in 6 seconds'],
    [lost, 'No connection'],
  ])('never looks done when it may not be (%#)', async (reply, message) => {
    const { user } = await openSignedIn({
      'GET session': ok(session(DEMO)),
      'POST sign-out': [reply, done],
    });
    await user.click(button('Sign out'));
    expect(await screen.findByRole('alert')).toHaveTextContent(message);
    expect(screen.getByRole('heading', { level: 1 })).toHaveTextContent('Demo Barbershop');
    await user.click(button('Sign out'));
    await expectNote('You signed out\\.');
  });
});

it('goes on when another page is opened meanwhile', async () => {
  const { reply, release } = held(refused(503, 'temporarily_unavailable'));
  serve({ 'GET session': ok(session(DEMO, LUNA)), 'POST sign-out': reply });
  const user = open('/demo');
  await heading('Demo Barbershop');
  await user.click(button('Sign out'));
  await user.click(screen.getByRole('link', { name: 'Switch business' }));
  await heading('Choose a business');
  expect(button('Signing out…')).toBeInTheDocument();
  release();
  expect(await screen.findByRole('alert')).toHaveTextContent('The server is busy.');
});

describe('signing out everywhere', () => {
  /** The session is read when the page opens and again before signing out. */
  const known = [ok(session(DEMO)), ok(session(DEMO))];

  async function ask(answers: Parameters<typeof serve>[0]) {
    const opened = await openSignedIn({ 'GET session': [...known, signedOut], ...answers });
    await opened.user.click(button('Sign out everywhere'));
    const dialog = screen.getByRole('dialog', { name: 'Sign out on every device?' });
    const confirm = () =>
      opened.user.click(within(dialog).getByRole('button', { name: 'Sign out everywhere' }));
    return { ...opened, dialog, confirm };
  }

  it('asks first, and can be cancelled', async () => {
    const { user, dialog, sent } = await ask({});
    await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(sent('sign-out/everywhere')).toEqual([]);
  });

  it('ends every session', async () => {
    const { confirm } = await ask({ 'POST sign-out/everywhere': done });
    await confirm();
    await expectNote('You signed out on every device\\.');
  });

  it('does not claim it when the session had ended', async () => {
    const { confirm } = await ask({ 'POST sign-out/everywhere': signedOut });
    await confirm();
    await expectNote('Your session had already ended, so your other devices were not');
  });

  it('does not claim it either when that is known before asking', async () => {
    const { confirm, sent } = await ask({ 'GET session': [ok(session(DEMO)), signedOut] });
    await confirm();
    await expectNote('Your session had already ended, so your other devices were not');
    expect(sent('sign-out/everywhere')).toEqual([]);
  });

  it.each([
    [[signedOut], [lost]],
    [[ok(session(DEMO))], [lost, signedOut]],
  ])('stays in doubt after an answer was lost (%#)', async (later, replies) => {
    const { confirm, dialog } = await ask({
      'GET session': [...known, lost, ...later],
      'POST sign-out/everywhere': replies,
    });
    await confirm();
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('No connection');
    await confirm();
    await expectNote('we could not confirm it for your other devices');
  });

  it('leaves alone somebody else who signed in from another tab', async () => {
    const { confirm, sent } = await ask({
      'GET session': [ok(session(DEMO)), ok(bea(LUNA, DEMO))],
    });
    await confirm();
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'This browser is now signed in as bea@mail.example. We did not sign out that session.',
    );
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(screen.getByRole('banner')).toHaveTextContent('bea@mail.example');
    expect(await heading('Demo Barbershop')).toHaveFocus();
    expect(sent('sign-out/everywhere')).toEqual([]);
  });

  it('is not sent when nobody knows whose session it is', async () => {
    const { confirm, dialog, sent } = await ask({ 'GET session': [ok(session(DEMO)), lost] });
    await confirm();
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('No connection');
    expect(sent('sign-out/everywhere')).toEqual([]);
  });

  it('does not claim it when the answer is lost', async () => {
    const { confirm } = await ask({ 'POST sign-out/everywhere': lost });
    await confirm();
    await expectNote('we could not confirm it for your other devices');
  });

  it('shows a failure beside the question', async () => {
    const { confirm, dialog, user } = await ask({
      'POST sign-out/everywhere': refused(503, 'temporarily_unavailable'),
    });
    await confirm();
    expect(await within(dialog).findByRole('alert')).toHaveTextContent('The server is busy.');
    await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));
    await waitFor(() => {
      expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    });
  });

  it('cannot be closed while it is under way', async () => {
    const { reply, release } = held(done);
    const { confirm, dialog, user } = await ask({ 'POST sign-out/everywhere': reply });
    await confirm();
    await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));
    expect(dialog).toHaveAttribute('open');
    const escape = new Event('cancel', { cancelable: true });
    dialog.dispatchEvent(escape);
    expect(escape.defaultPrevented).toBe(true);
    release();
    await expectNote('You signed out on every device');
  });
});
