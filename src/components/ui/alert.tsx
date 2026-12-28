import * as React from 'react';
import { cva, type VariantProps } from 'class-variance-authority';
import { cn } from '@/lib/utils';

const alertVariants = cva(
  'flex items-center gap-2.5 rounded-md px-3 py-2 text-sm [&>svg]:h-3.5 [&>svg]:w-3.5 [&>svg]:shrink-0',
  {
    variants: {
      variant: {
        default: 'bg-muted',
        warning: 'bg-warning/12 [&>svg]:text-warning',
        destructive: 'bg-destructive/10 [&>svg]:text-destructive',
      },
    },
    defaultVariants: {
      variant: 'default',
    },
  },
);

export function Alert({
  className,
  variant,
  ...props
}: React.HTMLAttributes<HTMLDivElement> & VariantProps<typeof alertVariants>) {
  return <div role="alert" className={cn(alertVariants({ variant }), className)} {...props} />;
}

export function AlertDescription({ className, ...props }: React.HTMLAttributes<HTMLDivElement>) {
  return <div className={cn('selectable min-w-0 flex-1', className)} {...props} />;
}
