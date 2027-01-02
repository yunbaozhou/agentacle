import { useEffect } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import {
  v2Api,
  type AgentLaunchMode,
  type AddModelInput,
  type AddMonitorEndpointInput,
  type CreateProviderInstanceInput,
  type CreateRuntimeInput,
  type Model,
  type ProviderInstance,
  type SetModelsInput,
  type TimeGranularity,
  type UpdateMonitorEndpointInput,
  type UpdateProviderInstanceInput,
  type UpdateRuntimeInput,
  type UsageFilters,
  type WidgetPreferences,
} from "@/lib/v2-api";

const WIDGET_PREFERENCES_QUERY_KEY = [
  "v2",
  "preferences",
  "monitor-widget",
] as const;

function errorMessage(err: unknown, fallback: string) {
  if (err instanceof Error && err.message.trim()) return err.message;
  if (typeof err === "string" && err.trim()) return err;
  try {
    const serialized = JSON.stringify(err);
    if (serialized && serialized !== "{}") return serialized;
  } catch {
    // Ignore serialization failures and use the fallback.
  }
  return fallback;
}

// ── Queries ──

export function useV2AgentsQuery() {
  return useQuery({
    queryKey: ["v2", "agents"],
    queryFn: () => v2Api.listAgents(),
  });
}

export function useProviderTemplatesQuery(agentId: string | undefined) {
  return useQuery({
    queryKey: ["v2", "templates", agentId],
    queryFn: () => v2Api.listProviderTemplates(agentId!),
    enabled: !!agentId,
  });
}

export function useProviderInstancesQuery(agentId: string | undefined) {
  return useQuery({
    queryKey: ["v2", "instances", agentId],
    queryFn: () => v2Api.listProviderInstances(agentId!),
    enabled: !!agentId,
  });
}

/** All provider instances across every agent — for the overview panel. */
export function useAllProviderInstancesQuery() {
  return useQuery({
    queryKey: ["v2", "instances", "all"],
    queryFn: () => v2Api.listAllProviderInstances(),
  });
}

export function useModelsQuery(providerInstanceId: string | undefined) {
  return useQuery({
    queryKey: ["v2", "models", providerInstanceId],
    queryFn: () => v2Api.listModels(providerInstanceId!),
    enabled: !!providerInstanceId,
  });
}

/**
 * Batch-fetch models for all provider instances of an agent in one query.
 * Returns a Map<providerInstanceId, Model[]>. Avoids N+1 per-card queries.
 */
export function useAllModelsForAgentQuery(agentId: string | undefined) {
  const { data: instances } = useProviderInstancesQuery(agentId);
  return useProviderModelsQuery(instances, agentId);
}

export function useProviderModelsQuery(instances: ProviderInstance[] | undefined, scope = "all") {
  const ids = instances?.map(instance => instance.id).sort() ?? [];
  return useQuery({
    queryKey: ["v2", "all-models", scope, ids],
    queryFn: async () => {
      const results = await Promise.all(
        ids.map((instanceId) =>
          v2Api.listModels(instanceId).then(
            (models) => ({ instanceId, models }),
            () => ({ instanceId, models: [] as Model[] })
          )
        )
      );
      const map = new Map<string, Model[]>();
      for (const r of results) {
        map.set(r.instanceId, r.models);
      }
      return map;
    },
    enabled: ids.length > 0,
  });
}

export function useRuntimesQuery(agentId: string | undefined) {
  return useQuery({
    queryKey: ["v2", "runtimes", agentId],
    queryFn: () => v2Api.listRuntimes(agentId!),
    enabled: !!agentId,
  });
}

export function useAgentLaunchModeQuery(agentId: string | undefined) {
  return useQuery({
    queryKey: ["v2", "agent-launch-mode", agentId],
    queryFn: () => v2Api.getAgentLaunchMode(agentId!),
    enabled: !!agentId,
  });
}

export const REQUEST_LOG_PAGE_SIZE = 30;

export interface RequestLogsParams {
  page: number;
  dateStart?: string;
  dateEnd?: string;
  scope?: import("@/lib/v2-api").RequestScope;
  status?: string;
  tzOffset?: number;
}

export function useRequestLogsQuery(params: RequestLogsParams) {
  return useQuery({
    queryKey: ["v2", "request-logs", params],
    queryFn: () =>
      v2Api.listRequestLogs({
        limit: REQUEST_LOG_PAGE_SIZE,
        offset: (params.page - 1) * REQUEST_LOG_PAGE_SIZE,
        dateStart: params.dateStart,
        dateEnd: params.dateEnd,
        scope: params.scope,
        status: params.status,
        tzOffset: params.tzOffset,
      }),
    refetchInterval: 10_000,
  });
}

