import * as React from 'react';
import * as ScrollAreaPrimitive from '@radix-ui/react-scroll-area';
import { cn } from '@/lib/utils';

interface ScrollAreaProps extends React.ComponentPropsWithoutRef<typeof ScrollAreaPrimitive.Root> {
  viewportRef?: React.Ref<HTMLDivElement>;
  viewportClassName?: string;
  /** Also scroll sideways instead of fitting content to the width. / 允许横向滚动。 */
  horizontal?: boolean;
}

export function ScrollArea({
  className,
  children,
  viewportRef,
  viewportClassName,
  horizontal = false,
  ...props
}: ScrollAreaProps) {
  return (
    <ScrollAreaPrimitive.Root
      className={cn('relative flex min-h-0 flex-col overflow-hidden', className)}
      {...props}
    >
      <ScrollAreaPrimitive.Viewport
        ref={viewportRef}
        className={cn(
          'min-h-0 w-full flex-auto outline-none',
          // Radix lays the content out as a table, which defeats text truncation.
          // Radix 默认使用表格布局，会让文字截断失效。
          !horizontal && '[&>div]:!block',
          viewportClassName,
        )}
      >
        {children}
      </ScrollAreaPrimitive.Viewport>
      <ScrollBar orientation="vertical" />
      {horizontal ? <ScrollBar orientation="horizontal" /> : null}
    </ScrollAreaPrimitive.Root>
  );
}

function ScrollBar({ orientation }: { orientation: 'vertical' | 'horizontal' }) {
  return (
    <ScrollAreaPrimitive.Scrollbar
      orientation={orientation}
      className={cn(
        'z-20 flex touch-none select-none p-0.5',
        orientation === 'vertical' ? 'h-full w-2.5' : 'h-2.5 flex-col',
      )}
    >
      <ScrollAreaPrimitive.Thumb className="relative flex-1 rounded-full bg-muted-foreground/35 hover:bg-muted-foreground/50" />
    </ScrollAreaPrimitive.Scrollbar>
  );
}
