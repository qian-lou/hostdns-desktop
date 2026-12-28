import { CircleAlert, CircleCheck } from 'lucide-react';
import { Toaster as Sonner, type ToasterProps } from 'sonner';

export function Toaster(props: ToasterProps) {
  return (
    <Sonner
      position="bottom-center"
      visibleToasts={3}
      icons={{
        success: <CircleCheck className="h-3.5 w-3.5 text-success" />,
        error: <CircleAlert className="h-3.5 w-3.5 text-destructive" />,
      }}
      toastOptions={{
        unstyled: true,
        classNames: {
          toast:
            'flex w-[var(--width)] items-start gap-2 rounded-lg bg-popover px-3.5 py-2.5 text-sm text-popover-foreground shadow-pop',
          icon: 'mt-[3px] shrink-0',
          content: 'selectable min-w-0 break-words',
        },
      }}
      {...props}
    />
  );
}
