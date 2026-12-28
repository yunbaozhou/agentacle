import { ClaudeDesktopProfile } from "./claude-desktop-profile";
import type { TFunction } from "i18next";
import type { LucideIcon } from "lucide-react";
import { Activity, Server, ShieldCheck } from "lucide-react";

import { Switch } from "@/components/ui/switch";
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { Info } from "lucide-react";
import { cn } from "@/lib/utils";
import {
  useClaudePluginCompatStatusQuery,
  useSetClaudePluginCompatMutation,
} from "@/lib/query/v2-hooks";

interface ClaudePluginTabProps {
  t: TFunction;
}

export function ClaudePluginTab({ t }: ClaudePluginTabProps) {
  const { data: compatStatus, isLoading: compatLoading } =
    useClaudePluginCompatStatusQuery();
  const setCompat = useSetClaudePluginCompatMutation();
  const compatBusy = compatLoading || setCompat.isPending;

  return (
    <div className="space-y-4">
      <div className="flex items-start justify-between gap-4">
        <p className="text-sm font-medium">
          {compatStatus?.enabled
            ? t("claudePluginCompatOn")
            : t("claudePluginCompatOff")}
        </p>
        <Switch
          checked={!!compatStatus?.enabled}
          disabled={compatBusy}
          onCheckedChange={(checked) => setCompat.mutate(checked)}
          aria-label={t("claudePluginCompatTitle")}
        />
      </div>

      <div className="space-y-2 rounded-md border border-border bg-muted/20 p-3">
        <StatusRow
          icon={Server}
          label={t("claudePluginCompatGateway")}
          value={compatStatus?.gatewayAddress || t("loading")}
        />
        <StatusRow
          icon={ShieldCheck}
          label={t("claudePluginCompatSyncStatus")}
          value={
            compatStatus?.enabled
              ? compatStatus.synced
                ? t("claudePluginCompatSynced")
                : t("claudePluginCompatDrifted")
              : t("notEnabled")
          }
        />
        {compatStatus?.enabled && compatStatus.gatewayRunning && (
          <StatusRow
            icon={Activity}
            label={t("claudePluginCompatRouted")}
            value={
              compatStatus.routedRequestCount != null
                ? `${compatStatus.routedRequestCount} ${t("times")}${compatStatus.lastRequestAt ? ` · ${relativeTime(compatStatus.lastRequestAt, t)}` : ""}`
                : "—"
            }
          />
        )}
      </div>

      {compatStatus?.issue ? (
        <p className="rounded-md border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-300">
          {t(compatStatus.issue)}
        </p>
      ) : null}

      {compatStatus?.enabled &&
      compatStatus.gatewayRunning &&
      compatStatus.routedRequestCount === 0 ? (
        <p className="rounded-md border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-300">
          {t("claudePluginCompatNoHit")}
        </p>
      ) : null}
      <ClaudeDesktopProfile t={t} />
    </div>
  );
}

/* ─── Helpers ─── */

function relativeTime(iso: string, _t: TFunction): string {
  const diffSec = Math.floor((Date.now() - new Date(iso).getTime()) / 1000);
  if (diffSec < 5) return _t("justNow");
  if (diffSec < 60) return _t("timeAgo", { time: `${diffSec}s` });
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return _t("timeAgo", { time: `${diffMin}m` });
  const diffHour = Math.floor(diffMin / 60);
  return _t("timeAgo", { time: `${diffHour}h` });
}

function StatusRow({
  icon: Icon,
  label,
  value,
  valueClassName,
}: {
  icon: LucideIcon;
  label: string;
  value: string;
  valueClassName?: string;
}) {
  return (
    <div className="flex items-center justify-between gap-3 rounded-md px-3 py-2 transition-colors hover:bg-muted/50">
      <div className="flex min-w-0 items-center gap-2 text-sm text-muted-foreground">
        <Icon className="h-4 w-4 shrink-0" strokeWidth={1.5} />
        <span className="truncate">{label}</span>
      </div>
      <span className={cn("text-sm font-medium", valueClassName)}>{value}</span>
    </div>
  );
}
