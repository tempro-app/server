import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

import { address, button, heading, open } from '../test/open';
import {
  bea,
  CHALLENGE,
  DEMO,
  held,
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
const wrong = refused(422, 'invalid_sign_in_code');

/** Up to the screen that asks for the code. */
async function askForCode(answers: Parameters<typeof serve>[0], path = '/') {
  const server = serve({ 'GET session': signedOut, 'POST sign-in/code': sent, ...answers });
  const user = open(path);
  await user.type(await screen.findByLabelText('Email'), `${EMAIL}{Enter}`);
  const input = await screen.findByLabelText('6-digit code');
  return { ...server, user, input };
}

describe('the email', () => {
  it('is sent once, however often the button is pressed', async () => {
    const { reply, release } = held(sent);
    const server = serve({ 'GET session': signedOut, 'POST sign-in/code': reply });
    const user = open();
    await user.type(await screen.findByLabelText('Email'), `  ${EMAIL} `);
    await user.dblClick(button('Send code'));
    await user.keyboard('{Enter}');
    expect(button('Sending…')).toHaveFocus();
    release();
    await screen.findByLabelText('6-digit code');
    expect(server.sent('sign-in/code')).toEqual([{ email: EMAIL }]);
  });

  it('is asked for when it is missing', async () => {
    const { sent } = serve({ 'GET session': signedOut });
    const user = open();
    await user.click(await screen.findByRole('button', { name: 'Send code' }));
    const input = screen.getByLabelText('Email');
    expect(input).toBeInvalid();
    expect(input).toHaveFocus();
    expect(input).toHaveAccessibleDescription(/Enter your email address\./);
    expect(sent('sign-in/code')).toEqual([]);
  });

  it('is corrected when the server refuses it', async () => {
    serve({
      'GET session': signedOut,
      'POST sign-in/code': [refused(422, 'invalid_email'), sent],
    });
    const user = open();
    const input = await screen.findByLabelText('Email');
    await user.type(input, 'ana@{Enter}');
    expect(await screen.findByRole('alert')).toHaveTextContent('Check the email address.');
    expect(input).toHaveFocus();
    expect(input).toBeInvalid();
    await user.type(input, 'mail.example{Enter}');
    expect(await screen.findByLabelText('6-digit code')).toBeInTheDocument();
  });

  it.each([
    [refused(429, 'too_many_codes', { 'Retry-After': '1800' }), 'another one in 30 minutes.'],
    [refused(429, 'rate_limited', { 'Retry-After': '6' }), 'Try again in 6 seconds.'],
    [refused(503, 'sign_in_unavailable'), 'cannot send emails'],
    [refused(503, 'temporarily_unavailable'), 'The server is busy.'],
    [refused(500, 'outcome_unknown'), 'may have been sent, but it will not work here'],
    [refused(403, 'cross_site_request'), 'did not accept this page'],
    [refused(500, 'internal_error'), 'may have been sent, but it will not work here'],
    [lost, 'may have been sent, but it will not work here'],
  ])('stays when no code can be sent (%#)', async (reply, message) => {
    serve({ 'GET session': signedOut, 'POST sign-in/code': reply });
    const user = open();
    const input = await screen.findByLabelText('Email');
    await user.type(input, `${EMAIL}{Enter}`);
    expect(await screen.findByRole('alert')).toHaveTextContent(message);
    expect(input).toHaveValue(EMAIL);
    expect(input).toBeValid();
    // Going back to the input would open the keyboard of a phone.
    await user.click(button('Send code'));
    expect(button('Send code')).toHaveFocus();
  });
});

describe('the code', () => {
  it('says where it went without telling whether the email is a member', async () => {
    const { input } = await askForCode({});
    expect(input).toHaveFocus();
    expect(input).toHaveAccessibleDescription(
      /If ana@mail\.example belongs to a member, a code is on its way\. It lasts 10 minutes/,
    );
    expect(input).toHaveAttribute('inputmode', 'numeric');
    expect(input).toHaveAttribute('autocomplete', 'one-time-code');
  });

  it('keeps leading zeros and accepts one pasted with spaces', async () => {
    const { input, user, sent } = await askForCode({ 'POST sign-in': ok(session(DEMO)) });
    await user.click(input);
    await user.paste(' 012 345\n');
    expect(input).toHaveValue('012345');
    await user.keyboard('{Enter}');
    expect(await heading('Demo Barbershop')).toHaveFocus();
    expect(sent('sign-in')).toEqual([{ challenge: CHALLENGE, code: '012345' }]);
  });

  it('goes to the address that was opened', async () => {
    const { input, user } = await askForCode({ 'POST sign-in': ok(session(DEMO)) }, '/demo');
    await user.type(input, '012345{Enter}');
    await heading('Demo Barbershop');
    expect(address()).toBe('/demo');
  });

  it.each(['', '01234', '0123456'])('is not sent as %j', async (code) => {
    const { input, user, sent } = await askForCode({});
    await user.click(input);
    await user.paste(code);
    await user.click(button('Sign in'));
    expect(screen.getByRole('alert')).toHaveTextContent('Enter the 6 digits of the code.');
    expect(input).toBeInvalid();
    expect(input).toHaveFocus();
    expect(sent('sign-in')).toEqual([]);
  });

  it('can be corrected, and is sent once', async () => {
    const { reply, release } = held(ok(session(DEMO)));
    const { input, user, sent } = await askForCode({ 'POST sign-in': [wrong, reply] });
    await user.type(input, '111111{Enter}');
    expect(await screen.findByRole('alert')).toHaveTextContent('That code does not work.');
    expect(input).toHaveFocus();
    expect(input).toHaveAccessibleDescription(/That code does not work/);
    await user.clear(input);
    await user.type(input, '012345{Enter}{Enter}');
    await user.click(button('Send another code'));
    await user.click(button('Signing in…'));
    release();
    await heading('Demo Barbershop');
    expect(sent('sign-in')).toHaveLength(2);
    expect(sent('sign-in/code')).toHaveLength(1);
  });

  it('is replaced by asking for another', async () => {
    const other = { ...SENT, challenge: 'aa'.repeat(32) };
    const { input, user, sent } = await askForCode({
      'POST sign-in/code': [ok(SENT, 202), ok(other, 202)],
      'POST sign-in': ok(session(DEMO)),
    });
    // There before its text: otherwise it is not announced.
    expect(screen.getByRole('status')).toBeEmptyDOMElement();
    await user.type(input, '111111');
    await user.click(button('Send another code'));
    await waitFor(() => {
      expect(screen.getByRole('status')).toHaveTextContent('Only the newest one works.');
    });
    expect(input).toHaveValue('');
    expect(input).toHaveFocus();
    await user.type(input, '012345{Enter}');
    await heading('Demo Barbershop');
    expect(sent('sign-in')).toEqual([{ challenge: other.challenge, code: '012345' }]);
  });

  it('stays when another one cannot be sent', async () => {
    const { input, user } = await askForCode({
      'POST sign-in/code': [sent, refused(429, 'too_many_codes', { 'Retry-After': '1800' })],
    });
    await user.type(input, '0123');
    await user.click(button('Send another code'));
    expect(await screen.findByRole('alert')).toHaveTextContent('in 30 minutes.');
    expect(input).toHaveValue('0123');
    expect(input).toBeValid();
  });

  it('allows changing the email', async () => {
    const { user } = await askForCode({});
    await user.click(button('Change email'));
    const input = screen.getByLabelText('Email');
    expect(input).toHaveValue(EMAIL);
    expect(input).toHaveFocus();
  });

  it('shows the challenge nowhere, and stores it without the code', async () => {
    const { input, user } = await askForCode({ 'POST sign-in': wrong });
    await user.type(input, '987654{Enter}');
    await screen.findByRole('alert');
    expect(document.documentElement.outerHTML).not.toContain(CHALLENGE);
    expect(address()).toBe('/');
    expect([localStorage.length, sessionStorage.length]).toEqual([0, 1]);
    expect(JSON.stringify(sessionStorage)).not.toContain('987654');
  });
});

describe('a sign-in in doubt', () => {
  it.each([refused(500, 'outcome_unknown'), lost])(
    'reads the session before saying that it failed (%#)',
    async (reply) => {
      const { input, user } = await askForCode({
        'GET session': [signedOut, ok(session(DEMO))],
        'POST sign-in': reply,
      });
      await user.type(input, '012345{Enter}');
      expect(await heading('Demo Barbershop')).toBeInTheDocument();
      expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    },
  );

  it('says so when there is no session', async () => {
    const { input, user } = await askForCode({ 'POST sign-in': refused(500, 'outcome_unknown') });
    await user.type(input, '012345{Enter}');
    expect(await screen.findByRole('alert')).toHaveTextContent('We could not confirm');
    expect(input).toHaveValue('012345');
  });

  it('does not take the session of somebody else for its own', async () => {
    const { input, user } = await askForCode({
      'GET session': [signedOut, ok(bea(DEMO))],
      'POST sign-in': refused(500, 'outcome_unknown'),
    });
    await user.type(input, '012345{Enter}');
    expect(await screen.findByRole('alert')).toHaveTextContent('We could not confirm');
    expect(input).toHaveValue('012345');
  });

  it('knows the email however it was written', async () => {
    serve({
      'GET session': [signedOut, ok(session(DEMO))],
      'POST sign-in/code': sent,
      'POST sign-in': lost,
    });
    const user = open();
    await user.type(await screen.findByLabelText('Email'), ' Ana@Mail.example {Enter}');
    await user.type(await screen.findByLabelText('6-digit code'), '012345{Enter}');
    expect(await heading('Demo Barbershop')).toBeInTheDocument();
  });

  it('stays in doubt for the next try, whose code is used by then', async () => {
    const { input, user } = await askForCode({
      'GET session': [signedOut, lost, ok(session(DEMO))],
      'POST sign-in': [lost, wrong],
    });
    await user.type(input, '012345{Enter}');
    expect(await screen.findByRole('alert')).toHaveTextContent('No connection');
    await user.click(button('Sign in'));
    expect(await heading('Demo Barbershop')).toBeInTheDocument();
  });
});
