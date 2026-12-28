import { useTranslation } from "react-i18next";
import { Terminal, CheckCircle2, AlertCircle } from "lucide-react";
import { Switch } from "@/components/ui/switch";
import {
  useTakeoverStatusQuery,
  useSetTakeoverMutation,
} from "@/lib/query/v2-hooks";

/**
 * "Claude takeover" banner: shows whether the bare `claude` command routes
 * through Agentacle, with a toggle to enable/disable it. Enabling installs shims
 * and adds Agentacle's bin dir to PATH; the change only affects newly-opened
 * terminals, which the hint makes explicit.
 */
export function TakeoverBanner() {
  const { t } = useTranslation();
  const { data: status, isLoading } = useTakeoverStatusQuery();
  const setTakeover = useSetTakeoverMutation();

  if (isLoading || !status) return null;

  const enabled = status.enabled;

  return (
    <div
      className={
        enabled
          ? "mb-5 flex items-start gap-3 rounded-xl border border-primary/30 bg-primary/5 p-4"
          : "mb-5 flex items-start gap-3 rounded-xl border border-amber-300 bg-amber-50 p-4 dark:border-amber-900/60 dark:bg-amber-950/30"
      }
    >
      <div className="mt-0.5">
        {enabled ? (
          <CheckCircle2 className="h-5 w-5 text-primary" />
        ) : (
          <AlertCircle className="h-5 w-5 text-amber-600 dark:text-amber-400" />
        )}
      </div>
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2 text-sm font-semibold">
          <Terminal className="h-4 w-4" />
          {t("v2TakeoverTitle")}
          <span
            className={
              enabled
                ? "rounded-full bg-primary/15 px-2 py-0.5 text-[10px] font-medium text-primary"
                : "rounded-full bg-amber-200 px-2 py-0.5 text-[10px] font-medium text-amber-800 dark:bg-amber-900/50 dark:text-amber-200"
            }
          >
            {enabled ? t("v2TakeoverOn") : t("v2TakeoverOff")}
          </span>
        </div>
        <p className="mt-1 text-xs text-muted-foreground">
          {enabled ? t("v2TakeoverHintOn") : t("v2TakeoverHintOff")}
        </p>
      </div>
      <Switch
        checked={enabled}
        disabled={setTakeover.isPending}
        onCheckedChange={(next) => setTakeover.mutate(next)}
        aria-label={t("v2TakeoverTitle")}
      />
    </div>
  );
}
