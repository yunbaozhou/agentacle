import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { Info } from "lucide-react";
import {
  AreaChart,
  Area,
  Line,
  XAxis,
  YAxis,
  CartesianGrid,
  Tooltip,
  ResponsiveContainer,
  Legend,
} from "recharts";
import { Skeleton } from "@/components/ui/skeleton";
import {
  Tooltip as TooltipRoot,
  TooltipTrigger,
  TooltipContent,
  TooltipProvider,
} from "@/components/ui/tooltip";
import type { TrendPoint } from "@/lib/v2-api";

function formatAxis(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${(n / 1_000).toFixed(1)}k`;
  return String(n);
}

function formatTimeLabel(ts: string, isDaily: boolean): string {
  try {
    // Strip trailing 'Z' (UTC indicator) — the backend shifts the stored UTC
    // time to local time via tz_offset_minutes before bucketing, so the value
    // represents local time regardless of the suffix.
    const localTs = ts.endsWith("Z") ? ts.slice(0, -1) : ts;
    const d = new Date(localTs);
    if (isDaily) {
      return `${d.getMonth() + 1}/${d.getDate()}`;
    }
    return `${String(d.getHours()).padStart(2, "0")}:00`;
  } catch {
    return ts;
  }
}

/** Legend & tooltip sort order for the input-breakdown chart. */
const INPUT_BREAKDOWN_ORDER = [
  "messageInput",
  "toolDefinitionInput",
  "toolResultInput",
  "otherInput",
  "totalInput",
  "output",
] as const;

/** Shared custom legend: every item renders as a filled color rect. */
function CustomLegend({
  payload,
  sortOrder,
}: {
  payload?: readonly any[];
  sortOrder?: readonly string[];
}) {
  if (!payload) return null;
  const entries = sortOrder
    ? sortOrder.map((key) => payload.find((p: any) => p.dataKey === key)).filter(Boolean)
    : payload;
  return (
    <ul
      style={{
        display: "flex",
        justifyContent: "center",
        flexWrap: "wrap",
        columnGap: 16,
        rowGap: 4,
        fontSize: 12,
        listStyle: "none",
        padding: 0,
        margin: 0,
      }}
    >
      {entries.map((entry: any, i: number) => (
        <li
          key={i}
          style={{ display: "flex", alignItems: "center", gap: 4 }}
        >
          <svg width="12" height="12" style={{ flexShrink: 0 }}>
            <rect
              width="12"
              height="12"
              fill={entry.color}
              rx="2"
            />
          </svg>
          <span>{entry.value}</span>
        </li>
      ))}
    </ul>
  );
}

interface TrendChartProps {
  title: string;
  description?: string;
  data: TrendPoint[];
  isDaily: boolean;
  loading?: boolean;
  showCache?: boolean;
  showContextReuse?: boolean;
  showInputBreakdown?: boolean;
}

function ChartHeader({
  title,
  description,
}: {
  title: string;
  description?: string;
}) {
  return (
    <div className="mb-3 flex items-center gap-1.5">
      <h3 className="text-sm font-semibold">{title}</h3>
      {description && (
        <TooltipProvider delayDuration={200}>
          <TooltipRoot>
            <TooltipTrigger asChild>
              <Info className="h-3.5 w-3.5 cursor-help text-muted-foreground/60 hover:text-muted-foreground transition-colors" />
            </TooltipTrigger>
            <TooltipContent side="top" align="start" className="max-w-[320px]">
              <p className="text-xs leading-5">{description}</p>
            </TooltipContent>
          </TooltipRoot>
        </TooltipProvider>
      )}
    </div>
  );
}

function TrendChart({
  title,
  description,
  data,
  isDaily,
  loading,
  showCache,
  showContextReuse,
  showInputBreakdown,
}: TrendChartProps) {
  const { t } = useTranslation();

  const chartData = useMemo(
    () =>
      data.map((p) => ({
        cacheHitRate: p.cachePromptTokens > 0 ? 100 * p.cacheReadTokens / p.cachePromptTokens : null,
        contextReuseRate:
          p.contextReuseEligibleTokens > 0
            ? (p.contextReuseRepeatedTokens / p.contextReuseEligibleTokens) * 100
            : 0,
        time: formatTimeLabel(p.timestamp, isDaily),
        input: p.inputTokens,
        output: p.outputTokens,
        cacheCreate: p.cacheCreationTokens,
        cacheRead: p.cacheReadTokens,
        contextReuseNew: p.contextReuseNewTokens,
        contextReuseRepeated: p.contextReuseRepeatedTokens,
        messageInput: p.messageInputTokens,
        toolDefinitionInput: p.toolDefinitionInputTokens,
        toolResultInput: p.toolResultInputTokens,
        otherInput: p.otherInputTokens,
        totalInput: p.inputTokens + p.cacheCreationTokens + p.cacheReadTokens,
      })),
    [data, isDaily]
  );

  if (loading) {
    return (
      <div className="rounded-lg border bg-card p-4 shadow-sm">
        <ChartHeader title={title} description={description} />
        <Skeleton className="h-[240px] w-full" />
      </div>
    );
  }

  if (data.length === 0) {
    return (
      <div className="rounded-lg border bg-card p-4 shadow-sm">
        <ChartHeader title={title} description={description} />
        <div className="flex h-[240px] items-center justify-center text-sm text-muted-foreground">
          {t("analyticsChartEmpty")}
        </div>
      </div>
    );
  }

  return (
    <div className="rounded-lg border bg-card p-4 shadow-sm">
      <ChartHeader title={title} description={description} />
      <ResponsiveContainer width="100%" height={240}>
        {showCache || showContextReuse ? (
          <AreaChart data={chartData}>
            <defs>
              <linearGradient id="cacheCreateGrad" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="#f59e0b" stopOpacity={0.3} />
                <stop offset="95%" stopColor="#f59e0b" stopOpacity={0} />
              </linearGradient>
              <linearGradient id="cacheReadGrad" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="#8b5cf6" stopOpacity={0.35} />
                <stop offset="95%" stopColor="#8b5cf6" stopOpacity={0} />
              </linearGradient>
              <linearGradient id="contextReuseNewGrad" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="#0ea5e9" stopOpacity={0.3} />
                <stop offset="95%" stopColor="#0ea5e9" stopOpacity={0} />
              </linearGradient>
              <linearGradient id="contextReuseRepeatedGrad" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="#d946ef" stopOpacity={0.3} />
                <stop offset="95%" stopColor="#d946ef" stopOpacity={0} />
              </linearGradient>
            </defs>
            <CartesianGrid strokeDasharray="3 3" stroke="hsl(var(--border))" />
            <XAxis
              dataKey="time"
              tick={{ fontSize: 11 }}
              stroke="hsl(var(--muted-foreground))"
            />
            <YAxis
              yAxisId="tokens"
              tick={{ fontSize: 11 }}
              tickFormatter={formatAxis}
              stroke="hsl(var(--muted-foreground))"
              width={50}
            />
            {(showCache || showContextReuse) && (
              <YAxis
                yAxisId="percent"
                domain={[0, 100]}
                hide
              />
            )}
            <Tooltip
              contentStyle={{
                backgroundColor: "hsl(var(--popover))",
                border: "1px solid hsl(var(--border))",
                borderRadius: "8px",
                fontSize: "12px",
              }}
              labelStyle={{ color: "hsl(var(--popover-foreground))" }}
              formatter={(value: unknown, name: unknown) =>
                typeof value === "number"
                  ? name === t("analyticsChartCacheHitRate") ||
                    name === t("analyticsChartContextReuseRate")
                    ? `${value.toFixed(1)}%`
                    : formatAxis(value)
                  : String(value)
              }
            />
            <Legend
              wrapperStyle={{ fontSize: "12px" }}
              content={({ payload }) => <CustomLegend payload={payload} />}
            />
            {showCache && (
              <>
                <Area
                  yAxisId="tokens"
                  type="monotone"
                  dataKey="cacheCreate"
                  name={t("analyticsChartCacheCreate")}
                  stroke="#f59e0b"
                  strokeWidth={2}
                  fill="url(#cacheCreateGrad)"
                />
                <Area
                  yAxisId="tokens"
                  type="monotone"
                  dataKey="cacheRead"
                  name={t("analyticsChartCacheHit")}
                  stroke="#8b5cf6"
                  strokeWidth={2}
                  fill="url(#cacheReadGrad)"
                />
                <Line
                  yAxisId="percent"
                  type="monotone"
                  dataKey="cacheHitRate"
                  name={t("analyticsChartCacheHitRate")}
                  stroke="#0891b2"
                  strokeWidth={2}
                  dot={false}
                  activeDot={{ r: 3 }}
                />
              </>
            )}
            {showContextReuse && (
              <>
                <Area
                  yAxisId="tokens"
                  type="monotone"
                  dataKey="contextReuseNew"
                  name={t("analyticsChartContextReuseNew")}
                  stroke="#0ea5e9"
                  strokeWidth={2}
                  fill="url(#contextReuseNewGrad)"
                />
                <Area
                  yAxisId="tokens"
                  type="monotone"
                  dataKey="contextReuseRepeated"
                  name={t("analyticsChartContextReuseRepeated")}
                  stroke="#d946ef"
                  strokeWidth={2}
                  fill="url(#contextReuseRepeatedGrad)"
                />
                <Line
                  yAxisId="percent"
                  type="monotone"
                  dataKey="contextReuseRate"
                  name={t("analyticsChartContextReuseRate")}
                  stroke="#0f766e"
                  strokeWidth={2}
                  dot={false}
                  activeDot={{ r: 3 }}
                />
              </>
            )}
          </AreaChart>
        ) : showInputBreakdown ? (
          <AreaChart data={chartData}>
            <defs>
              <linearGradient id="messageInputGrad" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="#3b82f6" stopOpacity={0.35} />
                <stop offset="95%" stopColor="#3b82f6" stopOpacity={0} />
              </linearGradient>
              <linearGradient id="toolDefInputGrad" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="#f97316" stopOpacity={0.3} />
                <stop offset="95%" stopColor="#f97316" stopOpacity={0} />
              </linearGradient>
              <linearGradient id="toolResultInputGrad" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="#e11d48" stopOpacity={0.3} />
                <stop offset="95%" stopColor="#e11d48" stopOpacity={0} />
              </linearGradient>
              <linearGradient id="otherInputGrad" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="#64748b" stopOpacity={0.3} />
                <stop offset="95%" stopColor="#64748b" stopOpacity={0} />
              </linearGradient>
              <linearGradient id="outputGrad" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="#10b981" stopOpacity={0.3} />
                <stop offset="95%" stopColor="#10b981" stopOpacity={0} />
              </linearGradient>
              <linearGradient id="totalInputGrad" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="#8b5cf6" stopOpacity={0.25} />
                <stop offset="95%" stopColor="#8b5cf6" stopOpacity={0} />
              </linearGradient>
            </defs>
            <CartesianGrid strokeDasharray="3 3" stroke="hsl(var(--border))" />
            <XAxis
              dataKey="time"
              tick={{ fontSize: 11 }}
              stroke="hsl(var(--muted-foreground))"
            />
            <YAxis
              tick={{ fontSize: 11 }}
              tickFormatter={formatAxis}
              stroke="hsl(var(--muted-foreground))"
              width={50}
            />
            <Tooltip
              contentStyle={{
                backgroundColor: "hsl(var(--popover))",
                border: "1px solid hsl(var(--border))",
                borderRadius: "8px",
                fontSize: "12px",
              }}
              labelStyle={{ color: "hsl(var(--popover-foreground))" }}
              formatter={(value: unknown) =>
                typeof value === "number" ? formatAxis(value) : String(value)
              }
            />
            <Legend
              wrapperStyle={{ fontSize: "12px" }}
              content={({ payload }) => (
                <CustomLegend
                  payload={payload}
                  sortOrder={INPUT_BREAKDOWN_ORDER}
                />
              )}
            />
            <Area
              type="monotone"
              dataKey="messageInput"
              name={t("analyticsChartMessageInput")}
              stroke="#3b82f6"
              strokeWidth={2}
              fill="url(#messageInputGrad)"
              stackId="input"
            />
            <Area
              type="monotone"
              dataKey="toolDefinitionInput"
              name={t("analyticsChartToolDefinitionInput")}
              stroke="#f97316"
              strokeWidth={2}
              fill="url(#toolDefInputGrad)"
              stackId="input"
            />
            <Area
              type="monotone"
              dataKey="toolResultInput"
              name={t("analyticsChartToolResultInput")}
              stroke="#e11d48"
              strokeWidth={2}
              fill="url(#toolResultInputGrad)"
              stackId="input"
            />
            <Area
              type="monotone"
              dataKey="otherInput"
              name={t("analyticsChartOtherInput")}
              stroke="#64748b"
              strokeWidth={2}
              fill="url(#otherInputGrad)"
              stackId="input"
            />
            <Area
              type="monotone"
              dataKey="totalInput"
              name={t("analyticsChartTotalInput")}
              stroke="#8b5cf6"
              strokeWidth={2.5}
              fill="url(#totalInputGrad)"
            />
            <Area
              type="monotone"
              dataKey="output"
              name={t("analyticsChartOutput")}
              stroke="#10b981"
              strokeWidth={2}
              fill="url(#outputGrad)"
            />
          </AreaChart>
        ) : (
          <AreaChart data={chartData}>
            <defs>
              <linearGradient id="inputGrad" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="#3b82f6" stopOpacity={0.3} />
                <stop offset="95%" stopColor="#3b82f6" stopOpacity={0} />
              </linearGradient>
              <linearGradient id="outputGradSimple" x1="0" y1="0" x2="0" y2="1">
                <stop offset="5%" stopColor="#10b981" stopOpacity={0.3} />
                <stop offset="95%" stopColor="#10b981" stopOpacity={0} />
              </linearGradient>
            </defs>
            <CartesianGrid strokeDasharray="3 3" stroke="hsl(var(--border))" />
            <XAxis
              dataKey="time"
              tick={{ fontSize: 11 }}
              stroke="hsl(var(--muted-foreground))"
            />
            <YAxis
              tick={{ fontSize: 11 }}
              tickFormatter={formatAxis}
              stroke="hsl(var(--muted-foreground))"
              width={50}
            />
            <Tooltip
              contentStyle={{
                backgroundColor: "hsl(var(--popover))",
                border: "1px solid hsl(var(--border))",
                borderRadius: "8px",
                fontSize: "12px",
              }}
              labelStyle={{ color: "hsl(var(--popover-foreground))" }}
              formatter={(value: unknown) =>
                typeof value === "number" ? formatAxis(value) : String(value)
              }
            />
            <Legend
              wrapperStyle={{ fontSize: "12px" }}
              content={({ payload }) => <CustomLegend payload={payload} />}
            />
            <Area
              type="monotone"
              dataKey="input"
              name={t("analyticsChartInput")}
              stroke="#3b82f6"
              strokeWidth={2}
              fill="url(#inputGrad)"
            />
            <Area
              type="monotone"
              dataKey="output"
              name={t("analyticsChartOutput")}
              stroke="#10b981"
              strokeWidth={2}
              fill="url(#outputGradSimple)"
            />
          </AreaChart>
        )}
      </ResponsiveContainer>
    </div>
  );
}

interface TrendChartsProps {
  data: TrendPoint[];
  isDaily: boolean;
  section?: "overview" | "provider" | "contextReuse";
  loading?: boolean;
}

export function TrendCharts({
  data,
  isDaily,
  section = "overview",
  loading,
}: TrendChartsProps) {
  const { t } = useTranslation();

  if (section === "overview") {
    return (
      <TrendChart
        title={t("analyticsChartTokenTitle")}
        description={t("analyticsChartTokenDesc")}
        data={data}
        isDaily={isDaily}
        loading={loading}
        showInputBreakdown
      />
    );
  }

  if (section === "provider") {
    return (
      <TrendChart
        title={t("analyticsChartCacheTitle")}
        description={t("analyticsChartProviderCacheDesc")}
        data={data}
        isDaily={isDaily}
        loading={loading}
        showCache
      />
    );
  }

  return (
    <TrendChart
      title={t("analyticsChartContextReuseTitle")}
      description={t("analyticsChartContextReuseDesc")}
      data={data}
      isDaily={isDaily}
      loading={loading}
      showContextReuse
    />
  );
}
