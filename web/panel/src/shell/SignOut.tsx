import { useRef, useState } from 'react';

import { ApiError } from '../api/client';
import {
  findSession,
  type PanelSession,
  sameEmail,
  sessionNow,
  signOut,
  signOutEverywhere,
} from '../api/panel';
import { Alert } from '../components/ui/alert';
import { Button } from '../components/ui/button';
import { Dialog } from '../components/ui/dialog';
import type { Action } from '../lib/use-action';
import type { Note } from '../session/use-session';
import { explain } from '../text';
import { useText } from '../text/context';

/** What to say after each result. */
interface Notes {
  readonly done: Note;
  /** The session had ended before. */
  readonly ended: Note;
  /** There is no session, but nobody confirmed the rest. */
  readonly unsure: Note;
}

const HERE: Notes = { done: 'signed_out', ended: 'ended', unsure: 'signed_out' };
const EVERYWHERE: Notes = {
  done: 'signed_out_everywhere',
  ended: 'everywhere_not_done',
  unsure: 'everywhere_unsure',
};

export type SignOutAction = Action<'here' | 'everywhere'>;

interface SignOutProps {
  /** Whose session the page shows. */
  readonly email: string;
  readonly action: SignOutAction;
  readonly onSignedOut: (note: Note) => void;
  /** The browser has the session of somebody else, which was left alone. */
  readonly onOther: (session: PanelSession) => void;
}

export function SignOut({ email, action, onSignedOut, onOther }: SignOutProps) {
  const { language, text } = useText();
  const [asking, setAsking] = useState(false);
  const { busy, error, run, clear } = action;
  /** Whether an earlier try may have signed out everywhere. */
  const doubt = useRef(false);

  /** The note to leave with. Fails while there may still be a session. */
  async function end(request: () => Promise<unknown>, notes: Notes) {
    try {
      await request();
      return notes.done;
    } catch (failure) {
      if (!(failure instanceof ApiError)) throw failure;
      if (failure.code === 'not_signed_in') return doubt.current ? notes.unsure : notes.ended;
      if (!failure.uncertain) throw failure;
      if (notes === EVERYWHERE) doubt.current = true;
      if ((await sessionNow()) === null) return notes.unsure;
      throw failure;
    }
  }

  /**
   * Another tab may have signed in somebody else, whose devices are not to be
   * signed out. Signing out only here needs no such check: it ends the session
   * of this browser, whoever has it, and that is what it says.
   */
  async function endEverywhere() {
    const now = await findSession();
    if (now && !sameEmail(now.email, email)) {
      onOther(now);
    } else if (now) {
      onSignedOut(await end(signOutEverywhere, EVERYWHERE));
    } else {
      onSignedOut(doubt.current ? EVERYWHERE.unsure : EVERYWHERE.ended);
    }
  }

  const failure = error && <Alert>{explain(error, language, 'sign_out')}</Alert>;

  return (
    <div className="grid gap-2">
      <div className="flex flex-wrap gap-2">
        <Button
          variant="outline"
          busy={busy !== null}
          onClick={() =>
            void run('here', async () => {
              onSignedOut(await end(signOut, HERE));
            })
          }
        >
          {busy === 'here' ? text.out.leaving : text.out.here}
        </Button>
        <Button
          variant="outline"
          busy={busy !== null}
          onClick={() => {
            clear();
            setAsking(true);
          }}
        >
          {text.out.everywhere}
        </Button>
      </div>
      {!asking && failure}
      <Dialog
        open={asking}
        aria-labelledby="everywhere-question"
        aria-describedby="everywhere-consequence"
        onCancel={(event) => {
          if (busy) event.preventDefault();
        }}
        onClose={() => {
          setAsking(false);
        }}
      >
        <div className="grid gap-4">
          <h2 id="everywhere-question" className="text-xl font-bold">
            {text.out.question}
          </h2>
          <p id="everywhere-consequence">{text.out.consequence}</p>
          {failure}
          <div className="flex flex-wrap justify-end gap-2">
            <Button
              variant="outline"
              busy={busy !== null}
              onClick={() => {
                clear();
                setAsking(false);
              }}
            >
              {text.out.cancel}
            </Button>
            <Button
              busy={busy !== null}
              onClick={() => void run('everywhere', endEverywhere)}
            >
              {busy === 'everywhere' ? text.out.leaving : text.out.everywhere}
            </Button>
          </div>
        </div>
      </Dialog>
    </div>
  );
}
