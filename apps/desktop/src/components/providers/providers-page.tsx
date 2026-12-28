import { ProviderInstanceCard } from "@/components/providers/provider-instance-card";
import { EditProviderDrawer } from "@/components/providers/edit-provider-drawer";
import { AgentTabs } from "@/components/common/agent-tabs";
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
import { useAgentsQuery } from "@/lib/query/queries";
import {
  useProviderInstancesQuery,
  useProviderTemplatesQuery,
  useV2AgentsQuery,
  useDeleteProviderInstanceMutation,
  useToggleProviderInstanceMutation,
  useCheckProviderHealthMutation,
  useAllModelsForAgentQuery,
  useRuntimesQuery,
  useCheckProviderDisableImpactQuery,
} from "@/lib/query/v2-hooks";
import type { ProviderInstance, ProviderHealthCheck, Runtime } from "@/lib/v2-api";

/** Map V2 agent IDs back to V1 to look up detected version info. */
const V2_TO_V1_AGENT_ID: Record<string, string> = {
  claude: "claude-code",
  codex: "codex",
  gemini: "gemini",
  cursor: "cursor",
};

/** Pre-computed reverse map: V1 agent ID → V2 agent ID. */
const V1_TO_V2_AGENT_ID: Record<string, string> = Object.fromEntries(
  Object.entries(V2_TO_V1_AGENT_ID).map(([v2, v1]) => [v1, v2])
);

/**
 * Providers page: the V2 template marketplace + the user's provider instances,
 * scoped per agent. Replaces the legacy Accounts page as the place to configure
 * how an agent reaches a model provider.
 */