export function useRequestLogsCountQuery(filters?: {
  dateStart?: string;
  dateEnd?: string;
  scope?: import("@/lib/v2-api").RequestScope;
  status?: string;
  tzOffset?: number;
}) {
  return useQuery({
    queryKey: ["v2", "request-logs-count", filters],
    queryFn: () =>
      v2Api.countRequestLogs({
        dateStart: filters?.dateStart,
        dateEnd: filters?.dateEnd,
        scope: filters?.scope,
        status: filters?.status,
        tzOffset: filters?.tzOffset,
      }),
    refetchInterval: 10_000,
  });
}

export function useRequestLogStatsQuery(filters?: {
  dateStart?: string;
  dateEnd?: string;
  tzOffset?: number;
}) {
  return useQuery({
    queryKey: ["v2", "request-log-stats", filters],
    queryFn: () =>
      v2Api.getRequestLogStats({
        dateStart: filters?.dateStart,
        dateEnd: filters?.dateEnd,
        tzOffset: filters?.tzOffset,
      }),
    refetchInterval: 10_000,
  });
}

export const ACTIVITY_USAGE_PAGE_SIZE = 20;

export function useActivityUsageQuery(params: {
  page: number;
  scope?: import("@/lib/v2-api").RequestScope;
  dateStart?: string;
  dateEnd?: string;
  status?: string;
  tzOffset?: number;
}) {
  return useQuery({
    queryKey: ["v2", "activity-usage", params],
    queryFn: () =>
      v2Api.listActivityUsage({
        scope: params.scope,
        limit: ACTIVITY_USAGE_PAGE_SIZE,
        offset: (params.page - 1) * ACTIVITY_USAGE_PAGE_SIZE,
        dateStart: params.dateStart,
        dateEnd: params.dateEnd,
        status: params.status,
        tzOffset: params.tzOffset,
      }),
    refetchInterval: 10_000,
  });
}

export function useActivityUsageCountQuery(filters?: {
  scope?: import("@/lib/v2-api").RequestScope;
  dateStart?: string;
  dateEnd?: string;
  status?: string;
  tzOffset?: number;
}) {
  return useQuery({
    queryKey: ["v2", "activity-usage-count", filters],
    queryFn: () =>
      v2Api.countActivityUsage({
        scope: filters?.scope,
        dateStart: filters?.dateStart,
        dateEnd: filters?.dateEnd,
        status: filters?.status,
        tzOffset: filters?.tzOffset,
      }),
    refetchInterval: 10_000,
  });
}

export const ACTIVITY_LOGS_PAGE_SIZE = 20;

export function useActivityLogsQuery(params: { page: number }) {
  return useQuery({
    queryKey: ["v2", "activity-logs", params],
    queryFn: () =>
      v2Api.listActivityLogs({
        limit: ACTIVITY_LOGS_PAGE_SIZE,
        offset: (params.page - 1) * ACTIVITY_LOGS_PAGE_SIZE,
      }),
  });
}

export function useActivityLogsCountQuery() {
  return useQuery({
    queryKey: ["v2", "activity-logs-count"],
    queryFn: () => v2Api.countActivityLogs(),
  });
}

export function useGatewayStatusQuery() {
  return useQuery({
    queryKey: ["v2", "gateway-status"],
    queryFn: () => v2Api.getGatewayStatus(),
    refetchInterval: 3000,
  });
}

// ── Provider instance mutations ──

export function useCreateProviderInstanceMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (input: CreateProviderInstanceInput) =>
      v2Api.createProviderInstance(input),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "instances"] });
      qc.invalidateQueries({ queryKey: ["v2", "all-models"] });
      toast.success(t("v2ToastProviderSaved"));
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

export function useUpdateProviderInstanceMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (input: UpdateProviderInstanceInput) =>
      v2Api.updateProviderInstance(input),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "instances"] });
      qc.invalidateQueries({ queryKey: ["v2", "all-models"] });
      toast.success(t("v2ToastProviderSaved"));
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

export function useDeleteProviderInstanceMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (id: string) => v2Api.deleteProviderInstance(id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "instances"] });
      qc.invalidateQueries({ queryKey: ["v2", "runtimes"] });
      qc.invalidateQueries({ queryKey: ["v2", "all-models"] });
      qc.invalidateQueries({ queryKey: ["v2", "models"] });
      toast.success(t("v2ToastProviderDeleted"));
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

