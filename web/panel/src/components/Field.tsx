import { type ComponentProps, useId } from 'react';

import { Alert } from './ui/alert';
import { Input } from './ui/input';

interface FieldProps extends ComponentProps<'input'> {
  readonly label: string;
  /** Read with the input when it gets the focus, and shown above it. */
  readonly hints: readonly string[];
  readonly error: string | null;
}

/** An input with its label, what to know about it and what is wrong. */
export function Field({ label, hints, error, ...props }: FieldProps) {
  const id = useId();
  return (
    <div className="grid gap-3">
      <div id={`${id}-hints`} className="grid gap-3">
        {hints.map((hint) => (
          <p key={hint} className="break-words">
            {hint}
          </p>
        ))}
      </div>
      <div className="grid gap-1.5">
        <label htmlFor={id} className="font-medium">
          {label}
        </label>
        <Input
          id={id}
          required
          aria-invalid={error !== null}
          aria-describedby={error === null ? `${id}-hints` : `${id}-error ${id}-hints`}
          {...props}
        />
        {error !== null && <Alert id={`${id}-error`}>{error}</Alert>}
      </div>
    </div>
  );
}
