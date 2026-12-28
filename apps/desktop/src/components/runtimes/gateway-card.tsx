import { useTranslation } from "react-i18next";
import { RefreshCw, Server } from "lucide-react";
import { Button } from "@/components/ui/button";
import { StatusDot } from "@/components/common/status-dot";
import { useGatewayStatusQuery, useRestartGateway } from "@/lib/query/v2-hooks";

/**
 * Gateway status card — shows whether the local gateway is running,
 * its listen address, and request count. Card layout (top: title + status,
 * bottom: address + metrics). Used on the runtimes management page.
 */
export function GatewayCard() {
  const { t } = useTranslation();
  const { data: status } = useGatewayStatusQuery();
  const restartMutation = useRestartGateway();
  const running = status?.running ?? false;

  return (
    <div className="flex h-full flex-col rounded-lg border border-border/60 bg-muted/30 px-3 py-2.5">
      {/* Top: title + status */}
      <div className="flex items-center justify-between">
        <div className="flex items-center gap-2">
          <Server
            className={`h-3.5 w-3.5 ${running ? "text-accent" : "text-muted-foreground"}`}
          />
          <span className="text-sm font-medium">{t("v2Gateway")}</span>
        </div>
        <div className="flex items-center gap-1.5">
          <StatusDot active={running} />
          <span className="text-xs text-muted-foreground">
            {running ? t("v2GatewayRunning") : t("v2GatewayOff")}
          </span>
        </div>
      </div>

      {/* Bottom: address + metrics / error + retry */}
      <div className="mt-2 border-t border-border/40 pt-2">
        {running ? (
          <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-xs">
            <span className="text-muted-foreground/80">{status?.address}</span>
            <span className="h-1 w-1 rounded-full bg-muted-foreground/30" />
            <span className="text-muted-foreground/60">
              {t("v2GatewayRequests", { count: status?.requestCount ?? 0 })}
            </span>
          </div>
        ) : (
          <div className="flex items-center justify-between">
            <p className="text-xs text-muted-foreground/80">
              {status?.error ? t("v2GatewayError") : t("v2GatewayStopped")}
            </p>
            <Button
              variant="ghost"
              size="sm"
              disabled={restartMutation.isPending}
              onClick={() => restartMutation.mutate()}
              className="h-6 gap-1 px-1.5 text-[11px]"
            >
              <RefreshCw
                className={`h-3 w-3 ${restartMutation.isPending ? "animate-spin" : ""}`}
              />
              {t("v2GatewayRetry")}
            </Button>
          </div>
        )}
      </div>
    </div>
  );
}
