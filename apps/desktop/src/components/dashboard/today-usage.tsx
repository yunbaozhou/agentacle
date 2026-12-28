import { useState } from "react";
import * as Popover from "@radix-ui/react-popover";
import { ArrowRight, ChartNoAxesColumn, ChevronDown } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  useUsageByProviderQuery,
  useUsageSummaryQuery,
} from "@/lib/query/v2-hooks";
import type { UsageFilters } from "@/lib/v2-api";
import { navigate } from "@/lib/workbench";

export function TodayUsage() {
  const { t } = useTranslation();
  return (
    <Popover.Root>
      <Popover.Trigger asChild>
        <Button
          size="sm"
          variant="ghost"
          className="text-muted-foreground data-[state=open]:bg-muted"
        >
          <ChartNoAxesColumn aria-hidden />
          {t("todayUsage.title")}
        </Button>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          align="end"
          sideOffset={8}
          collisionPadding={12}
          aria-label={t("todayUsage.title")}
          className="z-50 max-h-[var(--radix-popover-content-available-height)] w-80 max-w-[calc(100vw-24px)] overflow-y-auto rounded-lg border bg-popover text-sm text-popover-foreground shadow-lg"
        >
          <Summary />
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

function Summary() {
  const { t, i18n } = useTranslation();
  const [expanded, setExpanded] = useState(false);
  // This snapshot covers all gateway traffic, independent of project filters.
  const filters: UsageFilters = {
    timeRange: "today",
    tzOffsetMinutes: new Date().getTimezoneOffset(),
    agents: [],
    providers: [],
    models: [],
    runtimes: [],
  };
  const summary = useUsageSummaryQuery(filters);
  const { data } = summary;

  return (
    <>
      <div className="p-4">
        <h2 className="mb-3 text-xs font-medium text-muted-foreground">
          {t("todayUsage.scope")}
        </h2>
        {summary.isFetching || summary.isPending ? (
          <p role="status">{t("todayUsage.loading")}</p>
        ) : summary.isError || !data ? (
          <LoadError retry={() => summary.refetch()} />
        ) : !data.totalRequests ? (
          <p role="status">{t("todayUsage.empty")}</p>
        ) : (
          <>
            <dl className="flex flex-wrap justify-between gap-3 tabular-nums">
              {(
                [
                  [
                    t("logTokens"),
                    data.totalInputTokens + data.totalCacheCreationTokens + data.totalCacheReadTokens + data.totalOutputTokens,
                  ],
                  [t("analyticsKpiRequests"), data.totalRequests],
                ] as const
              ).map(([label, count]) => (
                <div key={label} className="last:text-right">
                  <dt className="text-xs text-muted-foreground">{label}</dt>
                  <dd className="text-xl font-semibold">
                    {count.toLocaleString(i18n.language)}
                  </dd>
                </div>
              ))}
            </dl>
            <button
              className="mt-3 flex w-full items-center justify-between border-t pt-3 text-xs font-medium"
              aria-expanded={expanded}
              onClick={() => setExpanded(!expanded)}
            >
              {t("todayUsage.breakdown")}
              <ChevronDown size={14} className={expanded ? "rotate-180" : ""} />
            </button>
            {expanded && (
              <div className="mt-3 text-xs tabular-nums">
                <p className="mb-2 flex flex-wrap justify-between gap-1 text-muted-foreground">
                  <span>
                    {t("dashboardTodayTokensInput")}{" "}
                    {(data.totalInputTokens + data.totalCacheCreationTokens + data.totalCacheReadTokens).toLocaleString(i18n.language)}
                  </span>
                  <span>
                    {t("dashboardTodayTokensOutput")}{" "}
                    {data.totalOutputTokens.toLocaleString(i18n.language)}
                  </span>
                </p>
                <ConnectionUsage filters={filters} />
              </div>
            )}
          </>
        )}
      </div>
      <button
        className="flex w-full items-center justify-between border-t px-4 py-3 text-xs font-medium text-primary hover:bg-muted"
        onClick={() => navigate({ page: "analytics" })}
      >
        {t("todayUsage.byProject")}
        <ArrowRight size={14} />
      </button>
    </>
  );
}

function ConnectionUsage({ filters }: { filters: UsageFilters }) {
  const { t, i18n } = useTranslation();
  const query = useUsageByProviderQuery(filters);
  if (query.isPending || query.isFetching)
    return <p role="status">{t("todayUsage.loading")}</p>;
  if (query.isError) return <LoadError retry={() => query.refetch()} />;
  if (!query.data.length) return <p>{t("todayUsage.noConnections")}</p>;

  return (
    <ul className="max-h-40 divide-y overflow-y-auto">
      {query.data.map((row) => {
        const name = row.providerInstanceId
          ? [row.providerName || t("unknown"), row.agentName]
              .filter(Boolean)
              .join(" · ")
          : t("todayUsage.unattributed");
        return (
          <li
            className="flex items-center justify-between gap-3 py-2"
            key={row.providerInstanceId}
          >
            <span className="truncate" title={name}>
              {name}
            </span>
            <span className="shrink-0 font-medium">
              {(row.inputTokens + row.outputTokens).toLocaleString(
                i18n.language,
              )}
            </span>
          </li>
        );
      })}
    </ul>
  );
}

function LoadError({ retry }: { retry: () => void }) {
  const { t } = useTranslation();
  return (
    <div
      role="alert"
      className="flex items-center justify-between gap-2 text-xs"
    >
      {t("todayUsage.error")}
      <button className="shrink-0 text-primary" onClick={retry}>
        {t("deck.retry")}
      </button>
    </div>
  );
}
