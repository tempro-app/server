import type { ReactNode } from 'react';
import { Link } from 'react-router';

import type { Business, PanelSession } from '../api/panel';
import { Title } from '../components/Title';
import { buttonVariants } from '../components/ui/button-variants';
import { cn } from '../lib/utils';
import type { Note, Notice } from '../session/use-session';
import { fill } from '../text';
import { useText } from '../text/context';
import { SignOut, type SignOutAction } from './SignOut';

interface LayoutProps {
  readonly session: PanelSession;
  /** The one that is open, if any. */
  readonly business: Business | undefined;
  readonly notice: Notice | null;
  readonly action: SignOutAction;
  readonly onSignedOut: (note: Note) => void;
  readonly onOther: (session: PanelSession) => void;
  readonly children: ReactNode;
}

/**
 * The header of who is signed in, and the screen below it. It stays while the
 * address changes, and so does what is under way in it.
 */
export function Layout(props: LayoutProps) {
  const { session, business, notice, action, onSignedOut, onOther, children } = props;
  const { text } = useText();
  return (
    <>
      <header className="border-b border-border">
        <div className="mx-auto flex max-w-5xl flex-wrap items-center justify-between gap-x-8 gap-y-3 px-4 py-4">
          <div className="min-w-0">
            {business ? (
              <>
                <Title key={business.slug} focus className="break-words">
                  {business.name}
                </Title>
                <p className="text-muted-foreground">{text.roles[business.role]}</p>
              </>
            ) : (
              <p className="text-xl font-bold">{text.product}</p>
            )}
            {business && session.businesses.length > 1 && (
              <Link to="/" className={cn(buttonVariants({ variant: 'link' }), 'px-0')}>
                {text.choose.switch}
              </Link>
            )}
          </div>
          <div className="grid min-w-0 gap-2">
            <p className="break-all">{session.email}</p>
            <SignOut
              email={session.email}
              action={action}
              onSignedOut={onSignedOut}
              onOther={onOther}
            />
          </div>
        </div>
      </header>
      <main className="mx-auto grid max-w-5xl gap-6 px-4 py-8">
        {notice && (
          <p role="alert" className="font-medium break-words">
            {fill(text.notices[notice], { email: session.email })}
          </p>
        )}
        {children}
      </main>
    </>
  );
}
