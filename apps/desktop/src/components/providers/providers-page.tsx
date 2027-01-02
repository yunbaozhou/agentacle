import { ProviderInstanceCard } from "@/components/providers/provider-instance-card";
import { EditProviderDrawer } from "@/components/providers/edit-provider-drawer";
import { useQueries } from "@tanstack/react-query";
import { useMemo, useState, useCallback, useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { CcSwitchImportButton } from "@/components/settings/cc-switch-import-card";
import { Plus, Server, AlertTriangle, Activity, ArrowRight } from "lucide-react";
import { navigate } from "@/lib/workbench";
import { Button } from "@/components/ui/button";
import { PageHeader } from "@/components/layout/page-header";
import { EmptyState } from "@/components/common/empty-state";
import { ConfirmDialog } from "@/components/common/confirm-dialog";
import { Skeleton } from "@/components/ui/skeleton";
import {
  useAllProviderInstancesQuery,
  useV2AgentsQuery,
  useDeleteProviderInstanceMutation,
  useToggleProviderInstanceMutation,
  useCheckProviderHealthMutation,
  useProviderModelsQuery,
  useCheckProviderDisableImpactQuery,
} from "@/lib/query/v2-hooks";
import { v2Api, type ProviderInstance, type ProviderHealthCheck } from "@/lib/v2-api";

export function ProvidersPage({ initialAgentId, initialAdd, onAgentChange }: { initialAgentId?: string; initialAdd?: boolean; onAgentChange: (id: string) => void }) {
  const { t } = useTranslation();
  const { data: agents = [], isLoading: agentsLoading, isError: agentsError } = useV2AgentsQuery();
  const [search,setSearch]=useState("");
  const pendingAdd=useRef(initialAdd);
  const [agentId, setAgentId] = useState<string | undefined>(initialAgentId);
  const [drawerOpen, setDrawerOpen] = useState(false);
  const [editing, setEditing] = useState<ProviderInstance | null>(null);
  const [pendingDelete, setPendingDelete] = useState<ProviderInstance | null>(null);
  const [pendingDisable, setPendingDisable] = useState<ProviderInstance | null>(null);
  const [healthMap, setHealthMap] = useState<Map<string, ProviderHealthCheck | null>>(new Map());
  const [healthTesting, setHealthTesting] = useState<Set<string>>(new Set());
  const [checkAllRunning, setCheckAllRunning] = useState(false);
  const checkAllAbortRef = useRef<AbortController | null>(null);

  const draftAgent = agents.find(a => a.id === editing?.agentId) ?? agents.find(a => a.id === agentId) ?? agents[0];
  const templateQueries = useQueries({ queries: agents.map(agent => ({
    queryKey: ["v2", "templates", agent.id],
    queryFn: () => v2Api.listProviderTemplates(agent.id),
    staleTime: 60_000,
  })) });
  const templates = templateQueries.flatMap(query => query.data ?? []);
  const catalog = [...new Map(templates.map(template => [
    JSON.stringify([template.name, template.protocolType, template.defaultBaseUrl, template.authHeader]), template,
  ])).values()];
  const { data: instances, isLoading: instancesLoading, error: instancesError, refetch } = useAllProviderInstancesQuery();
  const { data: modelsMap } = useProviderModelsQuery(instances);
  const deleteInstance = useDeleteProviderInstanceMutation();
  const toggleInstance = useToggleProviderInstanceMutation();
  const checkHealth = useCheckProviderHealthMutation();

  const templateLogoById = useMemo(() => {
    const map = new Map<string, string | null | undefined>();
    templates?.forEach((tpl) => map.set(tpl.id, tpl.logo));
    return map;
  }, [templates]);

  // Sort instances: enabled first, disabled sunk to the bottom.
  const sortedInstances = useMemo(() => {
    if (!instances) return instances;
    return [...instances].sort((a, b) => Number(b.enabled) - Number(a.enabled));
  }, [instances]);

  const canAdd = !!draftAgent && !templateQueries.some(query => query.isPending) && !instancesLoading;

  // ── Handlers ──

  const handleAdd = useCallback(() => {
    setEditing(null);
    setDrawerOpen(true);
  }, []);

  useEffect(()=>{
    if(pendingAdd.current && canAdd){
      pendingAdd.current=false;
      handleAdd()
    }
  },[canAdd,handleAdd])
  const query = search.trim().toLowerCase();
  const visible = (sortedInstances ?? []).filter(instance =>
    (!agentId || instance.agentIds.includes(agentId)) &&
    [instance.name, instance.remark, ...instance.agentIds.map(id => agents.find(a => a.id === id)?.name), ...(modelsMap?.get(instance.id) ?? []).flatMap(m => [m.modelName, m.displayName])]
      .some(value => value?.toLowerCase().includes(query)));
  const handleEdit = useCallback((instance: ProviderInstance) => {
    setEditing(instance);
    setDrawerOpen(true);
  }, []);

  const handleDrawerClose = useCallback(() => {
    setDrawerOpen(false);
    setEditing(null);
  }, []);

  const handleDrawerSaved = useCallback(() => {
    setDrawerOpen(false);
    setEditing(null);
  }, []);

  const handleToggleEnabled = useCallback(
    (instance: ProviderInstance, enabled: boolean) => {
      if (!enabled) {
        // Disabling: show confirmation dialog first.
        setPendingDisable(instance);
        return;
      }
      // Enabling: just toggle directly.
      toggleInstance.mutate({ id: instance.id, enabled: true });
    },
    [toggleInstance]
  );

  // Fetch affected runtimes when pendingDisable is set.
  const impact = useCheckProviderDisableImpactQuery(
    pendingDisable?.id ?? pendingDelete?.id
  );
  const disableRuntimes = impact.data ?? [];

  const handleTestConnection = useCallback(
    (instance: ProviderInstance) => {
      if (healthTesting.has(instance.id)) return;
      if (checkAllRunning) return;
      setHealthTesting((prev) => new Set(prev).add(instance.id));
      checkHealth.mutate(instance.id, {
        onSuccess: (result) => {
          setHealthMap((prev) => {
            const next = new Map(prev);
            next.set(instance.id, result);
            return next;
          });
          setHealthTesting((prev) => {
            const next = new Set(prev);
            next.delete(instance.id);
            return next;
          });
        },
        onError: () => {
          setHealthTesting((prev) => {
            const next = new Set(prev);
            next.delete(instance.id);
            return next;
          });
        },
      });
    },
    [checkHealth, healthTesting, checkAllRunning]
  );

  // ── Check All ──

  const handleCheckAll = useCallback(async () => {
    if (!instances || instances.length === 0) return;
    if (checkAllRunning) return;

    const controller = new AbortController();
    checkAllAbortRef.current = controller;
    setCheckAllRunning(true);

    try {
      const enabledInstances = instances.filter((i) => i.enabled);
      for (const instance of enabledInstances) {
        if (controller.signal.aborted) break;

        setHealthTesting((prev) => new Set(prev).add(instance.id));

        try {
          const result = await checkHealth.mutateAsync(instance.id);
          if (controller.signal.aborted) break;
          setHealthMap((prev) => {
            const next = new Map(prev);
            next.set(instance.id, result);
            return next;
          });
        } catch {
          // Error is reflected inline by HealthIndicator; no toast needed.
        } finally {
          if (!controller.signal.aborted) {
            setHealthTesting((prev) => {
              const next = new Set(prev);
              next.delete(instance.id);
              return next;
            });
          }
        }

        // Small gap between checks so the UI can breathe.
        if (!controller.signal.aborted) {
          await new Promise((resolve) => setTimeout(resolve, 300));
        }
      }
    } finally {
      if(checkAllAbortRef.current===controller){
        setCheckAllRunning(false);
        checkAllAbortRef.current=null;
      }
    }
  }, [instances, checkHealth, checkAllRunning]);

  // Cleanup abort controller on unmount.
  useEffect(() => {
    return () => {
      checkAllAbortRef.current?.abort();
    };
  }, []);

  // ── Delete confirmation data ──
  const deleteRuntimesCount = pendingDelete ? disableRuntimes.length : 0;

  const deleteModelsCount = useMemo(() => {
    if (!pendingDelete || !modelsMap) return 0;
    return modelsMap.get(pendingDelete.id)?.length ?? 0;
  }, [pendingDelete, modelsMap]);

  return (
    <>
      <PageHeader title={t("providers")}>
        <CcSwitchImportButton />
        <Button
          size="sm"
          className="gap-2"
          onClick={handleAdd}
          disabled={!canAdd}
        >
          <Plus className="h-4 w-4" />
          {t("v2AddProvider")}
        </Button>
      </PageHeader>

      {(agentsError || templateQueries.some(query => query.isError)) && (
        <p className="mb-4 rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-sm text-destructive">
          {t("providerLibrary.catalogUnavailable")}
        </p>
      )}

      {instancesError && (
        <p className="mb-4 flex items-start gap-2 rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-sm text-destructive">
          <AlertTriangle className="mt-0.5 h-4 w-4 shrink-0" />
          {t("v2InstancesLoadError", {
            error: String((instancesError as Error)?.message ?? instancesError),
          })}
        </p>
      )}

      {!!instances?.length && (
        <div className="rd-tools">
          <input type="search" placeholder={t("deck.findConnection")} aria-label={t("deck.findConnection")}
            value={search} onChange={e => setSearch(e.target.value)} />
          <select aria-label={t("agents")} value={agentId ?? ""} onChange={event => {
            const id = event.target.value;
            setAgentId(id || undefined);
            onAgentChange(id);
          }}>
            <option value="">{t("deck.allAgents")}</option>
            {agents.map(agent => <option value={agent.id} key={agent.id}>{agent.name}</option>)}
          </select>
          <span className="text-xs tabular-nums text-muted-foreground">{visible.length} / {instances.length}</span>
          <Button className="ml-auto" size="sm" variant="outline"
            disabled={checkAllRunning || !instances.some(i => i.enabled) || healthTesting.size > 0}
            onClick={handleCheckAll}>
            <Activity size={14} />{checkAllRunning ? t("deck.testing") : t("deck.test")}
          </Button>
          <Button size="sm" variant="ghost" className="text-primary"
            onClick={() => navigate({page:"runtimes",scope:{agentId}})}>
            {t("runtimes")}<ArrowRight size={14}/>
          </Button>
        </div>
      )}
{instancesError ? <Button variant="outline" onClick={()=>void refetch()}>{t("deck.retry")}</Button> : agentsLoading||instancesLoading ? (
        <div className="grid gap-4 md:grid-cols-2 xl:grid-cols-3">
          {[0, 1, 2].map((i) => (
            <Skeleton key={i} className="h-40 rounded-xl" />
          ))}
        </div>
      ) : !sortedInstances || sortedInstances.length === 0 ? (
        <EmptyState
          icon={Server}
          title={t("v2NoProviders")}
          description={t("providerLibrary.description")}
          action={
            <Button
              size="sm"
              className="gap-2"
              onClick={handleAdd}
              disabled={!canAdd}
            >
              <Plus className="h-4 w-4" />
              {t("v2AddProvider")}
            </Button>
          }
        />
      ) : (
        <div className="rd-panel divide-y overflow-hidden">
          <div className="rd-connection rd-column-labels">
            <span>{t("v2ProviderName")}</span><span>{t("setup.enabledModels")}</span>
            <span className="text-right">{t("setup.actions")}</span>
          </div>
{visible.length===0 && <div className="rd-empty">{t("deck.none")}<Button variant="outline" onClick={()=>{
  setSearch(""); setAgentId(undefined); onAgentChange("");
}}>{t("deck.clear")}</Button></div>}
{visible.map(instance=>(<ProviderInstanceCard key={instance.id}
                instance={instance}
                agents={agents.filter(agent => instance.agentIds.includes(agent.id))}
                preferredAgent={agentId}
                templateLogo={
                  instance.templateId
                    ? templateLogoById.get(instance.templateId)
                    : undefined
                }
                models={modelsMap?.get(instance.id) ?? []}
                health={healthMap.get(instance.id) ?? null}
                healthTesting={healthTesting.has(instance.id)}
                onEdit={handleEdit}
                onDelete={setPendingDelete}
                onToggleEnabled={handleToggleEnabled}
                onTestConnection={handleTestConnection}
              />
          ))}
        </div>
      )}

      {/* Edit drawer — renders on top of the list, keeping it mounted. */}
      <EditProviderDrawer
        open={drawerOpen}
        agent={draftAgent ?? null}
        agents={agents}
        preferredAgent={agentId}
        templates={editing ? templates : catalog}
        editingInstance={editing}
        onClose={handleDrawerClose}
        onSaved={handleDrawerSaved}
      />

      {/* Delete confirmation — enhanced with runtime/model impact info. */}
      <ConfirmDialog
        open={!!pendingDelete}
        title={t("v2DeleteProviderTitle", { name: pendingDelete?.name ?? "" })}
        description={
          <>
            {deleteRuntimesCount > 0 && t("v2DeleteProviderWarningRuntimes", { count: deleteRuntimesCount })}
            {" "}
            {deleteModelsCount > 0 && t("v2DeleteProviderWarningModels", { count: deleteModelsCount })}
            <span className="block">{t("providerLibrary.sharedImpact")}</span>
            <span className="block">{t("cannotUndo")}</span>
          </>
        }
        confirmLabel={t(impact.isFetching ? "loading" : "delete")}
        cancelLabel={t("cancel")}
        tone="danger"
        busy={deleteInstance.isPending}
        onConfirm={async () => {
          if (!pendingDelete || impact.isFetching) return;
          await deleteInstance.mutateAsync(pendingDelete.id);
          setPendingDelete(null);
        }}
        onCancel={() => setPendingDelete(null)}
      />

      {/* Disable confirmation — shows affected runtimes. */}
      <ConfirmDialog
        open={!!pendingDisable}
        title={t("v2DisableProviderTitle", { name: pendingDisable?.name ?? "" })}
        description={
          <>
            <p>{t("providerLibrary.sharedImpact")}</p>
            {disableRuntimes.length ? (
              <>
                {t("v2DisableProviderRuntimes", { count: disableRuntimes.length })}
                <ul className="mt-2 max-h-32 overflow-y-auto rounded-md bg-muted px-3 py-2 text-[13px] text-foreground">
                  {disableRuntimes.map((rt) => <li key={rt.id}>{rt.name}</li>)}
                </ul>
              </>
            ) : t("v2DisableProviderWarning")}
          </>
        }
        confirmLabel={t(impact.isFetching ? "loading" : "v2DisableProviderConfirm")}
        cancelLabel={t("cancel")}
        tone="danger"
        busy={toggleInstance.isPending}
        onConfirm={async () => {
          if (!pendingDisable || impact.isFetching) return;
          await toggleInstance.mutateAsync({ id: pendingDisable.id, enabled: false });
          setPendingDisable(null);
        }}
        onCancel={() => setPendingDisable(null)}
      />
    </>
  );
}
