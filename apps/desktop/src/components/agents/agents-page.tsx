import { useState } from "react";
import { navigate } from "@/lib/workbench";
import { useAgentLaunchModeQuery, useProviderInstancesQuery, useRuntimesQuery } from "@/lib/query/v2-hooks";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { ChevronRight, ExternalLink, Folder, Layers, Link2, Plus, ScanLine } from "lucide-react";
import { PageHeader } from "@/components/layout/page-header";
import { AgentLogo } from "@/components/shared/agent-logo";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { useAgentsQuery } from "@/lib/query/queries";
import { ConnectionPicker } from "@/components/providers/connection-picker";
import { open as openUrl } from "@tauri-apps/plugin-shell";
import type { DetectedAgent } from "@/types";

/** Map agent IDs to their official install pages. */
const AGENT_INSTALL_URLS: Record<string, string> = {
  "claude-code": "https://docs.anthropic.com/en/docs/claude-code/overview",
  "codex": "https://developers.openai.com/codex/cli/",
  "gemini": "https://github.com/google-gemini/gemini-cli",
  "cursor": "https://cursor.com",
  "workbuddy": "https://www.workbuddy.cn/",
  "deepseek-harness": "https://github.com/deepseek-ai/deepseek-harness",
};

/** Agent type classification. */
const AGENT_TYPES: Record<string, "cli" | "ide" | "app"> = {
  "claude-code": "cli",
  "codex": "cli",
  "gemini": "cli",
  "cursor": "ide",
  "workbuddy": "app",
  "deepseek-harness": "cli",
};

/**
 * V1 detected agent IDs (from `agent_registry`) differ from V2 agent IDs
 * (from `builtin_agents`) for historical reasons.  Map V1 → V2 so that
 * provider-instance queries hit the correct V2 agent rows.
 */
const V1_TO_V2_AGENT_ID: Record<string, string> = {
  "claude-code": "claude",
  "codex": "codex",
  "gemini": "gemini",
  "cursor": "cursor",
};

export function AgentsPage() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const { data: agents = [], isLoading,isFetching,isError } = useAgentsQuery();
  const [search, setSearch] = useState("");
  const [installed, setInstalled] = useState(false);
  const query = search.toLowerCase().replace(/\s/g, "");
  const visible = agents.filter(a => (!installed || a.installed) &&
    (a.name.toLowerCase().replace(/\s/g, "").includes(query) ||
      (a.agentId === "deepseek-harness" && query === "dsh")));

  const rescan = () => {
    qc.invalidateQueries({ queryKey: ["agents"] });
  };

  return (
    <>
      <PageHeader title={t("agents")}>
        <Button
          variant="outline"
          size="sm"
          onClick={rescan}
          disabled={isFetching}
          aria-busy={isFetching}
          className="rd-scan-button"
        >
          <span className="rd-scan-mark" aria-hidden><ScanLine size={14} /></span>
          {t(isFetching ? "agentScanning" : "rescan")}
        </Button>
      </PageHeader>

      <div className="rd-tools">
        <input type="search" value={search} placeholder={t("deck.findAgent")}
          aria-label={t("deck.findAgent")} onChange={e => setSearch(e.target.value)} />
        <label className="flex gap-2 items-center text-sm">
          <input className="rd-check" type="checkbox" checked={installed} onChange={e => setInstalled(e.target.checked)} />
          {t("deck.installed")} · {agents.filter(a => a.installed).length}
        </label>
      </div>
      {isError || isLoading || !visible.length ? (
        <div className="rd-panel rd-empty">{t(isLoading ? "loading" : isError ? "wb.failed" : "deck.none")}</div>
      ) : (
        <section className="rd-panel rd-agents" aria-label={t("agents")}>
          <div className="rd-agent-line rd-column-labels">
            <span>{t("agents")}</span><span>{t("setup.status")}</span>
            <span>{t("connections.available")}</span>
            <span>{t("connections.launch")}</span><span className="text-right">{t("setup.actions")}</span>
          </div>
          {visible.map(agent => (
            <AgentRow key={agent.agentId} agent={agent} />
          ))}
        </section>
      )}
    </>
  );
}