/** Quick toggle of a provider instance's enabled flag. */
export function useToggleProviderInstanceMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: ({ id, enabled }: { id: string; enabled: boolean }) =>
      v2Api.toggleProviderInstance(id, enabled),
    onSuccess: (instance) => {
      qc.invalidateQueries({ queryKey: ["v2", "instances"] });
      qc.invalidateQueries({ queryKey: ["v2", "all-models"] });
      toast.success(
        instance.enabled ? t("v2ToastProviderEnabled") : t("v2ToastProviderDisabled")
      );
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

/** Check connectivity to a provider instance. */
export function useCheckProviderHealthMutation() {
  return useMutation({
    mutationFn: (providerInstanceId: string) =>
      v2Api.checkProviderHealth(providerInstanceId),
  });
}

/** Check which runtimes would be affected by disabling a provider. */
export function useCheckProviderDisableImpactQuery(providerInstanceId: string | undefined) {
  return useQuery({
    queryKey: ["v2", "disable-impact", providerInstanceId],
    queryFn: () => v2Api.checkProviderDisableImpact(providerInstanceId!),
    enabled: !!providerInstanceId,
  });
}

// ── Model mutations ──

export function useAddModelMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (input: AddModelInput) => v2Api.addModel(input),
    onSuccess: (_data, vars) => {
      qc.invalidateQueries({
        queryKey: ["v2", "models", vars.providerInstanceId],
      });
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

export function useDeleteModelMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (id: string) => v2Api.deleteModel(id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "models"] });
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

/** Replace the full model set of an instance in one call. Invalidates the
 * instance's models and the instances list (model counts may change). */
export function useSetModelsMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (input: SetModelsInput) => v2Api.setModels(input),
    onSuccess: (data, vars) => {
      // Write the post-save model list straight into the cache. The mutation
      // already returns the full resulting list, so we don't depend on the
      // refetch below — which would otherwise be cancelled: handleSave() calls
      // onSaved() (closing the drawer → AddProviderSheet unmounts → the models
      // query observer unmounts) the instant mutateAsync resolves, while the
      // invalidation refetch is still in flight. With the refetch cancelled the
      // cache stays at the pre-save list, and the next edit seeds the form from
      // that stale data before the remount-triggered refetch lands — so deleted
      // models reappear. Mirroring into the all-models map keeps the cards in
      // sync instantly too.
      qc.setQueryData(["v2", "models", vars.providerInstanceId], data);
      qc.setQueriesData({ queryKey: ["v2", "all-models"] }, (old: unknown) => {
        if (!(old instanceof Map)) return old;
        const next = new Map<string, Model[]>(old as Map<string, Model[]>);
        next.set(vars.providerInstanceId, data);
        return next;
      });
      qc.invalidateQueries({
        queryKey: ["v2", "models", vars.providerInstanceId],
      });
      qc.invalidateQueries({ queryKey: ["v2", "all-models"] });
      qc.invalidateQueries({ queryKey: ["v2", "instances"] });
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

// ── Runtime mutations ──

export function useCreateRuntimeMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (input: CreateRuntimeInput) => v2Api.createRuntime(input),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "runtimes"] });
      toast.success(t("v2ToastRuntimeSaved"));
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

export function useUpdateRuntimeMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (input: UpdateRuntimeInput) => v2Api.updateRuntime(input),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "runtimes"] });
      toast.success(t("v2ToastRuntimeSaved"));
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

export function useDeleteRuntimeMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (id: string) => v2Api.deleteRuntime(id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "runtimes"] });
      toast.success(t("v2ToastRuntimeDeleted"));
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

export function useUseRuntimeMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (runtimeId: string) => v2Api.useRuntime(runtimeId),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "runtimes"] });
      toast.success(t("v2ToastRuntimeApplied"));
    },
    onError: (err: unknown) => {
      toast.error(errorMessage(err, t("toastError")));
      qc.invalidateQueries({ queryKey: ["v2", "runtimes"] });
    },
  });
}

// ── Claude takeover ──

export function useSetAgentLaunchModeMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: ({ agentId, mode }: { agentId: string; mode: AgentLaunchMode }) =>
      v2Api.setAgentLaunchMode(agentId, mode),
    onSuccess: (mode, vars) => {
      qc.setQueryData(["v2", "agent-launch-mode", vars.agentId], mode);
      if (vars.agentId === "codex") {
        qc.invalidateQueries({ queryKey: ["v2", "codex-plugin-compat"] });
      }
      toast.success(t("v2ToastAgentTakeoverSaved"));
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

export function useTakeoverStatusQuery() {
  return useQuery({
    queryKey: ["v2", "takeover"],
    queryFn: () => v2Api.takeoverStatus(),
  });
}

export function useSetTakeoverMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (enable: boolean) =>
      enable ? v2Api.ensureClaudeTakeover() : v2Api.removeClaudeTakeover(),
    onSuccess: (status, enable) => {
      qc.setQueryData(["v2", "takeover"], status);
      toast.success(enable ? t("v2TakeoverEnabled") : t("v2TakeoverDisabled"));
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

// ── Gateway ──

export function useRestartGateway() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: () => v2Api.restartGateway(),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "gateway-status"] });
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

// ── Claude plugin compatibility ──

export function useClaudePluginCompatStatusQuery() {
  return useQuery({
    queryKey: ["v2", "claude-plugin-compat"],
    queryFn: () => v2Api.getClaudePluginCompatStatus(),
    refetchInterval: 5000,
  });
}

export function useSetClaudePluginCompatMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (enabled: boolean) => v2Api.setClaudePluginCompat(enabled),
    onSuccess: (status, enabled) => {
      qc.setQueryData(["v2", "claude-plugin-compat"], status);
      qc.invalidateQueries({ queryKey: ["v2", "gateway-status"] });
      toast.success(
        enabled
          ? t("claudePluginCompatEnabled")
          : t("claudePluginCompatDisabled")
      );
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

// ── Codex plugin compatibility ──

export function useCodexPluginCompatStatusQuery() {
  return useQuery({
    queryKey: ["v2", "codex-plugin-compat"],
    queryFn: () => v2Api.getCodexPluginCompatStatus(),
    refetchInterval: 5000,
  });
}

export function useSetCodexPluginCompatMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (enabled: boolean) => v2Api.setCodexPluginCompat(enabled),
    onSuccess: (status, enabled) => {
      qc.setQueryData(["v2", "codex-plugin-compat"], status);
      qc.invalidateQueries({ queryKey: ["v2", "gateway-status"] });
      toast.success(
        enabled
          ? t("codexPluginCompatEnabled")
          : t("codexPluginCompatDisabled")
      );
    },
    onError: (err: unknown) => toast.error(errorMessage(err, t("toastError"))),
  });
}

// ── Usage analytics ──

export function useFilterOptionsQuery() {
  return useQuery({
    queryKey: ["v2", "analytics", "filter-options"],
    queryFn: () => v2Api.getFilterOptions(),
    staleTime: 60_000, // filter options don't change often
  });
}

export function useUsageSummaryQuery(filters: UsageFilters) {
  return useQuery({
    queryKey: ["v2", "analytics", "summary", filters],
    queryFn: () => v2Api.getUsageSummary(filters),
    refetchInterval: 30_000,
  });
}

/** Per-provider usage totals — for the overview panel. */
export function useUsageByProviderQuery(filters: UsageFilters) {
  return useQuery({
    queryKey: ["v2", "analytics", "by-provider", filters],
    queryFn: () => v2Api.getUsageByProvider(filters),
  });
}

export function useUsageTrendQuery(
  filters: UsageFilters,
  granularity: TimeGranularity
) {
  return useQuery({
    queryKey: ["v2", "analytics", "trend", filters, granularity],
    queryFn: () => v2Api.getUsageTrend(filters, granularity),
    refetchInterval: 30_000,
  });
}

// ── App preferences ──

export function useCloseBehaviorQuery() {
  return useQuery({
    queryKey: ["v2", "preferences", "close-behavior"],
    queryFn: () => v2Api.getCloseBehavior(),
    staleTime: Infinity,
  });
}

export function useSetCloseBehaviorMutation() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (closeToTray: boolean) =>
      v2Api.setCloseBehavior(closeToTray),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "preferences"] });
    },
  });
}

export function useWidgetPreferencesQuery() {
  const qc = useQueryClient();
  const query = useQuery({
    queryKey: WIDGET_PREFERENCES_QUERY_KEY,
    queryFn: () => v2Api.getWidgetPreferences(),
    staleTime: Infinity,
    // No refetchInterval needed: staleTime: Infinity keeps the cached value;
    // useSetWidgetPreferencesMutation invalidates on write.
  });

  // The monitor widget runs in a separate webview window with its own query
  // client. When preferences change from the main window's settings drawer,
  // the mutation's invalidation only reaches the main window's cache. Listen
  // for the Rust-emitted event so the widget window also refetches.
  useEffect(() => {
    let disposed = false;
    const unlisten = listen("widget-preferences-changed", () => {
      if (!disposed) {
        void qc.refetchQueries({
          queryKey: WIDGET_PREFERENCES_QUERY_KEY,
          type: "active",
        });
      }
    });
    return () => {
      disposed = true;
      unlisten.then((stop) => stop()).catch(() => {});
    };
  }, [qc]);

  return query;
}

