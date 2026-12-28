import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import {
  Activity,
  ArrowDown,
  ArrowUp,
  Info,
  Lightbulb,
  MessageSquareText,
  Repeat2,
  Wrench,
  Database,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Skeleton } from "@/components/ui/skeleton";
import {
  Tooltip,
  TooltipTrigger,
  TooltipContent,
  TooltipProvider,
} from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import type { UsageSummary } from "@/lib/v2-api";

function formatNumber(n: number): string {
  return n.toLocaleString();
}

function formatCompact(n: number, lang: string): string {
  if (n === 0) return "";
  if (lang.startsWith("zh")) {
    if (n >= 10_000) {
      return `≈ ${(n / 10_000).toFixed(2)} 万`;
    }
  } else {
    if (n >= 1_000_000) return `≈ ${(n / 1_000_000).toFixed(2)}M`;
    if (n >= 1_000) return `≈ ${(n / 1_000).toFixed(1)}k`;
  }
  return "";
}

function pct(value: number, total: number): number {
  if (total <= 0 || value <= 0) return 0;
  return (value / total) * 100;
}

function clampPct(value: number): number {
  return Math.max(2, Math.min(100, value));
}

function adviceKey(summary?: UsageSummary): string {
  if (!summary || summary.totalRequests === 0) {
    return "analyticsSpendAdviceEmpty";
  }

  const totalMeasured =
    summary.totalInputTokens +
    summary.totalOutputTokens +
    summary.totalCacheCreationTokens +
    summary.totalCacheReadTokens;
  const outputShare = pct(summary.totalOutputTokens, totalMeasured);
  const prompt = totalMeasured - summary.totalOutputTokens;
  const inputShare = pct(prompt, totalMeasured);
  const avgInput = prompt / Math.max(1, summary.reportedRequests);

  if (
    summary.hasContextReuseData &&
    summary.contextReuseRate >= 70 &&
    avgInput >= 8000
  ) {
    return "analyticsSpendAdviceContextBloat";
  }

  if (outputShare >= 45) {
    return "analyticsSpendAdviceOutputHeavy";
  }

  if (inputShare >= 70) {
    return "analyticsSpendAdviceInputHeavy";
  }

  if (summary.hasCacheData && summary.cacheHitRate >= 45) {
    return "analyticsSpendAdviceCacheHealthy";
  }

  return "analyticsSpendAdviceBalanced";
}

/** Info icon with tooltip — used to replace inline description text under titles. */
function InfoTip({ content }: { content: string }) {
  return (
    <TooltipProvider delayDuration={200}>
      <Tooltip>
        <TooltipTrigger asChild>
          <Info className="h-3.5 w-3.5 cursor-help text-muted-foreground/60 hover:text-muted-foreground transition-colors" />
        </TooltipTrigger>
        <TooltipContent side="top" align="start" className="max-w-[320px]">
          <p className="text-xs leading-5">{content}</p>
        </TooltipContent>
      </Tooltip>
    </TooltipProvider>
  );
}

interface MiniCardProps {
  icon: React.ReactNode;
  label: string;
  value: number;
  compactHint?: string;
  loading?: boolean;
  accentClass?: string;
}

function MiniCard({
  icon,
  label,
  value,
  compactHint,
  loading,
  accentClass,
}: MiniCardProps) {
  return (
    <div className="rounded-lg border bg-background p-3">
      <div className="flex items-center gap-2">
        <div
          className={cn(
            "flex h-8 w-8 shrink-0 items-center justify-center rounded-md",
            accentClass ?? "bg-muted"
          )}
        >
          {icon}
        </div>
        <span className="truncate text-sm font-medium text-muted-foreground">
          {label}
        </span>
      </div>
      {loading ? (
        <Skeleton className="mt-3 h-7 w-24" />
      ) : (
        <div className="mt-3 flex min-w-0 flex-col">
          <span className="truncate text-2xl font-bold tabular-nums tracking-tight">
            {formatNumber(value)}
          </span>
          {compactHint && (
            <span className="mt-0.5 text-xs text-muted-foreground">
              {compactHint}
            </span>
          )}
        </div>
      )}
    </div>
  );
}

