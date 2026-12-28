import { useMemo, useState } from "react";
import { navigate } from "@/lib/workbench";
import { useAgentLaunchModeQuery, useRuntimesQuery } from "@/lib/query/v2-hooks";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { ChevronRight, CircleUser, ExternalLink, Folder, Layers, Plus, RefreshCw } from "lucide-react";
import { PageHeader } from "@/components/layout/page-header";
import { AgentLogo } from "@/components/shared/agent-logo";
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { useAgentsQuery } from "@/lib/query/queries";
import {
  useProviderInstancesQuery,
  useProviderTemplatesQuery,
} from "@/lib/query/v2-hooks";
import { ProviderMark } from "@/components/providers/provider-icon";
import type { DetectedAgent } from "@/types";

interface AgentsPageProps {
  onAddProvider: (agentId: string) => void;
  onNavigateProviders: (agentId: string) => void;
}

/** Map agent IDs to their official install pages. */
const AGENT_INSTALL_URLS: Record<string, string> = {
  "claude-code": "https://docs.anthropic.com/en/docs/claude-code/overview",
  "codex": "https://docs.codex.io",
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

export function AgentsPage({
  onAddProvider,
  onNavigateProviders,
}: AgentsPageProps) {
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
      <PageHeader title={t("agents")} description={t("agentsDesc")}>
        <Button
          variant="outline"
          size="sm"
          onClick={rescan}
          disabled={isFetching}
          aria-label={t("rescan")}
          title={t("rescan")}
        >
          <RefreshCw
            className={cn("h-4 w-4", isFetching && "animate-spin")}
          />{t("rescan")}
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
            <span>{t("configLocation")}</span><span>{t("providers")}</span>
            <span>{t("planDefault")}</span><span />
          </div>
          {visible.map(agent => (
            <AgentRow key={agent.agentId} agent={agent}
              onAddProvider={onAddProvider} onNavigateProviders={onNavigateProviders} />
          ))}
        </section>
      )}
    </>
  );
}

function AgentRow({
  agent,
  onAddProvider,
  onNavigateProviders,
}: {
  agent: DetectedAgent;
  onAddProvider: (agentId: string) => void;
  onNavigateProviders: (agentId: string) => void;
}) {
  const { t } = useTranslation();
  const activePath = agent.activeConfigPath ?? "";

  // V2 uses a different ID convention for the "claude" agent; map accordingly.
  const v2AgentId = V1_TO_V2_AGENT_ID[agent.agentId] ?? agent.agentId;
  const agentType = AGENT_TYPES[agent.agentId];
  const launchable = ["claude","codex","gemini"].includes(v2AgentId);
  const mode = useAgentLaunchModeQuery(launchable ? v2AgentId : undefined);
  const supportsPlans = launchable || v2AgentId === "workbuddy" || v2AgentId === "deepseek-harness";
  const plans = useRuntimesQuery(supportsPlans ? v2AgentId : undefined);

  // V2 provider instances for this agent
  const { data: instances = [] } = useProviderInstancesQuery(v2AgentId);
  const { data: templates = [] } = useProviderTemplatesQuery(v2AgentId);
  const templateLogoById = useMemo(() => {
    const map = new Map<string, string | null | undefined>();
    for (const tpl of templates) {
      map.set(tpl.id, tpl.logo);
    }
    return map;
  }, [templates]);

  const installUrl = AGENT_INSTALL_URLS[agent.agentId];

  const officialLogin = agent.agentId === "codex" && /[\\/]auth\.json$/i.test(activePath);
  const ConfigIcon = officialLogin ? CircleUser : Folder;
  const shortPath = activePath.split(/[\\/]/).slice(-2).join("/");
  const runtimeName = mode.data === "official"
    ? t("wb.official")
    : plans.data?.find((plan) => plan.isDefault)?.name ?? t("setup.choosePlan");
  const first = instances.find(i => i.enabled) ?? instances[0];
  const providerNames = instances.map(i => i.name).join(" · ");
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
      <div>
        {!agent.installed && installUrl ? (
          <a href={installUrl} target="_blank" rel="noopener noreferrer" title={t("deck.absent")}
            className="inline-flex items-center gap-1 text-primary hover:underline">
            {t("agentInstall")}<ExternalLink size={12} />
          </a>
        ) : (
          <span className={cn("rd-badge", agent.installed ? "rd-green" : "rd-gray")}>
            {t(agent.installed ? "deck.installed" : "deck.absent")}
          </span>
        )}
      </div>
      <div className="flex items-center gap-1.5 text-muted-foreground">
        <ConfigIcon size={14} className="shrink-0" />
        {activePath ? (
          <Tooltip>
            <TooltipTrigger asChild>
              <span tabIndex={0} className="cursor-help truncate rounded-sm focus-visible:outline-primary">
                {officialLogin ? t("officialLoginDetected") : shortPath}
              </span>
            </TooltipTrigger>
            <TooltipContent className="max-w-xs break-all text-xs">
              {t(officialLogin ? "officialLoginDetected" : "configFileDetected")}
              <div className="mt-1 font-mono">{activePath}</div>
            </TooltipContent>
          </Tooltip>
        ) : <span className="truncate">{t("unconfigured")}</span>}
      </div>
      <button className="flex items-center gap-1.5 hover:text-primary"
        onClick={() => onNavigateProviders(v2AgentId)}
        title={providerNames || t("agentNoProviders")}>
        {first && <ProviderMark logo={first.templateId ? templateLogoById.get(first.templateId) : undefined} className="size-4 shrink-0" />}
        <span className="truncate">{first?.name ?? t("agentNoProviders")}</span>
        {instances.length > 1 && <span className="text-muted-foreground">+{instances.length - 1}</span>}
      </button>
      {supportsPlans ? (
        <button className="flex items-center gap-1.5 text-primary hover:underline"
          title={runtimeName + " · " + t(harness ? "harness.plans" : v2AgentId === "workbuddy" ? "workbuddy.proxied" : v2AgentId === "gemini" ? "wb.cliOnly" : "wb.full")}
          onClick={() => navigate({ page: "runtimes", scope: { agentId: v2AgentId } })}>
          <Layers size={14} className="shrink-0" />
          <span className="truncate">{runtimeName}</span><ChevronRight size={13} className="shrink-0" />
        </button>
      ) : <span className="text-muted-foreground">—</span>}
      <Button variant="ghost" size="sm" className="gap-1 px-1.5 text-primary hover:text-primary"
        onClick={() => onAddProvider(v2AgentId)} title={t("v2AddProviderSheetTitle")}>
        <Plus size={14} />{t("agentAddProvider")}
      </Button>
    </article>
  );
}
