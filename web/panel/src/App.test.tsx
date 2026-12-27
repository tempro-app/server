import { screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

import { address, button, heading, open } from './test/open';
import { DEMO, held, lost, LUNA, ok, refused, serve, session, signedOut } from './test/server';

describe('opening the panel', () => {
  it('waits for the session before it shows anything', async () => {
    const { reply, release } = held(ok(session(DEMO)));
    serve({ 'GET session': reply });
    open();
    expect(screen.getByRole('status')).toHaveTextContent('Loading…');
    expect(screen.queryByLabelText('Email')).not.toBeInTheDocument();
    release();
    expect(await heading('Demo Barbershop')).toHaveFocus();
    expect(document.title).toBe('Demo Barbershop · tempro');
  });

  it('asks for the email without a session, and says nothing ended', async () => {
    serve({ 'GET session': signedOut });
    open();
    expect(await screen.findByLabelText('Email')).toHaveFocus();
    expect(screen.queryByText(/session ended/)).not.toBeInTheDocument();
    expect(document.title).toBe('Sign in · tempro');
  });

  it.each([
    [lost, 'No connection with the server.'],
    [refused(503, 'temporarily_unavailable'), 'The server is busy.'],
    [refused(500, 'internal_error'), 'Something went wrong.'],
    [refused(429, 'rate_limited', { 'Retry-After': '9' }), 'Try again in 9 seconds.'],
    // A login page of something between is not the server.
    [() => new Response('<h1>Who are you?</h1>', { status: 401 }), 'Something went wrong.'],
  ])('an outage does not look like being signed out (%#)', async (reply, message) => {
    serve({ 'GET session': [reply, ok(session(DEMO))] });
    const user = open();
    expect(await heading('The panel is not available')).toHaveFocus();
    expect(screen.getByText(new RegExp(message))).toBeInTheDocument();
    expect(screen.queryByLabelText('Email')).not.toBeInTheDocument();
    await user.click(button('Try again'));
    expect(await heading('Demo Barbershop')).toBeInTheDocument();
  });
});

describe('the businesses of the member', () => {
  it('goes straight to the only one', async () => {
    serve({ 'GET session': ok(session(DEMO)) });
    open();
    await heading('Demo Barbershop');
    expect(address()).toBe('/demo');
    const header = screen.getByRole('banner');
    expect(header).toHaveTextContent('Owner');
    expect(header).toHaveTextContent('ana@mail.example');
    expect(screen.queryByRole('link')).not.toBeInTheDocument();
  });

  it('lets choose among several, and switch', async () => {
    serve({ 'GET session': ok(session(DEMO, LUNA)) });
    const user = open();
    expect(await heading('Choose a business')).toHaveFocus();
    expect(screen.getByRole('link', { name: 'Demo Barbershop Owner' })).toBeInTheDocument();
    await user.click(screen.getByRole('link', { name: 'Luna Salon Professional' }));
    expect(await heading('Luna Salon')).toHaveFocus();
    expect(address()).toBe('/luna');
    await user.click(screen.getByRole('link', { name: 'Switch business' }));
    expect(await heading('Choose a business')).toHaveFocus();
  });

  it('opens the one in the address', async () => {
    serve({ 'GET session': ok(session(DEMO, LUNA)) });
    open('/luna');
    expect(await heading('Luna Salon')).toBeInTheDocument();
  });

  it('explains when there is none, whatever the address', async () => {
    serve({ 'GET session': ok(session()) });
    open('/demo');
    expect(await heading('You have no business here')).toHaveFocus();
    expect(screen.getByText(/ana@mail.example is not a member/)).toBeInTheDocument();
    expect(button('Sign out')).toBeInTheDocument();
  });

  it.each(['/luna', '/demo/agenda'])('says that %s cannot be opened, and leads back', async (path) => {
    serve({ 'GET session': ok(session(DEMO)) });
    const user = open(path);
    expect(await heading('We cannot open this page')).toHaveFocus();
    await user.click(screen.getByRole('link', { name: 'Back to your business' }));
    expect(await heading('Demo Barbershop')).toBeInTheDocument();
  });

  it('leads back to the list when there are several', async () => {
    serve({ 'GET session': ok(session(DEMO, LUNA)) });
    const user = open('/nowhere');
    await user.click(await screen.findByRole('link', { name: 'Back to your businesses' }));
    expect(await heading('Choose a business')).toBeInTheDocument();
  });

  it('speaks Spanish', async () => {
    serve({ 'GET session': ok(session(DEMO)) });
    open('/', 'es');
    await heading('Demo Barbershop');
    expect(screen.getByRole('banner')).toHaveTextContent('Titular');
    expect(button('Cerrar sesión')).toBeInTheDocument();
  });
});
