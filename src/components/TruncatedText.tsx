import { useState } from 'react';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { cn } from '@/lib/utils';

/**
 * Single-line text that shows its full value in a tooltip when it does not fit.
 * The tooltip is mounted on first hover, so long lists stay cheap.
 * 单行文字，放不下时用提示显示完整内容；首次悬停才挂载提示，长列表也不受影响。
 */
export function TruncatedText({
  children,
  tip,
  className,
}: {
  children: string;
  /** Shown even when the text fits. / 即使文字未被截断也显示。 */
  tip?: string;
  className?: string;
}) {
  const [armed, setArmed] = useState(false);
  const text = (
    <span
      className={cn('truncate', className)}
      onPointerEnter={(event) => {
        const { scrollWidth, clientWidth } = event.currentTarget;
        setArmed(Boolean(tip) || scrollWidth > clientWidth);
      }}
    >
      {children}
    </span>
  );
  if (!armed) return text;
  return (
    <Tooltip>
      <TooltipTrigger asChild>{text}</TooltipTrigger>
      <TooltipContent className="selectable max-w-md break-all">{tip ?? children}</TooltipContent>
    </Tooltip>
  );
}
