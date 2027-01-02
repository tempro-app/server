import { useRef, useState } from 'react';

import { ApiError } from '../api/client';

/**
 * Runs one request at a time, whatever is pressed meanwhile, and keeps why the
 * last one failed. `busy` is the name of the one under way, and `last` that of
 * the one that `error` is about.
 */
export function useAction<Name extends string>() {
  const running = useRef(false);
  const started = useRef(0);
  const [busy, setBusy] = useState<Name | null>(null);
  const [last, setLast] = useState<Name | null>(null);
  const [error, setError] = useState<ApiError | null>(null);

  async function run(name: Name, action: () => Promise<void>) {
    if (running.current) return;
    running.current = true;
    started.current += 1;
    setBusy(name);
    setLast(name);
    setError(null);
    try {
      await action();
    } catch (failure) {
      if (!(failure instanceof ApiError)) throw failure;
      setError(failure);
    } finally {
      running.current = false;
      setBusy(null);
    }
  }

  /** Starts to watch: the result says whether nothing has run since. */
  function watch() {
    const [calm, before] = [!running.current, started.current];
    return () => calm && started.current === before;
  }

  return {
    busy,
    last,
    error,
    run,
    watch,
    clear: () => {
      setError(null);
    },
  };
}

export type Action<Name extends string> = ReturnType<typeof useAction<Name>>;
