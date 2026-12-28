import { useEffect, useRef, useState } from "react";
import { cn } from "@/lib/utils";
import type { LucideIcon } from "lucide-react";
import type { ReactNode } from "react";

// ── Public types ──

interface MetricCardProps {
  icon: LucideIcon;
  label: string;
  /** Display string rendered after the count-up animation settles. */
  value: string;
  /** Compact approximate label, rendered smaller after the value. e.g. "≈ 1.2M" */
  approx?: string;
  hint?: ReactNode;
  className?: string;
  /** "lg" → hero card with larger type and accent icon bg. */
  size?: "default" | "lg";
  /** Accent color for the icon container (Tailwind color name). */
  accent?: "blue" | "emerald" | "violet" | "amber";
}

// ── Accent palette ──

const ACCENT_BG: Record<string, string> = {
  blue: "bg-blue-500/10",
  emerald: "bg-emerald-500/10",
  violet: "bg-violet-500/10",
  amber: "bg-amber-500/10",
};

const ACCENT_TEXT: Record<string, string> = {
  blue: "text-blue-600 dark:text-blue-400",
  emerald: "text-emerald-600 dark:text-emerald-400",
  violet: "text-violet-600 dark:text-violet-400",
  amber: "text-amber-600 dark:text-amber-400",
};

// ── Component ──

export function MetricCard({
  icon: Icon,
  label,
  value,
  approx,
  hint,
  className,
  size = "default",
  accent,
}: MetricCardProps) {
  const isLarge = size === "lg";
  const bgAccent = accent ? ACCENT_BG[accent] : "";
  const textAccent = accent ? ACCENT_TEXT[accent] : "";

  return (
    <div
      className={cn(
        "rounded-xl border bg-card shadow-sm card-hover card-shadow",
        isLarge ? "p-6 gap-4" : "p-5 gap-2",
        className,
      )}
    >
      {/* Header: icon + label */}
      <div
        className={cn(
          "flex items-center",
          isLarge ? "gap-3" : "gap-2",
        )}
      >
        <span
          className={cn(
            "inline-flex items-center justify-center rounded-lg shrink-0",
            isLarge ? "h-10 w-10" : "h-8 w-8",
            bgAccent || "bg-muted",
          )}
        >
          <Icon
            className={cn(
              textAccent || "text-muted-foreground",
              isLarge ? "h-5 w-5" : "h-[18px] w-[18px]",
            )}
            strokeWidth={1.5}
          />
        </span>
        <span
          className={cn(
            "font-medium",
            isLarge ? "text-sm" : "text-xs",
            isLarge ? "text-foreground" : "text-muted-foreground",
          )}
        >
          {label}
        </span>
      </div>

      {/* Value row: large exact + small approx */}
      <div className={cn("flex items-baseline flex-wrap", isLarge ? "mt-1 gap-x-3 gap-y-1" : "mt-2 gap-x-2")}>
        <CountUpValue
          value={value}
          className={cn(
            "tracking-tight tabular-nums",
            isLarge
              ? "text-[44px] font-extralight leading-none"
              : "text-3xl font-normal leading-none",
          )}
        />
        {approx && (
          <span className={cn(
            "text-muted-foreground/60 tabular-nums shrink-0",
            isLarge ? "text-lg" : "text-sm",
          )}>
            {approx}
          </span>
        )}
      </div>

      {/* Hint / breakdown */}
      {hint && (
        <div className="text-xs text-muted-foreground">{hint}</div>
      )}
    </div>
  );
}

// ── Count-up animation ──

function CountUpValue({ value, className }: { value: string; className?: string }) {
  const display = useCountUp(value, 600);
  return (
    <span className={className} aria-label={value}>
      {display}
    </span>
  );
}

/**
 * Animates the numeric prefix of `value` from 0 → target over `duration` ms.
 * Preserves any suffix (k, M, 万) so "1.5M" counts up smoothly.
 * Subsequent target changes animate from the current position.
 */
function useCountUp(value: string, duration: number): string {
  const [display, setDisplay] = useState("0");
  const rafRef = useRef(0);
  const startValRef = useRef(0);
  const targetRef = useRef(0);
  const mountedRef = useRef(false);

  useEffect(() => {
    const { prefix, num, suffix } = parseAnimatedValue(value);

    if (num === 0) {
      setDisplay(value);
      startValRef.current = 0;
      targetRef.current = 0;
      return;
    }

    // First mount: animate from 0. Subsequent: from current position.
    const from = mountedRef.current ? targetRef.current * (startValRef.current / targetRef.current || 0) : 0;
    mountedRef.current = true;
    startValRef.current = from;
    targetRef.current = num;

    cancelAnimationFrame(rafRef.current);
    const t0 = performance.now();

    const tick = (now: number) => {
      const p = Math.min((now - t0) / duration, 1);
      const eased = 1 - Math.pow(1 - p, 3); // ease-out cubic
      const cur = from + (num - from) * eased;
      setDisplay(formatAnimatedValue(prefix, cur, suffix));
      if (p < 1) rafRef.current = requestAnimationFrame(tick);
    };

    rafRef.current = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(rafRef.current);
  }, [value, duration]);

  return display;
}

// ── Formatters ──

function parseAnimatedValue(value: string): { prefix: string; num: number; suffix: string } {
  const match = value.match(/^([^\d]*)([\d.,]+)(.*)/);
  if (!match) return { prefix: "", num: 0, suffix: value };
  const num = parseFloat(match[2].replace(/,/g, ""));
  if (isNaN(num)) return { prefix: "", num: 0, suffix: value };
  return { prefix: match[1], num, suffix: match[3].trim() };
}

function formatAnimatedValue(prefix: string, num: number, suffix: string): string {
  const formatted = num >= 100 ? Math.round(num).toLocaleString() : Math.round(num).toLocaleString();
  const body = suffix ? `${formatted} ${suffix}` : formatted;
  return `${prefix}${body}`;
}

/**
 * Compact token total: 万/k/M so wide numbers stay readable.
 * Used by the dashboard providers panel.
 */
export function formatTokenCompact(n: number, lang: string): string {
  if (n <= 0) return "0";
  if (lang.startsWith("zh")) {
    if (n >= 10_000) return `${(n / 10_000).toFixed(1)} 万`;
  } else {
    if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(2)}M`;
    if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  }
  return n.toLocaleString();
}
