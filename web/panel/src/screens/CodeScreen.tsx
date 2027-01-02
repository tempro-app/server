import { useLayoutEffect, useRef, useState } from 'react';

import { ApiError } from '../api/client';
import {
  type CodeSent,
  type PanelSession,
  requestCode,
  sameEmail,
  sessionNow,
  signIn,
} from '../api/panel';
import { Field } from '../components/Field';
import { Title } from '../components/Title';
import { Alert } from '../components/ui/alert';
import { Button } from '../components/ui/button';
import { useAction } from '../lib/use-action';
import { explain, fill } from '../text';
import { useText } from '../text/context';

const LENGTH = 6;

interface CodeScreenProps {
  readonly email: string;
  readonly challenge: string;
  readonly onSent: (sent: CodeSent) => void;
  readonly onChangeEmail: () => void;
  readonly onSignedIn: (session: PanelSession) => void;
}

export function CodeScreen(props: CodeScreenProps) {
  const { email, challenge, onSent, onChangeEmail, onSignedIn } = props;
  const { language, text } = useText();
  // Text, not a number: a code may start with zeros.
  const [code, setCode] = useState('');
  const [incomplete, setIncomplete] = useState(false);
  const [resent, setResent] = useState(false);
  const { busy, last, error, run, clear } = useAction<'sign_in' | 'code'>();
  const input = useRef<HTMLInputElement>(null);
  /** Whether an earlier try may have opened a session and used the code. */
  const doubt = useRef(false);
  const refused = error?.code === 'invalid_sign_in_code';
  useLayoutEffect(() => {
    input.current?.focus();
  }, [challenge]);
  useLayoutEffect(() => {
    if (refused) input.current?.focus();
  }, [refused]);

  async function signInOrFind() {
    try {
      onSignedIn(await signIn(challenge, code));
    } catch (failure) {
      if (failure instanceof ApiError && failure.uncertain) doubt.current = true;
      const found = doubt.current ? await sessionNow() : null;
      if (found === null || found === 'unknown') throw failure;
      // Another tab may have signed in somebody else.
      if (!sameEmail(found.email, email)) throw failure;
      onSignedIn(found);
    }
  }

  function submitCode() {
    // The Enter key sends the form without the button.
    if (busy) return;
    setResent(false);
    setIncomplete(code.length !== LENGTH);
    if (code.length === LENGTH) {
      void run('sign_in', signInOrFind);
      return;
    }
    clear();
    input.current?.focus();
  }

  function askForAnother() {
    setResent(false);
    setIncomplete(false);
    void run('code', async () => {
      onSent(await requestCode(email));
      setCode('');
      setResent(true);
    });
  }

  const failure = error && explain(error, language, last ?? undefined);
  return (
    <form
      noValidate
      className="grid gap-5"
      onSubmit={(event) => {
        event.preventDefault();
        submitCode();
      }}
    >
      <Title>{text.code.title}</Title>
      <Field
        ref={input}
        name="code"
        inputMode="numeric"
        autoComplete="one-time-code"
        className="font-mono text-xl tracking-[0.3em]"
        label={text.code.label}
        hints={[fill(text.code.sent, { email }), text.code.hint]}
        error={incomplete ? text.code.incomplete : refused ? failure : null}
        value={code}
        readOnly={busy !== null}
        onChange={(event) => {
          // No maximum length: it would cut a code pasted with spaces.
          setCode(event.target.value.replace(/\D/g, ''));
        }}
      />
      {failure && !refused && !incomplete && <Alert>{failure}</Alert>}
      {/* Always there: what appears with its text already in it is not announced.
          Empty, it takes back the gap of the form. */}
      <p role="status" className="empty:-mt-5">
        {resent && text.code.resent}
      </p>
      <Button type="submit" busy={busy !== null}>
        {busy === 'sign_in' ? text.code.signing_in : text.code.sign_in}
      </Button>
      <div className="flex flex-wrap justify-between gap-x-4">
        <Button variant="link" busy={busy !== null} onClick={askForAnother}>
          {busy === 'code' ? text.code.sending : text.code.send}
        </Button>
        <Button variant="link" busy={busy !== null} onClick={onChangeEmail}>
          {text.code.change}
        </Button>
      </div>
    </form>
  );
}
