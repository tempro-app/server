import type { ComponentProps } from 'react';

import { cn } from '../../lib/utils';

/** A failure, announced when it appears. */
export function Alert({ className, ...props }: ComponentProps<'p'>) {
  return <p role="alert" className={cn('font-medium text-destructive', className)} {...props} />;
}
