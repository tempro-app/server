// Signing in and out, and who is signed in.

import { ApiError, call, isObject } from './client';

const ROLES = ['owner', 'admin', 'professional'] as const;
export type Role = (typeof ROLES)[number];

export interface Business {
  readonly slug: string;
  readonly name: string;
  readonly role: Role;
}

export interface PanelSession {
  readonly email: string;
  readonly businesses: readonly Business[];
}

const isBusiness = (value: unknown): value is Business =>
  isObject(value) &&
  typeof value.slug === 'string' &&
  typeof value.name === 'string' &&
  ROLES.some((role) => role === value.role);

const isSession = (value: unknown): value is PanelSession =>
  isObject(value) &&
  typeof value.email === 'string' &&
  Array.isArray(value.businesses) &&
  value.businesses.every(isBusiness);

const session = (answer: unknown) => (isSession(answer) ? answer : null);
const signedOut = (answer: unknown) =>
  isObject(answer) && answer.signed_in === false ? true : null;

export const readSession = () => call('session', session);

/** What goes with a code that was asked for. The challenge is a secret. */
export interface CodeSent {
  readonly challenge: string;
  readonly expires_at: string;
}

const isCodeSent = (value: unknown): value is CodeSent =>
  isObject(value) && typeof value.challenge === 'string' && typeof value.expires_at === 'string';

export const requestCode = (email: string) =>
  call('sign-in/code', (answer) => (isCodeSent(answer) ? answer : null), { email });

export const signIn = (challenge: string, code: string) =>
  call('sign-in', session, { challenge, code });

export const signOut = () => call('sign-out', signedOut, {});
export const signOutEverywhere = () => call('sign-out/everywhere', signedOut, {});

/** The server keeps emails in lower case; people write them as they like. */
export const sameEmail = (one: string, other: string) =>
  one.trim().toLowerCase() === other.trim().toLowerCase();

/** The session, or `null` without one. Fails when the server does not say. */
export async function findSession(): Promise<PanelSession | null> {
  try {
    return await readSession();
  } catch (error) {
    if (error instanceof ApiError && error.code === 'not_signed_in') return null;
    throw error;
  }
}

/** The same for when not knowing is one more answer. */
export const sessionNow = (): Promise<PanelSession | null | 'unknown'> =>
  findSession().catch(() => 'unknown' as const);
