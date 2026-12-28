import { cn } from '@/lib/utils';

export interface BrandLogoProps {
  /** Extra CSS classes for sizing/layout. / 额外的尺寸与布局样式类。 */
  className?: string;
  /**
   * Accessible label when the logo stands alone without adjacent text.
   * 当 Logo 独立展示且无相邻文字时提供的无障碍名称。
   */
  label?: string;
}

/**
 * HostDNS geometric brand mark: ink rounded square, warm-paper H glyph, and olive DNS node.
 * HostDNS 几何品牌标识：墨色圆角底板、暖纸白 H 字形与橄榄绿 DNS 节点圆点。
 *
 * Time: O(1) Space: O(1)
 *
 * Args:
 *   className: Optional Tailwind classes for sizing and positioning.
 *   label: Optional accessible name; when omitted the mark is decorative.
 *
 * Returns:
 *   Inline SVG brand mark element.
 */
export function BrandLogo({ className, label }: BrandLogoProps) {
  const isDecorative = !label;

  return (
    <svg
      viewBox="0 0 24 24"
      fill="none"
      role={isDecorative ? undefined : 'img'}
      aria-label={isDecorative ? undefined : label}
      aria-hidden={isDecorative || undefined}
      className={cn('shrink-0', className)}
    >
      <rect
        x="0.5"
        y="0.5"
        width="23"
        height="23"
        rx="6"
        strokeWidth="1"
        className="fill-[#242320] stroke-black/10 dark:fill-[#2B2A26] dark:stroke-[#ece6d6]/16"
      />
      <g fill="#F6F4EC">
        <rect x="5.5" y="5" width="3.2" height="14" rx="1.1" />
        <rect x="7.5" y="10.8" width="11" height="3" rx="1" />
        <rect x="15.3" y="10.8" width="3.2" height="8.2" rx="1.1" />
      </g>
      <circle
        cx="16.9"
        cy="6.8"
        r="1.95"
        className="fill-[#7DA052] dark:fill-[#8BB25E]"
      />
    </svg>
  );
}
