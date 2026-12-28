import { Loader2, CircleCheck, CircleAlert, Circle } from "lucide-react";
import { cn } from "@/lib/utils";
import { useTranslation } from "react-i18next";
import type { ProviderHealthCheck } from "@/lib/v2-api";

interface HealthIndicatorProps {
  health: ProviderHealthCheck | null;
  testing: boolean;
  className?: string;
}

/**
 * A small inline indicator showing the health status of a provider connection.
 * - Gray circle: not tested yet
 * - Spinner: testing in progress
 * - Green check: connected (latency shown on hover)
 * - Red alert: connection failed
 */
export function HealthIndicator({
  health,
  testing,
  className,
}: HealthIndicatorProps) {
  const { t } = useTranslation();

  if (testing) {
    return (
      <span
        className={cn(
          "inline-flex items-center gap-1 text-xs text-muted-foreground",
          className
        )}
      >
        <Loader2 className="h-3 w-3 animate-spin" />
        <span>{t("v2HealthCheckTesting")}</span>
      </span>
    );
  }

  if (!health) {
    return (
      <span
        className={cn(
          "inline-flex items-center gap-1 text-xs text-muted-foreground/50",
          className
        )}
      >
        <Circle className="h-3 w-3" strokeWidth={2.5} />
        <span>{t("v2HealthCheckNotTested")}</span>
      </span>
    );
  }

  if (health.ok) {
    return (
      <span
        className={cn(
          "inline-flex items-center gap-1 text-xs text-emerald-500",
          className
        )}
        title={t("v2HealthCheckLatency", { ms: health.latencyMs })}
      >
        <CircleCheck className="h-3 w-3" strokeWidth={2.5} />
        <span>{t("v2HealthCheckOk")}</span>
      </span>
    );
  }

  return (
    <span
      className={cn(
        "inline-flex items-center gap-1 text-xs text-destructive",
        className
      )}
      title={health.error ?? undefined}
    >
      <CircleAlert className="h-3 w-3" strokeWidth={2.5} />
      <span>{t("v2HealthCheckFail")}</span>
    </span>
  );
}