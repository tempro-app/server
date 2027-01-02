import { Link, Navigate, Route, Routes, useMatch } from 'react-router';

import type { PanelSession } from '../api/panel';
import { Title } from '../components/Title';
import { buttonVariants } from '../components/ui/button-variants';
import { useAction } from '../lib/use-action';
import { cn } from '../lib/utils';
import { useRecheck } from '../session/use-recheck';
import type { Note, Notice } from '../session/use-session';
import { fill } from '../text';
import { useText } from '../text/context';
import { Layout } from './Layout';

interface ShellProps {
  readonly session: PanelSession;
  readonly notice: Notice | null;
  /** The browser has this session now; the notice is for when it is of somebody else. */
  readonly onSession: (session: PanelSession, notice: Notice) => void;
  readonly onSignedOut: (note: Note) => void;
}

/** What somebody who is signed in sees at each address. */
export function Shell({ session, notice, onSession, onSignedOut }: ShellProps) {
  const action = useAction<'here' | 'everywhere'>();
  const slug = useMatch('/:slug')?.params.slug;
  const business = session.businesses.find((known) => known.slug === slug);
  useRecheck(action.watch, (found) => {
    if (found) onSession(found, 'changed');
    else onSignedOut('ended');
  });
  return (
    <Layout
      session={session}
      business={business}
      notice={notice}
      action={action}
      onSignedOut={onSignedOut}
      onOther={(other) => {
        onSession(other, 'left_alone');
      }}
    >
      {session.businesses.length === 0 ? (
        <NoBusiness email={session.email} />
      ) : (
        <Routes>
          <Route index element={<Start session={session} />} />
          <Route path=":slug" element={business ? <Home /> : <Missing session={session} />} />
          <Route path="*" element={<Missing session={session} />} />
        </Routes>
      )}
    </Layout>
  );
}

function NoBusiness({ email }: { readonly email: string }) {
  const { text } = useText();
  return (
    <>
      <Title focus>{text.none.title}</Title>
      <p className="break-words">{fill(text.none.why, { email })}</p>
    </>
  );
}

interface ScreenProps {
  readonly session: PanelSession;
}

/** Straight to the only business, or a list to choose from. */
function Start({ session: { businesses } }: ScreenProps) {
  const { text } = useText();
  const [first] = businesses;
  if (first && businesses.length === 1) return <Navigate to={`/${first.slug}`} replace />;
  return (
    <>
      <Title focus>{text.choose.title}</Title>
      <ul className="grid gap-3">
        {businesses.map(({ slug, name, role }) => (
          <li key={slug}>
            <Link
              to={`/${slug}`}
              className={cn(
                buttonVariants({ variant: 'outline' }),
                'flex w-full flex-wrap justify-between gap-x-4 text-left',
              )}
            >
              <span className="min-w-0 break-words">{name}</span>{' '}
              <span className="font-normal text-muted-foreground">{text.roles[role]}</span>
            </Link>
          </li>
        ))}
      </ul>
    </>
  );
}

/** The name of the business, and so the title, is in the header. */
function Home() {
  const { text } = useText();
  return <p>{text.home.empty}</p>;
}

/** The same for a business that does not exist and for one of somebody else. */
function Missing({ session }: ScreenProps) {
  const { text } = useText();
  const several = session.businesses.length > 1;
  return (
    <>
      <Title focus>{text.missing.title}</Title>
      <p>{text.missing.why}</p>
      <p>
        <Link to="/" className={buttonVariants()}>
          {several ? text.missing.back_many : text.missing.back}
        </Link>
      </p>
    </>
  );
}
