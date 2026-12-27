import { useState } from 'react';

import type { CodeSent, PanelSession } from '../api/panel';
import { Page } from '../components/Page';
import { forgetAttempt, keepAttempt, recallAttempt } from '../session/attempt';
import type { Note } from '../session/use-session';
import { CodeScreen } from './CodeScreen';
import { EmailScreen } from './EmailScreen';

interface SignInProps {
  readonly note: Note | null;
  readonly onSignedIn: (session: PanelSession) => void;
}

/** The email, and then the code. */
export function SignIn({ note, onSignedIn }: SignInProps) {
  // From before a reload, if the page had one.
  const [attempt, setAttempt] = useState(recallAttempt);
  const [email, setEmail] = useState(attempt?.email ?? '');

  function begin(to: string, { challenge, expires_at }: CodeSent) {
    const next = { email: to, challenge, expires_at };
    keepAttempt(next);
    setEmail(to);
    setAttempt(next);
  }

  return (
    <Page>
      {attempt === null ? (
        <EmailScreen initial={email} note={email ? null : note} onSent={begin} />
      ) : (
        <CodeScreen
          email={email}
          challenge={attempt.challenge}
          onSent={(sent) => {
            begin(email, sent);
          }}
          onChangeEmail={() => {
            forgetAttempt();
            setAttempt(null);
          }}
          onSignedIn={onSignedIn}
        />
      )}
    </Page>
  );
}
