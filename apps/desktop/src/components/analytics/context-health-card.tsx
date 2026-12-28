import {
  AlertTriangle,
  CheckCircle2,
  Info,
  TrendingUp,
  type LucideIcon,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Badge } from "@/components/ui/badge";
import { Skeleton } from "@/components/ui/skeleton";
import { cn } from "@/lib/utils";
import type { TrendPoint, UsageSummary } from "@/lib/v2-api";

type HealthStatus = "stable" | "bloated" | "newHeavy" | "insufficient";

interface HealthSignal {
  status: HealthStatus;
  repeatRate: number;
  inputTrendPct: number | null;
  newContextDelta: number | null;
}

interface ContextHealthCardProps {
  summary?: UsageSummary;
  trend: TrendPoint[];
  loading?: boolean;
}

function pctChange(first: number, last: number): number | null {
  if (first <= 0) return last > 0 ? 100 : null;
  return ((last - first) / first) * 100;
}

function avgPerRequest(point: TrendPoint, value: number): number {
  return point.contextSampleCount > 0 ? value / point.contextSampleCount : value;
}

const arrowColor = (n: number) =>
  n > 0 ? "text-emerald-500" : n < 0 ? "text-red-500" : "";

function compactNumber(n: number): React.ReactNode {
  const abs = Math.abs(n);
  const arrow = n > 0 ? "↑" : n < 0 ? "↓" : "";
  const color = arrowColor(n);
  const value =
    abs >= 1_000_000
      ? `${(abs / 1_000_000).toFixed(1)}M`
      : abs >= 1_000
        ? `${(abs / 1_000).toFixed(1)}k`
        : `${Math.round(abs)}`;
  return (
    <>
      {arrow && <span className={color}>{arrow}</span>}
      {value}
    </>
  );
}

function formatTrend(n: number | null): React.ReactNode {
  if (n == null || !Number.isFinite(n)) return "-";
  const arrow = n > 0 ? "↑" : n < 0 ? "↓" : "";
  const color = arrowColor(n);
  return (
    <>
      {arrow && <span className={color}>{arrow}</span>}
      {Math.abs(n).toFixed(1)}%
    </>
  );
}

function calculateHealth(summary: UsageSummary | undefined, trend: TrendPoint[]): HealthSignal {
  const repeatRate = summary?.contextReuseRate ?? 0;
  const points = trend.filter(point => point.contextSampleCount > 0 && point.contextReuseEligibleTokens > 0);

  if (!summary?.hasContextReuseData || points.length < 2) {
    return {
      status: "insufficient",
      repeatRate,
      inputTrendPct: null,
      newContextDelta: null,
    };
  }

  const first = points[0];
  const last = points[points.length - 1];
  const firstInput = avgPerRequest(first, first.contextReuseEligibleTokens);
  const lastInput = avgPerRequest(last, last.contextReuseEligibleTokens);
  const firstNew = avgPerRequest(first, first.contextReuseNewTokens);
  const lastNew = avgPerRequest(last, last.contextReuseNewTokens);
  const inputTrendPct = pctChange(firstInput, lastInput);
  const newTrendPct = pctChange(firstNew, lastNew);
  const newContextDelta = lastNew - firstNew;
  const newContextIsLarge = lastNew >= 1_500 || newContextDelta >= 1_000;
  const inputGrowing = (inputTrendPct ?? 0) >= 15;
  const newGrowing = (newTrendPct ?? 0) >= 15 || newContextDelta >= 1_000;

  if (repeatRate >= 80 && inputGrowing && newGrowing) {
    return { status: "bloated", repeatRate, inputTrendPct, newContextDelta };
  }

  if ((repeatRate < 70 && newContextIsLarge) || (newContextIsLarge && newGrowing)) {
    return { status: "newHeavy", repeatRate, inputTrendPct, newContextDelta };
  }

  return { status: "stable", repeatRate, inputTrendPct, newContextDelta };
}

