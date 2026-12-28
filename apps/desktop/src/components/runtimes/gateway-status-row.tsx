import { useTranslation } from "react-i18next";
import { RefreshCw, Server } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { useGatewayStatusQuery, useRestartGateway } from "@/lib/query/v2-hooks";

/**
 * Gateway health status row — shows whether the local gateway is running
 * and its listen address. The request count surfaced on the overview's
 * token card instead, to keep this row lean. Reused on both the dashboard
 * and the runtimes management page.
 */
export function GatewayStatusRow() {
  const { t } = useTranslation();
  const { data: status } = useGatewayStatusQuery();
  const restartMutation = useRestartGateway();
  const running = status?.running ?? false;

  return (
    <div className="flex items-center gap-3 rounded-lg border border-border bg-muted/30 px-3 py-2">
      <div className="flex items-center gap-2">
        <Server className={`h-4 w-4 ${running ? "text-green-500" : "text-muted-foreground"}`} />
      </div>
      <div className="min-w-0 flex-1">
        <p className="truncate text-sm font-medium">{t("v2Gateway")}</p>
        <p className="truncate text-xs text-muted-foreground">
          {running
            ? status?.address
            : status?.error
              ? t("v2GatewayError")
              : t("v2GatewayStopped")}
        </p>
      </div>
      <Badge
        variant={running ? "success" : "secondary"}
        className="text-[10px]"
      >
        {running ? t("v2GatewayRunning") : t("v2GatewayOff")}
      </Badge>
      {!running && (
        <Button
          variant="ghost"
          size="sm"
          disabled={restartMutation.isPending}
          onClick={() => restartMutation.mutate()}
          className="h-7 px-2 text-xs"
        >
          <RefreshCw className={`h-3 w-3 mr-1 ${restartMutation.isPending ? "animate-spin" : ""}`} />
          {t("v2GatewayRetry")}
        </Button>
      )}
    </div>
  );
}
