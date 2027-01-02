import { cva } from 'class-variance-authority';

export const buttonVariants = cva(
  'inline-flex min-h-11 items-center justify-center rounded-md px-4 py-2 text-center font-medium outline-offset-2 focus-visible:outline-3 focus-visible:outline-ring aria-disabled:cursor-progress aria-disabled:opacity-80',
  {
    variants: {
      variant: {
        default: 'bg-primary text-primary-foreground hover:bg-primary/90',
        outline: 'border border-input bg-background text-foreground hover:bg-accent',
        link: 'px-1 text-primary underline underline-offset-4 hover:no-underline',
      },
    },
    defaultVariants: { variant: 'default' },
  },
);