function statusMeta(
  status: HealthStatus
): {
  icon: LucideIcon;
  labelKey: string;
  descKey: string;
  adviceKey: string;
  badgeClass: string;
  iconClass: string;
} {
  switch (status) {
    case "bloated":
      return {
        icon: AlertTriangle,
        labelKey: "analyticsContextHealthBloated",
        descKey: "analyticsContextHealthBloatedDesc",
        adviceKey: "analyticsContextHealthBloatedAdvice",
        badgeClass: "bg-amber-500/10 text-amber-700 dark:text-amber-300",
        iconClass: "bg-amber-500/10 text-amber-600 dark:text-amber-300",
      };
    case "newHeavy":
      return {
        icon: TrendingUp,
        labelKey: "analyticsContextHealthNewHeavy",
        descKey: "analyticsContextHealthNewHeavyDesc",
        adviceKey: "analyticsContextHealthNewHeavyAdvice",
        badgeClass: "bg-sky-500/10 text-sky-700 dark:text-sky-300",
        iconClass: "bg-sky-500/10 text-sky-600 dark:text-sky-300",
      };
    case "stable":
      return {
        icon: CheckCircle2,
        labelKey: "analyticsContextHealthStable",
        descKey: "analyticsContextHealthStableDesc",
        adviceKey: "analyticsContextHealthStableAdvice",
        badgeClass: "bg-emerald-500/10 text-emerald-700 dark:text-emerald-300",
        iconClass: "bg-emerald-500/10 text-emerald-600 dark:text-emerald-300",
      };
    case "insufficient":
    default:
      return {
        icon: Info,
        labelKey: "analyticsContextHealthInsufficient",
        descKey: "analyticsContextHealthInsufficientDesc",
        adviceKey: "analyticsContextHealthInsufficientAdvice",
        badgeClass: "bg-muted text-muted-foreground",
        iconClass: "bg-muted text-muted-foreground",
      };
  }
}

export function ContextHealthCard({
  summary,
  trend,
  loading,
}: ContextHealthCardProps) {
  const { t } = useTranslation();
  const signal = calculateHealth(summary, trend);
  const meta = statusMeta(signal.status);
  const Icon = meta.icon;

  if (loading) {
    return (
      <section className="rounded-lg border bg-card p-4 shadow-sm">
        <Skeleton className="h-5 w-40" />
        <Skeleton className="mt-3 h-16 w-full" />
      </section>
    );
  }

  const metrics = [
    {
      label: t("analyticsContextHealthRepeatRate"),
      value: `${signal.repeatRate.toFixed(1)}%`,
    },
    {
      label: t("analyticsContextHealthInputTrend"),
      value: formatTrend(signal.inputTrendPct),
    },
    {
      label: t("analyticsContextHealthNewContext"),
      value:
        signal.newContextDelta == null
          ? "-"
          : compactNumber(signal.newContextDelta),
    },
  ];

  return (
    <section className="rounded-lg border bg-card p-4 shadow-sm">
      <div className="flex flex-col gap-4 lg:flex-row lg:items-start lg:justify-between">
        <div className="flex min-w-0 gap-3">
          <div
            className={cn(
              "flex h-10 w-10 shrink-0 items-center justify-center rounded-lg",
              meta.iconClass
            )}
          >
            <Icon className="h-5 w-5" />
          </div>
          <div className="min-w-0">
            <div className="flex flex-wrap items-center gap-2">
              <h3 className="text-sm font-semibold">
                {t("analyticsContextHealthTitle")}
              </h3>
              <Badge variant="muted" className={cn("h-5 px-2 text-[10px]", meta.badgeClass)}>
                {t(meta.labelKey)}
              </Badge>
            </div>
            <p className="mt-1 max-w-3xl text-xs leading-5 text-muted-foreground">
              {t(meta.descKey)}
            </p>
            <p className="mt-2 max-w-3xl text-xs leading-5 text-muted-foreground/80">
              {t(meta.adviceKey)}
            </p>
          </div>
        </div>

        <div className="grid min-w-[260px] grid-cols-3 gap-2">
          {metrics.map((metric) => (
            <div key={metric.label} className="rounded-md border bg-background px-3 py-2">
              <div className="truncate text-[10px] text-muted-foreground">
                {metric.label}
              </div>
              <div className="mt-1 truncate text-sm font-semibold tabular-nums">
                {metric.value}
              </div>
            </div>
          ))}
        </div>
      </div>
    </section>
  );
}
