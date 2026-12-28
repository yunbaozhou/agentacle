import { Bot } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  useAgentLaunchModeQuery,
  useSetAgentLaunchModeMutation,
} from "@/lib/query/v2-hooks";
import { Switch } from "@/components/ui/switch";

interface AgentLaunchModeCardProps {
  agentId: string;
}

export function AgentLaunchModeCard({ agentId }: AgentLaunchModeCardProps) {
  const { t } = useTranslation();
  const { data: mode = "agentacle", isLoading } = useAgentLaunchModeQuery(agentId);
  const setMode = useSetAgentLaunchModeMutation();
  const disabled = isLoading || setMode.isPending;
  const enabled = mode !== "official";

  function toggle(next: boolean) {
    const mode = next ? "agentacle" : "official";
    setMode.mutate({ agentId, mode });
  }

  return (
    <div className="rounded-lg border border-border/60 bg-muted/30 px-3 py-2.5">
      <div className="flex items-center justify-between gap-3">
        <div className="min-w-0">
          <div className="flex items-center gap-2 text-sm font-medium">
            <Bot className="h-3.5 w-3.5 text-muted-foreground" />
            {t("v2AgentTakeoverTitle")}
          </div>
          <p className="mt-1 text-xs text-muted-foreground/80">
            {enabled ? t("v2LaunchModeAgentacleDesc") : t("v2LaunchModeOfficialDesc")}
          </p>
        </div>
        <Switch
          checked={enabled}
          disabled={disabled}
          onCheckedChange={toggle}
          aria-label={t("v2AgentTakeoverTitle")}
        />
      </div>
    </div>
  );
}
