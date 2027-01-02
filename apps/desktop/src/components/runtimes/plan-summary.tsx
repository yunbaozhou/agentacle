import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ArrowRight, Folder } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useAgentLaunchModeQuery } from "@/lib/query/v2-hooks";
import { v2Api, type Model, type ProviderInstance, type Runtime } from "@/lib/v2-api";
import { launchSelection } from "./model-selection";
import { primaryModel } from "./runtime-card";

export function isProjectPath(path?: string | null): path is string {
  return !!path && /^(?:[a-z]:[\\/]|\/|\\\\)/i.test(path);
}

export function PlanSummary({ agentId, plans, instances, models, project, onProject, onSettings }: {
  agentId: string; plans: Runtime[]; instances: ProviderInstance[]; models?: Map<string, Model[]>;
  project?: string; onProject: (path?: string) => void; onSettings: () => void;
}) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const cli = ["claude", "codex", "gemini"].includes(agentId);
  const mode = useAgentLaunchModeQuery(cli ? agentId : undefined);
  const [expanded, setExpanded] = useState(!!project);
  const [draft, setDraft] = useState<string>();
  const projects = useQuery({
    queryKey: ["v2", "plan-projects"],
    queryFn: async () => (await v2Api.projectUsage()).flatMap(p => isProjectPath(p.id) ? [p.id] : []),
    enabled: cli && expanded,
    staleTime: 60_000,
  });
  const recent = useQuery({
    queryKey: ["v2", "monitor-snapshot"],
    queryFn: () => v2Api.getMonitorSnapshot(),
    enabled: cli && expanded,
    staleTime: 30_000,
    retry: false,
  });
  const paths = new Set(recent.data?.agents.flatMap(agent =>
    agent.projects.map(p => p.path || p.projectId).filter(isProjectPath)));
  projects.data?.forEach(path => paths.add(path));
  if (project) paths.add(project);
  const key = ["v2", "project-plan", agentId, project];
  const binding = useQuery({
    queryKey: key, enabled: cli && !!project,
    queryFn: () => v2Api.projectPlan(project!, agentId),
  });
  const save = useMutation({
    mutationFn: (id: string) => v2Api.setProjectPlan(project!, agentId, id || null),
    onSuccess: (_, id) => {
      client.setQueryData(key, id || null);
      setDraft(undefined);
    },
  });
  const bound = cli && project ? binding.data : null;
  const { eligible, selected } = launchSelection(agentId, plans, instances, models, bound);
  const plan = cli ? selected : plans.find(p => p.isDefault);
  const provider = instances.find(item => item.id === plan?.providerInstanceId);
  const model = plan && primaryModel(plan, provider && models?.get(provider.id)?.find(m => m.id === plan.modelId)?.modelName);
  const pending = binding.isLoading || mode.isLoading || (!!instances.length && !models && plans.some(p => p.modelId));
  const unavailable = bound && !selected;
  const direct = mode.data === "official";
  const choice = draft ?? bound ?? "";

  return (
    <section className="rd-panel rd-plan-status" aria-label={t("connections.launch")}>
      {cli && (
        <div className="flex w-full flex-wrap items-center justify-between gap-2">
          <strong>{t("plans.next")}</strong>
          <Button size="sm" variant="outline" aria-expanded={expanded} disabled={save.isPending}
            onClick={() => { setExpanded(!expanded); onProject(); setDraft(undefined); save.reset(); }}>
            <Folder />{t("plans.project")}
          </Button>
        </div>
      )}
      {cli && expanded && (
        <div className="flex w-full flex-wrap items-center gap-2">
          <select className="rd-field min-w-0 flex-1 basis-48" title={project} aria-label={t("deck.projects")}
            value={project ?? ""} disabled={save.isPending}
            onChange={e => { onProject(e.target.value || undefined); setDraft(undefined); save.reset(); }}>
            <option value="">{t(paths.size ? "plans.choose" : projects.isLoading || recent.isLoading ? "loading" : "plans.empty")}</option>
            {Array.from(paths, path => <option key={path} value={path}>{path}</option>)}
          </select>
          {projects.isError && <button onClick={() => void projects.refetch()}>{t("deck.retry")}</button>}
          {project && !binding.isError && <>
            <select className="rd-field min-w-0 flex-1 basis-40" aria-label={t("plans.project")}
              disabled={save.isPending || pending} value={choice} onChange={e => setDraft(e.target.value)}>
              <option value="">{t("wb.follow")}</option>
              {unavailable && <option disabled value={bound}>{t("wb.unavailable")}</option>}
              {eligible.map(p => <option value={p.id} key={p.id}>{p.name} · {instances.find(i => i.id === p.providerInstanceId)?.name}</option>)}
            </select>
            <Button size="sm" disabled={save.isPending || pending || draft === undefined || choice === (bound ?? "") ||
              (!!choice && !eligible.some(p => p.id === choice))} onClick={() => save.mutate(choice)}>
              {t("v2SaveRuntime")}
            </Button>
          </>}
          {save.isError && <span role="alert" className="text-destructive">{t("wb.failed")}</span>}
        </div>
      )}
      {mode.isError || binding.isError ? (
        <button className="text-primary" onClick={() => void (binding.isError ? binding.refetch() : mode.refetch())}>
          {t("wb.failed")} · {t("deck.retry")}
        </button>
      ) : pending ? t("loading") : direct ? (
        <button className="rd-amber rounded-md px-2 py-1" onClick={onSettings}>{t("planDirect")}</button>
      ) : (
        <div className="rd-plan-route">
          <div className="flex-1">
            <small>{t(bound ? "plans.project" : cli && plan && !plan.isDefault ? "plans.first" : "planDefault")}</small>
            <strong className="block truncate text-primary" title={plan?.name}>
              {plan?.name ?? t(unavailable || (plans.length && cli) ? "wb.unavailable" : "v2NoActiveRuntime")}
            </strong>
          </div>
          <ArrowRight size={14} />
          <div className="flex-1">
            <small>{t("providers")}</small>
            <span className="block truncate" title={provider?.name}>{provider?.name ?? "—"}</span>
          </div>
          <ArrowRight size={14} />
          <div className="flex-1">
            <small>{t("setup.primary")}</small>
            <span className="block truncate font-mono" title={model}>{model || "—"}</span>
          </div>
          {provider && !provider.enabled && <span className="rd-badge rd-gray">{t("v2Disabled")}</span>}
        </div>
      )}
      {cli && !direct && <p className="w-full text-xs text-muted-foreground">{t("runtimesDesc")}</p>}
    </section>
  );
}
