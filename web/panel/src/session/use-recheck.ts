import { useEffect, useEffectEvent } from 'react';

import { type PanelSession, sessionNow } from '../api/panel';

/**
 * Reads the session again when somebody looks at the page after a while: every
 * tab shares the cookie, and another one may have changed whose it is.
 *
 * `watch` starts to watch, and what it returns says whether nothing was done
 * since: then the answer still counts. An outage is no answer.
 */
export function useRecheck(
  watch: () => () => boolean,
  onFound: (session: PanelSession | null) => void,
) {
  const read = useEffectEvent(async () => {
    const quiet = watch();
    const found = await sessionNow();
    if (found !== 'unknown' && quiet()) onFound(found);
  });
  useEffect(() => {
    let reading = false;
    const check = () => {
      if (reading || document.visibilityState !== 'visible') return;
      reading = true;
      void read().finally(() => {
        reading = false;
      });
    };
    const restored = (event: PageTransitionEvent) => {
      if (event.persisted) check();
    };
    document.addEventListener('visibilitychange', check);
    window.addEventListener('pageshow', restored);
    return () => {
      document.removeEventListener('visibilitychange', check);
      window.removeEventListener('pageshow', restored);
    };
  }, []);
}
