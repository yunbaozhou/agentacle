import { useState, useMemo, useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import { ArrowRight, Cable, Plus, Route, Search, SlidersHorizontal } from "lucide-react";
import { primaryModel } from "./runtime-card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { PageHeader } from "@/components/layout/page-header";
import { EmptyState } from "@/components/common/empty-state";
import { ConfirmDialog } from "@/components/common/confirm-dialog";
import { Skeleton } from "@/components/ui/skeleton";
import { AgentTabs } from "@/components/common/agent-tabs";
import { ProviderRuntimeSection } from "@/components/runtimes/provider-runtime-section";
import { EditRuntimeDrawer } from "@/components/runtimes/edit-runtime-drawer";
import { TakeoverCard } from "@/components/runtimes/takeover-card";
import { GatewayCard } from "@/components/runtimes/gateway-card";
import { PluginCompatEntry } from "@/components/runtimes/plugin-compat-entry";
import { AgentLaunchModeCard } from "@/components/runtimes/agent-launch-mode-card";
import {
  useAgentLaunchModeQuery,
  useAllModelsForAgentQuery,
  useRuntimesQuery,
  useV2AgentsQuery,
  useProviderInstancesQuery,
  useProviderTemplatesQuery,
  useDeleteRuntimeMutation,
  useUseRuntimeMutation,
  useCheckProviderHealthMutation,
} from "@/lib/query/v2-hooks";
import type { ProviderHealthCheck, Runtime } from "@/lib/v2-api";
import { navigate, type Destination } from "@/lib/workbench";
import { RecentRequest } from "./recent-request";


// ── Module-level health cache (shared with providers page) ──

interface CachedHealth {
  data: ProviderHealthCheck;
  checkedAt: number;
}

const HEALTH_CACHE_TTL = 5 * 60 * 1000; // 5 minutes
const healthCache = new Map<string, CachedHealth>();

export function RuntimesPage({ initial, initialAgentId, onAgentChange }: {
  initial?: Destination; initialAgentId?: string; onAgentChange: (id: string) => void;
}) {
  const { t } = useTranslation();
  const { data: agents, isLoading: loadingAgents, isError: agentsFailed, refetch: reloadAgents } = useV2AgentsQuery();
  const settings = useRef<HTMLButtonElement>(null);
  const [settingsOpen, setSettingsOpen] = useState(initial?.section === "gateway");
  useEffect(() => {
    if (initial?.section === "gateway") {
      setSettingsOpen(true);
      settings.current?.scrollIntoView({ block: "nearest" });
    }
  }, [initial]);
  const [agentId, setAgentId] = useState(initial?.scope?.agentId ?? initialAgentId);
  const [drawerOpen, setDrawerOpen] = useState(!!initial?.createPlan);
  const [addProviderId, setAddProviderId] = useState(initial?.scope?.providerInstanceId);
  const [editing, setEditing] = useState<Runtime | null>(null);
  const [pendingDelete, setPendingDelete] = useState<Runtime | null>(null);
  const [searchQuery, setSearchQuery] = useState(initial?.scope?.runtimeId ?? "");

  const activeAgentId = agentId ?? agents?.[0]?.id;
  const isHarness = activeAgentId === "deepseek-harness";
  const activeAgentName =
    agents?.find((agent) => agent.id === activeAgentId)?.name ?? activeAgentId;
  const { data: runtimes, isLoading, isError: failed, refetch } = useRuntimesQuery(activeAgentId);
  const { data: instances, isLoading: waiting, isError: connectionError, refetch: reloadConnections } = useProviderInstancesQuery(activeAgentId);
  const { data: templates } = useProviderTemplatesQuery(activeAgentId);
  const { data: models } = useAllModelsForAgentQuery(
    runtimes?.some((plan) => plan.modelId) ? activeAgentId : undefined,
  );
  const mode = useAgentLaunchModeQuery(isHarness || activeAgentId === "workbuddy" ? undefined : activeAgentId);
  const defaultPlan = runtimes?.find((runtime) => runtime.isDefault);
  const defaultProvider = instances?.find((instance) => instance.id === defaultPlan?.providerInstanceId);
  const defaultModel = defaultPlan && primaryModel(defaultPlan,
    models?.get(defaultPlan.providerInstanceId)?.find(m => m.id === defaultPlan.modelId)?.modelName);
  const useRuntime = useUseRuntimeMutation();
  const deleteRuntime = useDeleteRuntimeMutation();
  const checkHealth = useCheckProviderHealthMutation();

  // ── Group runtimes by provider instance ──

  // template id → logo key (for ProviderMark).
  const templateLogoById = useMemo(() => {
    const map = new Map<string, string | null | undefined>();
    templates?.forEach((tpl) => map.set(tpl.id, tpl.logo));
    return map;
  }, [templates]);

  // Ordered groups: the provider with the currently in-use (isDefault)
  // runtime is pinned to the top; remaining providers are sorted enabled-first
  // then disabled. Providers with no runtimes are skipped.
  // Within each group, the default runtime is always shown first.
  const groupedRuntimes = useMemo(() => {
    if (!runtimes || !instances) return [];

    const byProvider = new Map<string, Runtime[]>();
    for (const rt of runtimes) {
      const group = byProvider.get(rt.providerInstanceId) ?? [];
      group.push(rt);
      byProvider.set(rt.providerInstanceId, group);
    }

    return instances
      .filter((inst) => byProvider.has(inst.id))
      .sort((a, b) => {
        // Provider with the default (in-use) runtime always on top.
        const aHasDefault = byProvider.get(a.id)?.some((rt) => rt.isDefault) ?? false;
        const bHasDefault = byProvider.get(b.id)?.some((rt) => rt.isDefault) ?? false;
        if (aHasDefault !== bHasDefault) return aHasDefault ? -1 : 1;
        // Within the same tier, enabled before disabled.
        return Number(b.enabled) - Number(a.enabled);
      })
      .map((inst) => ({
        instance: inst,
        // Sort runtimes within each group: default first, then alphabetically
        runtimes: byProvider.get(inst.id)!.sort((a, b) => {
          if (a.isDefault !== b.isDefault) return a.isDefault ? -1 : 1;
          return a.name.localeCompare(b.name);
        }),
      }));
  }, [runtimes, instances]);

  const query = searchQuery.trim().toLowerCase();
  const visibleGroups = groupedRuntimes.map(({ instance, runtimes }) => ({
    instance,
    runtimes: !query || instance.name.toLowerCase().includes(query)
      ? runtimes
      : runtimes.filter((plan) => [
          plan.id, plan.name,
          models?.get(instance.id)?.find((model) => model.id === plan.modelId)?.modelName,
          ...Object.values(plan.roleModels ?? {}),
        ].some((value) => value?.toLowerCase().includes(query))),
  })).filter((group) => group.runtimes.length > 0);


  // ── Provider health (reads/writes the module-level cache) ──

  const [healthMap, setHealthMap] = useState<Map<string, ProviderHealthCheck | null>>(() => {
    // Seed from module-level cache on mount.
    const initial = new Map<string, ProviderHealthCheck | null>();
    for (const [id, cached] of healthCache) {
      initial.set(id, cached.data);
    }
    return initial;
  });
  const [healthTesting, setHealthTesting] = useState<Set<string>>(new Set());
  const healthAbortRef = useRef<AbortController | null>(null);

  // Reset health UI state when switching agents; abort in-flight checks.
  useEffect(() => {
    healthAbortRef.current?.abort();
    setHealthTesting(new Set());
  }, [activeAgentId]);

  // Auto-check health for all enabled instances with runtimes (sequential).
  useEffect(() => {
    if (groupedRuntimes.length === 0) return;

    const controller = new AbortController();
    healthAbortRef.current?.abort();
    healthAbortRef.current = controller;

    const enabledInstances = groupedRuntimes
      .filter(({ instance }) => instance.enabled)
      .map(({ instance }) => instance);

    (async () => {
      for (const inst of enabledInstances) {
        if (controller.signal.aborted) break;
        // Skip if cache is still fresh.
        const cached = healthCache.get(inst.id);
        if (cached && Date.now() - cached.checkedAt < HEALTH_CACHE_TTL) continue;

        setHealthTesting((prev) => new Set(prev).add(inst.id));
        try {
          const result = await checkHealth.mutateAsync(inst.id);
          if (controller.signal.aborted) break;
          healthCache.set(inst.id, { data: result, checkedAt: Date.now() });
          setHealthMap((prev) => new Map(prev).set(inst.id, result));
        } catch {
          // Error reflected by HealthDot fallback; no toast needed.
        } finally {
          if (!controller.signal.aborted) {
            setHealthTesting((prev) => {
              const next = new Set(prev);
              next.delete(inst.id);
              return next;
            });
          }
        }
        if (!controller.signal.aborted) await new Promise((r) => setTimeout(r, 200));
      }
    })();

    return () => controller.abort();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [groupedRuntimes]);

  function handleAddFromSection(providerInstanceId: string) {
    setEditing(null);
    setAddProviderId(providerInstanceId);
    setDrawerOpen(true);
  }

  function handleAddFromPage() {
    setEditing(null);
    setAddProviderId(undefined);
    setDrawerOpen(true);
  }

  function handleDrawerClose() {
    setDrawerOpen(false);
    setEditing(null);
    setAddProviderId(undefined);
  }

  const hasConnections = !!instances?.length;
  const ready = !loadingAgents && !isLoading && !waiting && !failed && !connectionError && !agentsFailed;
  const hasPlans = ready && !!runtimes?.length;

  return (
    <>
      <PageHeader title={t("runtimes")} description={t(isHarness ? "harness.plans" : "setup.plans")}>
        {activeAgentId && (
          <Button variant="outline" size="sm" onClick={() => navigate({page:"providers",scope:{agentId:activeAgentId}})}>
            <Cable />{t("providers")}
          </Button>
        )}
        {hasPlans && activeAgentId && (
          <Button size="sm" onClick={handleAddFromPage}>
            <Plus />{t("v2AddRuntime")}
          </Button>
        )}
      </PageHeader>
      {!!agents?.length && activeAgentId && (
        <AgentTabs agents={agents} activeId={activeAgentId} onChange={(id) => {
          setAgentId(id);
          onAgentChange(id);
          setSearchQuery("");
        }} />
      )}
      {(!isHarness || hasPlans) && <div className="rd-tools">
        {hasPlans && (
          <label className="rd-search">
            <Search size={15} />
            <Input
              type="search"
              aria-label={t("searchRuntimes")}
              placeholder={t("searchRuntimes")}
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
            />
          </label>
        )}
        {!isHarness && <Button
          ref={settings}
          size="sm"
          variant="outline"
          className="ml-auto bg-card aria-expanded:border-primary aria-expanded:text-primary"
          aria-expanded={settingsOpen}
          aria-controls="plan-settings"
          onClick={() => setSettingsOpen(!settingsOpen)}
        >
          <SlidersHorizontal />{t("deck.config")}
        </Button>}
      </div>}
      {settingsOpen && !isHarness && (
        <div id="plan-settings" className="mb-4 grid gap-3 md:grid-cols-2">
          {activeAgentId !== "workbuddy" && <TakeoverCard />}
          <GatewayCard />
          {activeAgentId && activeAgentId !== "workbuddy" && <>
            <AgentLaunchModeCard agentId={activeAgentId} />
            <PluginCompatEntry agentId={activeAgentId} onNavigateToSettings={() => navigate({ page: "settings", section: "plugins" })} />
          </>}
        </div>
      )}
      {hasPlans && (
        <div className="rd-panel rd-plan-status" role="status">
          <div className="rd-plan-route">
            <div className="flex-1">
              <small>{t("planDefault")}</small>
              <strong className="block truncate text-primary" title={defaultPlan?.name}>
                {defaultPlan?.name ?? t("v2NoActiveRuntime")}
              </strong>
            </div>
            <ArrowRight size={14} />
            <div className="flex-1">
              <small>{t("setup.provider")}</small>
              <span className="block truncate" title={defaultProvider?.name}>{defaultProvider?.name ?? "—"}</span>
            </div>
            <ArrowRight size={14} />
            <div className="flex-1">
              <small>{t("setup.primary")}</small>
              <span className="block truncate font-mono" title={defaultModel}>{defaultModel || "—"}</span>
            </div>
          </div>
          {defaultProvider && !defaultProvider.enabled && <span className="rd-badge rd-gray">{t("v2Disabled")}</span>}
          {isHarness ? null : mode.isError ? (
            <button className="text-primary" onClick={() => void mode.refetch()}>
              {t("v2LaunchModeTitle")} · {t("deck.retry")}
            </button>
          ) : mode.data === "official" ? (
            <button className="rd-amber rounded-md px-2 py-1" onClick={() => setSettingsOpen(true)}>{t("planDirect")}</button>
          ) : (
            <p className="w-full text-xs text-muted-foreground">{t("runtimesDesc")}</p>
          )}
        </div>
      )}
      {failed || connectionError || agentsFailed ? (
        <div className="rd-empty rd-panel" role="alert">
          {t("wb.failed")}
          <Button variant="outline" onClick={() => {
            void reloadAgents();
            if (activeAgentId) {
              void refetch();
              void reloadConnections();
            }
          }}>{t("deck.retry")}</Button>
        </div>
      ) : !ready ? (
        <div className="space-y-3">
          {[0, 1, 2].map((i) => <Skeleton key={i} className="h-24 rounded-lg" />)}
        </div>
      ) : !hasPlans ? (
        <EmptyState
          className="rd-panel"
          icon={Route}
          title={t("v2NoRuntimes")}
          description={t(hasConnections ? "v2NoRuntimesDesc" : "planNeedsConnection")}
          action={activeAgentId && (
            <Button
              size="sm"
              onClick={hasConnections ? handleAddFromPage : () => navigate({
                page: "providers", scope: { agentId: activeAgentId }, createConnection: true,
              })}
            >
              <Plus />{t(hasConnections ? "v2AddRuntime" : "wb.connect")}
            </Button>
          )}
        />
      ) : !visibleGroups.length ? (
        <div className="rd-panel rd-empty">
          {t("deck.none")}
          <Button variant="outline" onClick={() => setSearchQuery("")}>{t("deck.clear")}</Button>
        </div>
      ) : (
        <div className="space-y-3">
          {visibleGroups.map(({ instance, runtimes: groupRuntimes }) => {
            return (
              <ProviderRuntimeSection
                key={instance.id + Boolean(query)}
                instance={instance}
                templateLogo={
                  instance.templateId
                    ? templateLogoById.get(instance.templateId)
                    : undefined
                }
                runtimes={groupRuntimes}
                agentId={activeAgentId!}
                health={healthMap.get(instance.id) ?? null}
                healthTesting={healthTesting.has(instance.id)}
                models={models?.get(instance.id)}
                onAddRuntime={handleAddFromSection}
                onUseRuntime={(id) => useRuntime.mutate(id)}
                onEditRuntime={(runtime) => {
                  setEditing(runtime);
                  setDrawerOpen(true);
                }}
                onDeleteRuntime={setPendingDelete}
                useRuntimePending={useRuntime.isPending}
                useRuntimeVariables={useRuntime.variables}
              />
            );
          })}
        </div>
      )}
      {activeAgentId && !isHarness && (
        <div className="mt-4">
          <RecentRequest agentId={activeAgentId} projectId={initial?.scope?.projectId} />
        </div>
      )}

      <EditRuntimeDrawer
        open={drawerOpen}
        agentId={activeAgentId ?? ""}
        agentName={activeAgentName}
        runtime={editing}
        defaultProviderInstanceId={addProviderId}
        onClose={handleDrawerClose}
        onSaved={handleDrawerClose}
      />

      <ConfirmDialog
        open={!!pendingDelete}
        title={t("v2DeleteRuntimeTitle", { name: pendingDelete?.name ?? "" })}
        description={t("cannotUndo")}
        confirmLabel={t("delete")}
        cancelLabel={t("cancel")}
        tone="danger"
        busy={deleteRuntime.isPending}
        onConfirm={async () => {
          if (!pendingDelete) return;
          await deleteRuntime.mutateAsync(pendingDelete.id);
          setPendingDelete(null);
        }}
        onCancel={() => setPendingDelete(null)}
      />
    </>
  );
}