export function ProvidersPage({ initialAgentId, initialAdd, onAgentChange }: { initialAgentId?: string; initialAdd?: boolean; onAgentChange: (id: string) => void }) {
  const { t } = useTranslation();
  const { data: agents, isLoading: agentsLoading } = useV2AgentsQuery();
  const { data: v1Agents = [] } = useAgentsQuery();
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
  const lastCheckTimeRef = useRef<number>(0);
  const HEALTH_CHECK_COOLDOWN = 5 * 60 * 1000; // 5 min

  // Default to the first agent once loaded.
  const activeAgentId = agentId ?? agents?.[0]?.id;
  const activeAgent = agents?.find((a) => a.id === activeAgentId);

  const {
    data: templates,
    isLoading: templatesLoading,
    error: templatesError,
  } = useProviderTemplatesQuery(activeAgentId);
  const {
    data: instances,
    isLoading: instancesLoading,
    error: instancesError, refetch,
  } = useProviderInstancesQuery(activeAgentId);
  const { data: modelsMap } = useAllModelsForAgentQuery(activeAgentId);
  const { data: runtimes = [] } = useRuntimesQuery(activeAgentId);
  const deleteInstance = useDeleteProviderInstanceMutation();
  const toggleInstance = useToggleProviderInstanceMutation();
  const checkHealth = useCheckProviderHealthMutation();

  const templateLogoById = useMemo(() => {
    const map = new Map<string, string | null | undefined>();
    templates?.forEach((tpl) => map.set(tpl.id, tpl.logo));
    return map;
  }, [templates]);

  // V2 agent ID → V1 detected version (used on the page header, not on cards).
  const agentVersionById = useMemo(() => {
    const map = new Map<string, string | undefined>();
    for (const a of v1Agents) {
      if (a.version) {
        map.set(V1_TO_V2_AGENT_ID[a.agentId] ?? a.agentId, a.version);
      }
    }
    return map;
  }, [v1Agents]);

  // Sort instances: enabled first, disabled sunk to the bottom.
  const sortedInstances = useMemo(() => {
    if (!instances) return instances;
    return [...instances].sort((a, b) => Number(b.enabled) - Number(a.enabled));
  }, [instances]);

  const canAdd = !!activeAgentId && !templatesLoading && !templatesError && !instancesLoading;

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
    [instance.name, instance.remark, ...(modelsMap?.get(instance.id) ?? []).flatMap(m => [m.modelName, m.displayName])]
      .some(value => value?.toLowerCase().includes(query)));
  const isHarness = activeAgentId === "deepseek-harness";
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
  const { data: disableRuntimes = [] } = useCheckProviderDisableImpactQuery(
    pendingDisable?.id
  );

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
        lastCheckTimeRef.current=Date.now()
      }
    }
  }, [instances, checkHealth, checkAllRunning]);

  // Cleanup abort controller on unmount.
  useEffect(() => {
    return () => {
      checkAllAbortRef.current?.abort();
    };
  }, []);

  // Reset health state when switching agents.
  useEffect(() => {
    checkAllAbortRef.current?.abort();
    checkAllAbortRef.current=null;
    setCheckAllRunning(false);
    setHealthTesting(new Set());
    setHealthMap(new Map());
    lastCheckTimeRef.current = 0;
  }, [activeAgentId]);

  // Auto-check on page entry, but skip if recently checked (< 5 min).
  useEffect(() => {
    if (!instances || instances.length === 0) return;
    if (checkAllRunning) return;
    if (Date.now() - lastCheckTimeRef.current < HEALTH_CHECK_COOLDOWN) return;
    // Fire and forget — handleCheckAll manages its own lifecycle.
    handleCheckAll();
  }, [instances, checkAllRunning, handleCheckAll]);

  // ── Delete confirmation data ──
  const deleteRuntimesCount = useMemo(() => {
    if (!pendingDelete) return 0;
    return runtimes.filter((r) => r.providerInstanceId === pendingDelete.id).length;
  }, [pendingDelete, runtimes]);

  const deleteModelsCount = useMemo(() => {
    if (!pendingDelete || !modelsMap) return 0;
    return modelsMap.get(pendingDelete.id)?.length ?? 0;
  }, [pendingDelete, modelsMap]);

  return (
    <>
      <PageHeader title={t("providers")} description={t(isHarness ? "harness.connections" : "providersDesc")}>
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

      {templatesError && (
        <p className="mb-4 rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-sm text-destructive">
          {String((templatesError as Error)?.message ?? templatesError)}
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

      {/* Agent selector — iOS-style segmented control */}
      {!agentsLoading && agents && agents.length > 0 && (
        <div className="mb-5">
          <AgentTabs
            agents={agents}
            activeId={activeAgentId!}
            onChange={id => { setAgentId(id); onAgentChange(id); setSearch(""); }}
          />
        </div>
      )}

      {!!instances?.length && (
        <div className="rd-tools">
          <input type="search" placeholder={t("deck.findConnection")} aria-label={t("deck.findConnection")}
            value={search} onChange={e => setSearch(e.target.value)} />
          <span className="text-xs tabular-nums text-muted-foreground">{visible.length} / {instances.length}</span>
          <Button className="ml-auto" size="sm" variant="outline"
            disabled={checkAllRunning || !instances.some(i => i.enabled) || healthTesting.size > 0}
            onClick={handleCheckAll}>
            <Activity size={14} />{checkAllRunning ? t("deck.testing") : t("deck.test")}
          </Button>
          <Button size="sm" variant="ghost" className="text-primary"
            onClick={() => navigate({page:"runtimes",scope:{agentId:activeAgentId}})}>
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
          description={t(isHarness ? "harness.connections" : "v2NoProvidersDesc")}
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
            <span>{t("setup.provider")}</span><span>{t("setup.enabledModels")}</span>
            <span className="text-right">{t("setup.actions")}</span>
          </div>
{visible.length===0 && <div className="rd-empty">{t("deck.none")}<Button variant="outline" onClick={()=>setSearch("")}>{t("deck.clear")}</Button></div>}
{visible.map(instance=>(<ProviderInstanceCard key={instance.id}
                instance={instance}
                planCount={runtimes.filter(r => r.providerInstanceId === instance.id).length}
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
        agent={activeAgent ?? null}
        templates={templates ?? []}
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
            <span className="block">{t("cannotUndo")}</span>
          </>
        }
        confirmLabel={t("delete")}
        cancelLabel={t("cancel")}
        tone="danger"
        busy={deleteInstance.isPending}
        onConfirm={async () => {
          if (!pendingDelete) return;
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
        confirmLabel={t("v2DisableProviderConfirm")}
        cancelLabel={t("cancel")}
        tone="danger"
        busy={toggleInstance.isPending}
        onConfirm={async () => {
          if (!pendingDisable) return;
          await toggleInstance.mutateAsync({ id: pendingDisable.id, enabled: false });
          setPendingDisable(null);
        }}
        onCancel={() => setPendingDisable(null)}
      />
    </>
  );
}
