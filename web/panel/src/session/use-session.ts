import { useEffect, useState } from 'react';

import { ApiError } from '../api/client';
import { type PanelSession, readSession, sameEmail } from '../api/panel';
import type { Text } from '../text';
import { forgetAttempt, recallAttempt } from './attempt';

/** Why somebody who was signed in has to sign in again. */
export type Note = keyof Text['notes'];

/** Why the page shows another session than before. */
export type Notice = keyof Text['notices'];

type State =
  | { readonly step: 'loading' }
  /** Nobody knows whether there is a session: not the same as having none. */
  | { readonly step: 'failed'; readonly error: ApiError }
  | { readonly step: 'signed_out'; readonly note: Note | null }
  | {
      readonly step: 'signed_in';
      readonly session: PanelSession;
      readonly notice: Notice | null;
    };

const after = (error: unknown): State => {
  if (!(error instanceof ApiError)) throw error;
  return error.code === 'not_signed_in'
    ? { step: 'signed_out', note: null }
    : { step: 'failed', error };
};

/** Who is signed in. The server says so when the page opens. */
export function useSession() {
  const [state, setState] = useState<State>({ step: 'loading' });
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let current = true;
    // Until the server answers nobody uses it, but it has to be removed in time.
    recallAttempt();
    void readSession()
      .then((session): State => ({ step: 'signed_in', session, notice: null }), after)
      .then((next) => {
        if (current) setState(next);
      });
    return () => {
      current = false;
    };
  }, [attempt]);
  // However the session was found, no code is expected any more.
  useEffect(() => {
    if (state.step === 'signed_in') forgetAttempt();
  }, [state.step]);
  return {
    state,
    retry: () => {
      setState({ step: 'loading' });
      setAttempt((last) => last + 1);
    },
    enter: (session: PanelSession) => {
      setState({ step: 'signed_in', session, notice: null });
    },
    /** Shows the session that the browser has now; `notice` if it is of somebody else. */
    update: (session: PanelSession, notice: Notice) => {
      setState((last) => {
        if (last.step !== 'signed_in') return last;
        const same = sameEmail(last.session.email, session.email);
        return { step: 'signed_in', session, notice: same ? last.notice : notice };
      });
    },
    leave: (note: Note) => {
      forgetAttempt();
      setState({ step: 'signed_out', note });
    },
  };
}
