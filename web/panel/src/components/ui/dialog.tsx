import { type ComponentProps, useLayoutEffect, useRef } from 'react';

import { cn } from '../../lib/utils';

interface DialogProps extends Omit<ComponentProps<'dialog'>, 'open' | 'onClose'> {
  readonly open: boolean;
  /** Also with the Escape key. */
  readonly onClose: () => void;
}

/**
 * The modal dialog of the browser: it keeps the focus inside and gives it back.
 * Libraries that do it write inline styles, which the policy of the page forbids.
 */
export function Dialog({ open, onClose, className, children, ...props }: DialogProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    if (open === dialog.current?.open) return;
    if (open) dialog.current?.showModal();
    else dialog.current?.close();
  }, [open]);
  return (
    <dialog
      ref={dialog}
      onClose={onClose}
      className={cn(
        'm-auto w-[calc(100%-2rem)] max-w-md rounded-lg border border-border bg-background p-6 text-foreground backdrop:bg-black/60',
        className,
      )}
      {...props}
    >
      {open && children}
    </dialog>
  );
}