function AgentRow({ agent }: { agent: DetectedAgent }) {
  const [picker, setPicker] = useState(false);
  const { t } = useTranslation();
  const activePath = agent.activeConfigPath ?? "";

  // V2 uses a different ID convention for the "claude" agent; map accordingly.
  const v2AgentId = V1_TO_V2_AGENT_ID[agent.agentId] ?? agent.agentId;
  const agentType = AGENT_TYPES[agent.agentId];
  const launchable = ["claude","codex","gemini"].includes(v2AgentId);
  const mode = useAgentLaunchModeQuery(launchable ? v2AgentId : undefined);
  const supportsPlans = launchable || v2AgentId === "workbuddy" || v2AgentId === "deepseek-harness";
  const plans = useRuntimesQuery(supportsPlans ? v2AgentId : undefined);

  const connections = useProviderInstancesQuery(v2AgentId);
  const instances = connections.data ?? [];
  const enabled = instances.filter(item => item.enabled);
  const installUrl = AGENT_INSTALL_URLS[agent.agentId];

  const officialLogin = agent.agentId === "codex" && /[\\/]auth\.json$/i.test(activePath);
  const runtimeName = mode.isLoading || plans.isLoading ? t("loading")
    : mode.isError || plans.isError ? t("wb.failed")
    : mode.data === "official"
    ? t("wb.official")
    : plans.data?.find((plan) => plan.isDefault)?.name ?? t("setup.choosePlan");
  const first = enabled[0];
  const providerNames = enabled.map(i => i.name).join(" · ");
  const manage = instances.length > 0;
  const action = t(manage ? "connections.manage" : "wb.connect");
  const harness = v2AgentId === "deepseek-harness";

  return (
    <article className="rd-agent-line">
      <div className="flex items-center gap-3">
        <AgentLogo agentId={agent.agentId} name={agent.name} className="size-7" />
        <div className="min-w-0">
          <h3 className="truncate text-sm font-semibold" title={agent.name}>{agent.name}</h3>
          <p className="mt-0.5 truncate text-xs tabular-nums text-muted-foreground" title={agent.version ?? ""}>
            {[agentType?.toUpperCase(), agent.version && "v" + agent.version].filter(Boolean).join(" · ")}
          </p>
        </div>
      </div>
      <div className="flex items-center gap-1.5">
        <span className={cn("rd-badge", agent.installed ? "rd-green" : "rd-gray")}>
          {t(agent.installed ? "deck.installed" : "deck.absent")}
        </span>
        {activePath && (
          <Tooltip>
            <TooltipTrigger asChild>
              <button className="text-muted-foreground hover:text-primary" aria-label={t("configLocation")}>
                <Folder size={14} />
              </button>
            </TooltipTrigger>
            <TooltipContent className="max-w-xs break-all text-xs">
              {t(officialLogin ? "officialLoginDetected" : "configFileDetected")}
              <div className="mt-1 font-mono">{activePath}</div>
            </TooltipContent>
          </Tooltip>
        )}
      </div>
      <button className="flex items-center gap-1.5 text-left hover:text-primary"
        onClick={() => manage ? navigate({page:"providers", scope:{agentId:v2AgentId}}) : setPicker(true)}
        title={providerNames || action}>
        <span className="truncate">{connections.isError ? t("wb.failed") : connections.isLoading ? "…" :
          first?.name ?? t(manage ? "v2Disabled" : "agentNoProviders")}</span>
        {enabled.length > 1 && <span className="text-muted-foreground">+{enabled.length - 1}</span>}
      </button>
      {supportsPlans ? (
        <button className="flex items-center gap-1.5 text-primary hover:underline"
          title={runtimeName + " · " + t(harness ? "harness.plans" : v2AgentId === "workbuddy" ? "workbuddy.proxied" : v2AgentId === "gemini" ? "wb.cliOnly" : "wb.full")}
          onClick={() => navigate({ page: "runtimes", scope: { agentId: v2AgentId } })}>
          <Layers size={14} className="shrink-0" />
          <span className="truncate">{runtimeName}</span><ChevronRight size={13} className="shrink-0" />
        </button>
      ) : <span className="text-muted-foreground">—</span>}
      {!agent.installed && installUrl ? (
        <Button variant="outline" size="sm" onClick={() => void openUrl(installUrl)}>
          {t("agentInstall")}<ExternalLink size={13} />
        </Button>
      ) : (
        <Button variant="outline" size="sm" disabled={connections.isLoading}
          aria-label={action + " · " + agent.name} onClick={() => setPicker(true)}>
          {manage ? <Link2 size={14} /> : <Plus size={14} />}{action}
        </Button>
      )}
      {picker && <ConnectionPicker agentId={v2AgentId} agentName={agent.name} onClose={() => setPicker(false)} />}
    </article>
  );
}
