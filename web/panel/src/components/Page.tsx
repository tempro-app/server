import type { ReactNode } from 'react';

/** The column that holds a screen without a header. */
export function Page({ children }: { readonly children: ReactNode }) {
  return <main className="mx-auto grid w-full max-w-md gap-6 px-4 py-10">{children}</main>;
}