export function SpendBreakdown({
  summary,
  loading,
}: {
  summary?: UsageSummary;
  loading?: boolean;
}) {
  const { t, i18n } = useTranslation();
  const lang = i18n.language;

  const measuredTotal =
    (summary?.totalInputTokens ?? 0) +
    (summary?.totalOutputTokens ?? 0) +
    (summary?.totalCacheCreationTokens ?? 0) +
    (summary?.totalCacheReadTokens ?? 0);

  const input = measuredTotal - (summary?.totalOutputTokens ?? 0);
  const output = summary?.totalOutputTokens ?? 0;
  const requests = summary?.totalRequests ?? 0;

  // ── Context composition ──────────────────────────────────────────
  const contextTotal =
    (summary?.totalContextReuseNewTokens ?? 0) +
    (summary?.totalContextReuseRepeatedTokens ?? 0);
  const contextNewPct = pct(summary?.totalContextReuseNewTokens ?? 0, contextTotal);
  const contextRepeatedPct = pct(
    summary?.totalContextReuseRepeatedTokens ?? 0,
    contextTotal
  );

  // ── Input breakdown ──────────────────────────────────────────────
  const inputBreakdownTotal =
    (summary?.totalMessageInputTokens ?? 0) +
    (summary?.totalToolDefinitionInputTokens ?? 0) +
    (summary?.totalToolResultInputTokens ?? 0) +
    (summary?.totalOtherInputTokens ?? 0);
  const inputBreakdownItems = useMemo(
    () =>
      [
        {
          key: "message",
          label: t("analyticsSpendMessageInput"),
          value: summary?.totalMessageInputTokens ?? 0,
          className: "bg-blue-500",
          icon: <MessageSquareText className="h-3.5 w-3.5" />,
        },
        {
          key: "toolDefinition",
          label: t("analyticsSpendToolDefinitionInput"),
          value: summary?.totalToolDefinitionInputTokens ?? 0,
          className: "bg-orange-500",
          icon: <Wrench className="h-3.5 w-3.5" />,
        },
        {
          key: "toolResult",
          label: t("analyticsSpendToolResultInput"),
          value: summary?.totalToolResultInputTokens ?? 0,
          className: "bg-rose-500",
          icon: <Wrench className="h-3.5 w-3.5" />,
        },
        {
          key: "other",
          label: t("analyticsSpendOtherInput"),
          value: summary?.totalOtherInputTokens ?? 0,
          className: "bg-slate-500",
          icon: <Database className="h-3.5 w-3.5" />,
        },
      ].filter((item) => item.value > 0),
    [summary, t]
  );

  return (
    <section className="rounded-lg border bg-card p-4 shadow-sm">
      {/* ── Header row: title + info tip + badge + total ─────────── */}
      <div className="mb-4 flex flex-col gap-2 sm:flex-row sm:items-start sm:justify-between">
        <div className="flex items-center gap-1.5">
          <h3 className="text-sm font-semibold">
            {t("analyticsSectionOverviewTitle")}
          </h3>
          <InfoTip content={t("analyticsSpendDesc")} />
          <Badge variant="outline" className="h-5 px-2 text-[10px]">
            {t("meter.reported")} {summary?.reportedRequests ?? 0} / {requests}
          </Badge>
        </div>
        <div className="text-left sm:text-right">
          <p className="text-[11px] text-muted-foreground">
            {t("analyticsSpendTotal")}
          </p>
          {loading ? (
            <Skeleton className="mt-1 h-8 w-32" />
          ) : (
            <>
              <p className="text-2xl font-semibold tabular-nums">
                {formatNumber(measuredTotal)}
              </p>
              {formatCompact(measuredTotal, lang) && (
                <p className="mt-0.5 text-xs text-muted-foreground">
                  {formatCompact(measuredTotal, lang)}
                </p>
              )}
            </>
          )}
        </div>
      </div>

      {loading ? (
        <div className="space-y-3">
          <div className="grid gap-3 sm:grid-cols-3">
            <Skeleton className="h-[92px] w-full" />
            <Skeleton className="h-[92px] w-full" />
            <Skeleton className="h-[92px] w-full" />
          </div>
          <Skeleton className="h-16 w-full" />
        </div>
      ) : measuredTotal === 0 && requests === 0 ? (
        <div className="rounded-lg border border-dashed bg-muted/25 p-4 text-sm text-muted-foreground">
          {t("analyticsSpendEmpty")}
        </div>
      ) : (
        <div className="space-y-4">
          <p className="text-xs text-muted-foreground">
            {t("meter.estimated")} {summary?.estimatedRequests ?? 0} · {t("meter.unknown")} {requests - (summary?.reportedRequests ?? 0) - (summary?.estimatedRequests ?? 0)}
          </p>
          {/* ── Three metric cards ────────────────────────────────── */}
          <div className="grid gap-3 sm:grid-cols-3">
            <MiniCard
              icon={<ArrowDown className="h-4 w-4 text-blue-600 dark:text-blue-400" />}
              label={t("analyticsKpiInput")}
              value={input}
              compactHint={formatCompact(input, lang)}
              loading={loading}
              accentClass="bg-blue-500/10"
            />
            <MiniCard
              icon={<ArrowUp className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />}
              label={t("analyticsKpiOutput")}
              value={output}
              compactHint={formatCompact(output, lang)}
              loading={loading}
              accentClass="bg-emerald-500/10"
            />
            <MiniCard
              icon={<Activity className="h-4 w-4 text-slate-600 dark:text-slate-300" />}
              label={t("analyticsKpiRequests")}
              value={requests}
              loading={loading}
              accentClass="bg-slate-500/10"
            />
          </div>

          {/* ── Context composition ───────────────────────────────── */}
          {summary?.hasContextReuseData && contextTotal > 0 && (
            <div className="rounded-lg border bg-background p-3">
              <div className="flex items-center gap-2">
                <Repeat2 className="h-4 w-4 text-teal-600 dark:text-teal-400" />
                <span className="text-xs font-medium">
                  {t("analyticsSpendContextMix")}
                </span>
                <Badge variant="muted" className="h-5 px-2 text-[10px]">
                  {t("analyticsSourceEstimate")}
                </Badge>
              </div>
              <div className="mt-3 flex h-2 overflow-hidden rounded-full bg-muted">
                <div
                  className="bg-sky-500"
                  style={{ width: `${clampPct(contextNewPct)}%` }}
                />
                <div
                  className="bg-fuchsia-500"
                  style={{ width: `${clampPct(contextRepeatedPct)}%` }}
                />
              </div>
              <div className="mt-2 flex flex-wrap gap-x-4 gap-y-1 text-[11px] text-muted-foreground">
                <span>
                  {t("analyticsSpendContextNew")}:{" "}
                  <b className="font-medium text-foreground">
                    {contextNewPct.toFixed(1)}%
                  </b>
                </span>
                <span>
                  {t("analyticsSpendContextRepeated")}:{" "}
                  <b className="font-medium text-foreground">
                    {contextRepeatedPct.toFixed(1)}%
                  </b>
                </span>
              </div>
            </div>
          )}

          {/* ── Input composition ─────────────────────────────────── */}
          {summary?.hasInputBreakdownData && inputBreakdownTotal > 0 && (
            <div className="rounded-lg border bg-background p-3">
              <div className="flex items-center gap-2">
                <MessageSquareText className="h-4 w-4 text-blue-600 dark:text-blue-400" />
                <span className="text-xs font-medium">
                  {t("analyticsSpendInputMix")}
                </span>
                <Badge variant="muted" className="h-5 px-2 text-[10px]">
                  {t("analyticsSourceEstimate")}
                </Badge>
              </div>
              <div className="mt-3 flex h-2 overflow-hidden rounded-full bg-muted">
                {inputBreakdownItems.map((item) => (
                  <div
                    key={item.key}
                    className={item.className}
                    style={{ width: `${clampPct(pct(item.value, inputBreakdownTotal))}%` }}
                  />
                ))}
              </div>
              <div className="mt-3 grid gap-2 sm:grid-cols-2 xl:grid-cols-4">
                {inputBreakdownItems.map((item) => (
                  <div key={item.key} className="rounded-md border bg-muted/20 p-2">
                    <div className="flex items-center gap-1.5 text-muted-foreground">
                      <span className={cn("rounded p-1 text-white", item.className)}>
                        {item.icon}
                      </span>
                      <span className="truncate text-[11px] font-medium">
                        {item.label}
                      </span>
                    </div>
                    <div className="mt-1 flex items-center justify-between gap-2 text-[11px]">
                      <span className="font-medium tabular-nums text-foreground">
                        {formatNumber(item.value)}
                      </span>
                      <span className="tabular-nums text-muted-foreground">
                        {pct(item.value, inputBreakdownTotal).toFixed(1)}%
                      </span>
                    </div>
                  </div>
                ))}
              </div>
            </div>
          )}

          {/* ── Smart advice ──────────────────────────────────────── */}
          <div className="flex gap-2 rounded-lg border bg-muted/25 p-3 text-xs leading-5 text-muted-foreground">
            <Lightbulb className="mt-0.5 h-4 w-4 shrink-0 text-amber-600 dark:text-amber-400" />
            <span>{t(adviceKey(summary))}</span>
          </div>
        </div>
      )}
    </section>
  );
}
