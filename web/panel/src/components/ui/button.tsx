import type { VariantProps } from 'class-variance-authority';
import type { ComponentProps } from 'react';

import { cn } from '../../lib/utils';
import { buttonVariants } from './button-variants';

interface ButtonProps extends ComponentProps<'button'>, VariantProps<typeof buttonVariants> {
  /** Ignores clicks. Not `disabled`: that would take the focus away from it. */
  readonly busy?: boolean;
}

export function Button({
  busy = false,
  className,
  variant,
  type = 'button',
  onClick,
  ...props
}: ButtonProps) {
  return (
    <button
      type={type}
      aria-disabled={busy || undefined}
      className={cn(buttonVariants({ variant }), className)}
      onClick={(event) => {
        // Otherwise it would still send its form.
        if (busy) event.preventDefault();
        else onClick?.(event);
      }}
      {...props}
    />
  );
}
