import { useEffect, useMemo, useRef, useState } from "react";

export interface BadgeItem {
  id: string;
  name: string;
  /** Optional icon element rendered before the name. */
  icon?: React.ReactNode;
  /** Highlighted styling for default items (e.g. default runtime). */
  isDefault?: boolean;
}

interface BadgesRowProps {
  items: BadgeItem[];
  onClick: () => void;
  /** Estimated width of a single badge in px (icon + text + padding). */
  badgeWidth?: number;
  /** Gap between badges in px. */
  gap?: number;
  /** Estimated width of the "+N" overflow pill. */
  overflowPillWidth?: number;
}

/**
 * Horizontal compact row of badges with ResizeObserver-based overflow detection.
 * Shows a "+N" capsule when not all badges fit in one line.
 * Used on agent cards (provider instances) and provider cards (runtimes).
 */
export function BadgesRow({
  items,
  onClick,
  badgeWidth = 94,
  gap = 6,
  overflowPillWidth = 36,
}: BadgesRowProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const [containerWidth, setContainerWidth] = useState(0);

  useEffect(() => {
    const el = containerRef.current;
    if (!el) return;
    const ro = new ResizeObserver((entries) => {
      const w = entries[0]?.contentRect.width;
      if (w != null) setContainerWidth(w);
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const visibleCount = useMemo(() => {
    if (containerWidth === 0 || items.length === 0) return items.length;
    const totalAll = items.length * badgeWidth + (items.length - 1) * gap;
    if (totalAll <= containerWidth) return items.length;

    const usable = containerWidth - overflowPillWidth - gap;
    let n = 0;
    let used = 0;
    for (let i = 0; i < items.length; i++) {
      const need = (n > 0 ? gap : 0) + badgeWidth;
      if (used + need > usable) break;
      used += need;
      n++;
    }
    return Math.max(1, n);
  }, [containerWidth, items.length, badgeWidth, gap, overflowPillWidth]);

  const visible = items.slice(0, visibleCount);
  const overflow = items.length - visibleCount;

  return (
    <div
      ref={containerRef}
      className="flex items-center gap-1.5 cursor-pointer -mx-1.5 px-1.5 py-1"
      onClick={onClick}
      role="button"
      tabIndex={0}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onClick();
        }
      }}
    >
      {visible.map((item) => (
        <div
          key={item.id}
          className="flex items-center gap-1.5 px-1.5 py-1 shrink-0 min-w-0"
          title={item.name}
        >
          {item.icon ? (
            <div className="flex h-5 w-5 shrink-0 items-center justify-center">
              {item.icon}
            </div>
          ) : (
            <span
              className={`h-1.5 w-1.5 rounded-full shrink-0 ${
                item.isDefault ? "bg-primary" : "bg-muted-foreground/40"
              }`}
            />
          )}
          <span
            className={`text-[11px] truncate max-w-[64px] leading-tight ${
              item.isDefault
                ? "font-semibold text-primary"
                : "font-medium"
            }`}
          >
            {item.name}
          </span>
        </div>
      ))}
      {overflow > 0 && (
        <span className="shrink-0 inline-flex items-center rounded-full bg-muted/50 px-1.5 py-px text-[11px] font-medium text-muted-foreground tabular-nums">
          +{overflow}
        </span>
      )}
    </div>
  );
}
