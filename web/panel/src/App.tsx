import { useNavigate } from 'react-router';

import { Loading, Unreachable } from './screens/Waiting';
import { SignIn } from './screens/SignIn';
import { type Note, useSession } from './session/use-session';
import { Shell } from './shell/Shell';

export function App() {
  const { state, retry, enter, update, leave } = useSession();
  const navigate = useNavigate();

  function signedOut(note: Note) {
    leave(note);
    // Whoever signs in next may be somebody else. After a session that ended
    // it is probably the same person, who goes on where they were.
    if (note !== 'ended') void navigate('/', { replace: true });
  }

  switch (state.step) {
    case 'loading':
      return <Loading />;
    case 'failed':
      return <Unreachable error={state.error} onRetry={retry} />;
    case 'signed_out':
      return <SignIn note={state.note} onSignedIn={enter} />;
    case 'signed_in':
      return (
        // Another person starts anew: nothing under way or asked was for them.
        <Shell
          key={state.session.email}
          session={state.session}
          notice={state.notice}
          onSession={update}
          onSignedOut={signedOut}
        />
      );
  }
}
