import { type ComponentProps, useLayoutEffect, useRef } from 'react';

import { cn } from '../lib/utils';
import { useText } from '../text/context';

interface TitleProps extends Omit<ComponentProps<'h1'>, 'children'> {
  readonly children: string;
  /** Moves the focus here when the screen appears, if nothing better has it. */
  readonly focus?: boolean;
}

/** The heading of a screen, and the title of the tab. */
export function Title({ children, focus = false, className, ...props }: TitleProps) {
  const { text } = useText();
  const heading = useRef<HTMLHeadingElement>(null);
  useLayoutEffect(() => {
    document.title = `${children} · ${text.product}`;
  }, [children, text]);
  // With the screen, not after it: a key pressed at once has to land here.
  useLayoutEffect(() => {
    if (focus) heading.current?.focus();
  }, [focus]);
  return (
    <h1
      ref={heading}
      tabIndex={-1}
      className={cn('text-2xl font-bold tracking-tight outline-none', className)}
      {...props}
    >
      {children}
    </h1>
  );
}
