import { useTranslation } from "react-i18next";
import {
  Database,
  Gauge,
  Info,
  ScanSearch,
  Zap,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import {
  Tooltip,
  TooltipTrigger,
  TooltipContent,
  TooltipProvider,
} from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import { Skeleton } from "@/components/ui/skeleton";
import type { UsageSummary } from "@/lib/v2-api";

/** Info icon with tooltip — replaces inline description text under titles. */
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

function formatCount(n: number): string {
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

interface MetricCardProps {
  icon: React.ReactNode;
  label: string;
  value: number;
  compactHint?: string;
  hint?: string;
  loading?: boolean;
  accentClass?: string;
  isPercentage?: boolean;
}

function MetricCard({
  icon,
  label,
  value,
  compactHint,
  hint,
  loading,
  accentClass,
  isPercentage,
}: MetricCardProps) {
  return (
    <div className="min-h-[116px] rounded-lg border bg-background p-3">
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
            {isPercentage ? `${value.toFixed(1)}%` : formatCount(value)}
          </span>
          {compactHint && (
            <span className="mt-0.5 text-xs text-muted-foreground">
              {compactHint}
            </span>
          )}
          {hint && (
            <span className="mt-0.5 line-clamp-2 text-[11px] leading-4 text-muted-foreground/75">
              {hint}
            </span>
          )}
        </div>
      )}
    </div>
  );
}

interface MetricSectionProps {
  title: string;
  description: string;
  badge?: string;
  badgeVariant?: "default" | "secondary" | "outline" | "muted";
  empty?: string;
  children: React.ReactNode;
}

function MetricSection({
  title,
  description,
  badge,
  badgeVariant = "outline",
  empty,
  children,
}: MetricSectionProps) {
  return (
    <section className="rounded-lg border bg-card p-4 shadow-sm">
      <div className="mb-3 flex flex-col gap-2 sm:flex-row sm:items-start sm:justify-between">
        <div className="min-w-0">
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="text-sm font-semibold">{title}</h3>
            <InfoTip content={description} />
            {badge && (
              <Badge variant={badgeVariant} className="h-5 px-2 text-[10px]">
                {badge}
              </Badge>
            )}
          </div>
        </div>
      </div>
      {empty ? (
        <div className="flex min-h-[116px] items-center gap-3 rounded-lg border border-dashed bg-muted/25 p-4 text-sm text-muted-foreground">
          <Info className="h-4 w-4 shrink-0" />
          <span>{empty}</span>
        </div>
      ) : (
        <div className="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">{children}</div>
      )}
    </section>
  );
}

interface KpiCardsProps {
  summary?: UsageSummary;
  loading?: boolean;
  section?: "overview" | "provider" | "contextReuse";
}

export function KpiCards({
  summary,
  loading,
  section = "overview",
}: KpiCardsProps) {
  const { t, i18n } = useTranslation();
  const lang = i18n.language;

  const cacheWrite = summary?.totalCacheCreationTokens ?? 0;
  const cacheRead = summary?.totalCacheReadTokens ?? 0;
  const cacheWriteCount = summary?.totalCacheCreationCount ?? 0;
  const cacheHitCount = summary?.totalCacheHitCount ?? 0;
  const hasProviderCacheData =
    summary?.hasCacheData ?? summary?.hasAnthropicData ?? false;
  const hitRate = summary?.cacheHitRate ?? 0;
  const contextReuseNew = summary?.totalContextReuseNewTokens ?? 0;
  const contextReuseRepeated = summary?.totalContextReuseRepeatedTokens ?? 0;
  const contextReuseHitCount = summary?.totalContextReuseHitCount ?? 0;
  const hasContextReuseData = summary?.hasContextReuseData ?? false;
  const contextReuseRate = summary?.contextReuseRate ?? 0;

  if (section === "overview") {
    // Merged into SpendBreakdown — no standalone KPI cards for overview
    return null;
  }

  if (section === "provider") {
    return (
      <MetricSection
        title={t("analyticsSectionProviderCacheTitle")}
        description={t("analyticsSectionProviderCacheDesc")}
        badge={t("analyticsSourceProvider")}
        badgeVariant="secondary"
        empty={
          !loading && !hasProviderCacheData
            ? t("analyticsProviderCacheEmpty")
            : undefined
        }
      >
        <MetricCard
          icon={<Database className="h-4 w-4 text-amber-600 dark:text-amber-400" />}
          label={t("analyticsKpiCacheWrite")}
          value={cacheWrite}
          compactHint={formatCompact(cacheWrite, lang)}
          hint={t("analyticsKpiCacheCreateCount", { count: cacheWriteCount })}
          loading={loading}
          accentClass="bg-amber-500/10"
        />
        <MetricCard
          icon={<Zap className="h-4 w-4 text-violet-600 dark:text-violet-400" />}
          label={t("analyticsKpiCacheRead")}
          value={cacheRead}
          compactHint={formatCompact(cacheRead, lang)}
          hint={t("analyticsKpiCacheHitCount", { count: cacheHitCount })}
          loading={loading}
          accentClass="bg-violet-500/10"
        />
        <MetricCard
          icon={<Gauge className="h-4 w-4 text-cyan-600 dark:text-cyan-400" />}
          label={t("analyticsKpiCacheHitRate")}
          value={hitRate}
          hint={t("analyticsKpiProviderOnly")}
          loading={loading}
          accentClass="bg-cyan-500/10"
          isPercentage
        />
      </MetricSection>
    );
  }

  return (
      <MetricSection
        title={t("analyticsSectionContextReuseTitle")}
        description={t("analyticsSectionContextReuseDesc")}
        badge={t("analyticsSourceEstimate")}
        badgeVariant="muted"
        empty={
          !loading && !hasContextReuseData
            ? t("analyticsContextReuseEmpty")
            : undefined
        }
      >
        <MetricCard
          icon={<ScanSearch className="h-4 w-4 text-sky-600 dark:text-sky-400" />}
          label={t("analyticsKpiContextReuseNew")}
          value={contextReuseNew}
          compactHint={formatCompact(contextReuseNew, lang)}
          hint={t("analyticsKpiContextReuseEstimate")}
          loading={loading}
          accentClass="bg-sky-500/10"
        />
        <MetricCard
          icon={<Zap className="h-4 w-4 text-fuchsia-600 dark:text-fuchsia-400" />}
          label={t("analyticsKpiContextReuseRepeated")}
          value={contextReuseRepeated}
          compactHint={formatCompact(contextReuseRepeated, lang)}
          hint={t("analyticsKpiContextReuseHitCount", { count: contextReuseHitCount })}
          loading={loading}
          accentClass="bg-fuchsia-500/10"
        />
        <MetricCard
          icon={<Gauge className="h-4 w-4 text-teal-600 dark:text-teal-400" />}
          label={t("analyticsKpiContextReuseRate")}
          value={contextReuseRate}
          hint={t("analyticsKpiContextReuseEstimate")}
          loading={loading}
          accentClass="bg-teal-500/10"
          isPercentage
        />
      </MetricSection>
  );
}