export function useSetWidgetPreferencesMutation() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (preferences: WidgetPreferences) =>
      v2Api.setWidgetPreferences(preferences),
    onMutate: async (preferences) => {
      await qc.cancelQueries({ queryKey: WIDGET_PREFERENCES_QUERY_KEY });
      const previous = qc.getQueryData<WidgetPreferences>(
        WIDGET_PREFERENCES_QUERY_KEY
      );
      qc.setQueryData(WIDGET_PREFERENCES_QUERY_KEY, preferences);
      return { previous };
    },
    onError: (_err, _preferences, context) => {
      if (context?.previous) {
        qc.setQueryData(WIDGET_PREFERENCES_QUERY_KEY, context.previous);
      }
    },
    onSettled: () => {
      qc.invalidateQueries({ queryKey: WIDGET_PREFERENCES_QUERY_KEY });
    },
  });
}

export function useMonitorSnapshotQuery(mode: "live" | "overview" = "live") {
  const queryClient = useQueryClient();
  useEffect(() => {
    if (mode === "overview") return;
    // The backend announces every change (hook event, proxied request,
    // pushed status), so the view updates right away.
    const unlisten = listen("monitor-changed", () =>
      queryClient.invalidateQueries({ queryKey: ["v2", "monitor-snapshot"] }),
    );
    return () => void unlisten.then((stop) => stop());
  }, [mode, queryClient]);
  return useQuery({
    queryKey: ["v2", "monitor-snapshot"],
    queryFn: () => v2Api.getMonitorSnapshot(),
    staleTime: mode === "overview" ? 30_000 : 0,
    retry: mode === "overview" ? false : undefined,
    refetchInterval: mode === "overview" ? 30_000 : query => query.state.data?.summary.blue ? 1000 : 5000,
    refetchIntervalInBackground: mode === "live",
  });
}

// ── Monitor Protocol Endpoints (MSEP) ──

export function useMonitorEndpointsQuery() {
  return useQuery({
    queryKey: ["v2", "monitor-endpoints"],
    queryFn: () => v2Api.listMonitorEndpoints(),
    staleTime: 30_000,
  });
}

export function useAddMonitorEndpointMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (input: AddMonitorEndpointInput) =>
      v2Api.addMonitorEndpoint(input),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "monitor-endpoints"] });
      toast.success(t("monitorEndpointAdded"));
    },
    onError: (err: unknown) =>
      toast.error(errorMessage(err, t("toastError"))),
  });
}

export function useUpdateMonitorEndpointMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (input: UpdateMonitorEndpointInput) =>
      v2Api.updateMonitorEndpoint(input),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "monitor-endpoints"] });
      toast.success(t("monitorEndpointUpdated"));
    },
    onError: (err: unknown) =>
      toast.error(errorMessage(err, t("toastError"))),
  });
}

export function useRemoveMonitorEndpointMutation() {
  const qc = useQueryClient();
  const { t } = useTranslation();
  return useMutation({
    mutationFn: (id: string) => v2Api.removeMonitorEndpoint(id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "monitor-endpoints"] });
      toast.success(t("monitorEndpointRemoved"));
    },
    onError: (err: unknown) =>
      toast.error(errorMessage(err, t("toastError"))),
  });
}

export function useUpdateMonitorCategoryMutation() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (input: {
      agentId: string;
      categoryName?: string;
      iconB64?: string | null;
    }) => v2Api.updateMonitorCategory(input),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: ["v2", "monitor-endpoints"] });
    },
  });
}

const RUNTIME_OPTIONS_KEY = ["v2", "runtime-options"] as const;

/** Options shared with `agt` (terminal bridge, log privacy, guardrails). */
export function useRuntimeOptions() {
  const client = useQueryClient();
  useEffect(() => {
    // Another window (or the tray) may change the options.
    const unlisten = listen("runtime-options-changed", () =>
      client.invalidateQueries({ queryKey: RUNTIME_OPTIONS_KEY }),
    );
    return () => void unlisten.then((stop) => stop());
  }, [client]);
  return useQuery({ queryKey: RUNTIME_OPTIONS_KEY, queryFn: () => v2Api.runtimeOptions() });
}
