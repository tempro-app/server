import { useLayoutEffect, useRef, useState } from 'react';

import { type CodeSent, requestCode } from '../api/panel';
import { Field } from '../components/Field';
import { Title } from '../components/Title';
import { Alert } from '../components/ui/alert';
import { Button } from '../components/ui/button';
import { useAction } from '../lib/use-action';
import type { Note } from '../session/use-session';
import { explain } from '../text';
import { useText } from '../text/context';

interface EmailScreenProps {
  readonly initial: string;
  readonly note: Note | null;
  readonly onSent: (email: string, sent: CodeSent) => void;
}

export function EmailScreen({ initial, note, onSent }: EmailScreenProps) {
  const { language, text } = useText();
  const [email, setEmail] = useState(initial);
  const [missing, setMissing] = useState(false);
  const { busy, error, run, clear } = useAction<'send'>();
  const input = useRef<HTMLInputElement>(null);
  const refused = error?.code === 'invalid_email';
  useLayoutEffect(() => {
    input.current?.focus();
  }, []);
  useLayoutEffect(() => {
    if (refused) input.current?.focus();
  }, [refused]);

  function send() {
    const to = email.trim();
    setMissing(!to);
    if (!to) {
      clear();
      input.current?.focus();
      return;
    }
    void run('send', async () => {
      onSent(to, await requestCode(to));
    });
  }

  const failure = error && explain(error, language, 'code');
  return (
    <form
      noValidate
      className="grid gap-5"
      onSubmit={(event) => {
        event.preventDefault();
        send();
      }}
    >
      <Title>{text.email.title}</Title>
      <Field
        ref={input}
        name="email"
        type="email"
        autoComplete="email"
        autoCapitalize="none"
        spellCheck={false}
        label={text.email.label}
        hints={note ? [text.notes[note], text.email.hint] : [text.email.hint]}
        error={missing ? text.email.missing : refused ? failure : null}
        value={email}
        readOnly={busy !== null}
        onChange={(event) => {
          setEmail(event.target.value);
        }}
      />
      {failure && !refused && !missing && <Alert>{failure}</Alert>}
      <Button type="submit" busy={busy !== null}>
        {busy ? text.email.sending : text.email.send}
      </Button>
    </form>
  );
}
