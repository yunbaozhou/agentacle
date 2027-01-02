import { invoke } from "@tauri-apps/api/core";

/**
 * V2 API surface: agents, provider templates/instances, models, runtimes.
 * Mirrors the safe-invoke pattern in `lib/api.ts`. Backed by the Rust commands
 * in `src-tauri/src/v2.rs`.
 */

function isTauriReady(): boolean {
  return typeof window !== "undefined" && !!(window as any).__TAURI_INTERNALS__;
}

async function waitForTauri(timeoutMs = 3000): Promise<void> {
  if (isTauriReady()) return;
  return new Promise((resolve, reject) => {
    const start = Date.now();
    const check = () => {
      if (isTauriReady()) resolve();
      else if (Date.now() - start > timeoutMs)
        reject(new Error("Tauri bridge not ready"));
      else setTimeout(check, 100);
    };
    setTimeout(check, 100);
  });
}

async function safeInvoke<T>(cmd: string, args?: Record<string, any>): Promise<T> {
  await waitForTauri();
  return invoke<T>(cmd, args);
}

// ── Types (camelCase, matching serde rename_all) ──

export type ProtocolType = "anthropic" | "openai-compatible";
export type ModelDiscoveryType = "endpoint" | "preset";
export type AgentLaunchMode = "agentacle" | "official";

export interface V2Agent {
  id: string;
  name: string;
  command: string;
  protocolType: ProtocolType;
  baseUrlEnv: string;
  apiKeyEnv?: string | null;
  enabled: boolean;
}

export interface PresetModel {
  displayName: string;
  modelName: string;
}

export interface ProviderTemplate {
  id: string;
  agentId: string;
  name: string;
  logo?: string | null;
  website?: string | null;
  providerType: string;
  protocolType: ProtocolType;
  defaultBaseUrl: string;
  authType: string;
  authHeader: string;
  modelDiscoveryType: ModelDiscoveryType;
  modelDiscoveryPath?: string | null;
  presetModels: PresetModel[];
  /** How this provider handles Responses API requests. null = auto-detect. */
  responsesApi?: "auto" | "native" | "chat-completions" | null;
  enabled: boolean;
  version: number;
}

export interface ProviderInstance {
  agentIds: string[];
  id: string;
  agentId: string;
  templateId?: string | null;
  name: string;
  remark?: string | null;
  baseUrl: string;
  protocolType: ProtocolType;
  authType: string;
  authHeader: string;
  keyRef: string;
  /** Secret-store reference for extra request headers, if any. */
  headersRef?: string | null;
  /** Responses API support override. null = inherit from template or auto-detect. */
  responsesApi?: "auto" | "native" | "chat-completions" | null;
  enabled: boolean;
  createdAt: string;
  updatedAt: string;
}

export interface SecretPreview {
  hasSecret: boolean;
  preview?: string | null;
}

/** Masked preview of a provider instance's extra headers (name → masked value). */
export interface ProviderHeadersPreview {
  hasHeaders: boolean;
  headers: Record<string, string>;
}

export interface Model {
  id: string;
  providerInstanceId: string;
  displayName: string;
  modelName: string;
  capabilityTags: string[];
  contextWindow?: number | null;
  supportStream: boolean;
  supportTool: boolean;
  supportVision: boolean;
  enabled: boolean;
}

export interface DiscoveredModel {
  displayName: string;
  modelName: string;
}

export interface Runtime {
  id: string;
  agentId: string;
  name: string;
  providerInstanceId: string;
  modelId: string | null;
  /** Per-role model overrides (Claude: sonnet/opus/haiku/fable → model name). */
  roleModels: Record<string, string>;
  isDefault: boolean;
  enabled: boolean;
  createdAt: string;
  updatedAt: string;
}

// ── Inputs ──

export interface CreateProviderInstanceInput {
  agentIds?: string[];
  agentId: string;
  templateId?: string | null;
  name: string;
  remark?: string | null;
  baseUrl: string;
  protocolType: ProtocolType;
  authType: string;
  authHeader: string;
  apiKey?: string | null;
  /** Extra request headers (name → value) stored under a `headers_ref`. */
  extraHeaders?: Record<string, string> | null;
  /** Responses API support override. "auto" is the explicit default. */
  responsesApi?: "auto" | "native" | "chat-completions";
}

export interface UpdateProviderInstanceInput {
  agentIds?: string[];
  id: string;
  name: string;
  remark?: string | null;
  baseUrl: string;
  protocolType: ProtocolType;
  authType: string;
  authHeader: string;
  apiKey?: string | null;
  /** `null`/`undefined` = leave untouched; a map (empty ok) = replace whole. */
  extraHeaders?: Record<string, string> | null;
  /** `undefined` = leave unchanged; `true`/`false` = toggle. */
  enabled?: boolean;
  /** Responses API support override. */
  responsesApi?: "auto" | "native" | "chat-completions";
}

export interface AddModelInput {
  providerInstanceId: string;
  displayName: string;
  modelName: string;
  capabilityTags?: string[];
  contextWindow?: number | null;
  supportStream?: boolean;
  supportTool?: boolean;
  supportVision?: boolean;
}

/** Stateless model probe — discover/fetch models before an instance is saved. */
export interface ProbeModelsInput {
  baseUrl: string;
  apiKey?: string | null;
  authHeader: string;
  modelDiscoveryPath?: string | null;
  extraHeaders?: Record<string, string> | null;
}

export interface SetModelInput {
  displayName: string;
  modelName: string;
}

/** Replace the full model set of an instance in one call (id-preserving upsert). */
export interface SetModelsInput {
  providerInstanceId: string;
  models: SetModelInput[];
}

export interface CreateRuntimeInput {
  agentId: string;
  name: string;
  providerInstanceId: string;
  /** Optional now — when omitted the backend fills it from the instance's first model. */
  modelId?: string;
  roleModels?: Record<string, string>;
  isDefault?: boolean;
}

export interface UpdateRuntimeInput {
  id: string;
  name: string;
  providerInstanceId: string;
  modelId?: string;
  roleModels?: Record<string, string>;
}

export interface GatewayStatus {
  running: boolean;
  port: number;
  address: string;
  requestCount: number;
  startedAt: string | null;
  lastRequestAt: string | null;
  error: string | null;
}

export interface ClaudePluginCompatStatus {
  enabled: boolean;
  synced: boolean;
  settingsPath: string;
  gatewayAddress: string;
  managedEnv: Record<string, string>;
  lastSyncedAt: string | null;
  lastBackupPath: string | null;
  issue: string | null;
  gatewayRunning: boolean;
  routedRequestCount: number | null;
  lastRequestAt: string | null;
}

export interface CodexPluginCompatStatus {
  enabled: boolean;
  synced: boolean;
  gatewayAddress: string;
  lastSyncedAt: string | null;
  lastBackupPath: string | null;
  issue: string | null;
  gatewayRunning: boolean;
  routedRequestCount: number | null;
  lastRequestAt: string | null;
}

export interface GeminiPluginCompatStatus {
  enabled: boolean;
  synced: boolean;
  settingsPath: string;
  gatewayAddress: string;
  managedEnv: Record<string, string>;
  lastSyncedAt: string | null;
  lastBackupPath: string | null;
  issue: string | null;
  gatewayRunning: boolean;
  routedRequestCount: number | null;
  lastRequestAt: string | null;
}

/** Result of a connectivity health check against a provider instance. */
export interface ProviderHealthCheck {
  ok: boolean;
  status: number | null;
  latencyMs: number;
  error: string | null;
}

export interface UseRuntimeResult {
  runtimeId: string;
  message: string;
  viaGateway: boolean;
}

export type RequestScope = Partial<Record<"projectId" | "agentId" | "sessionId" | "providerInstanceId" | "runtimeId", string>>;

export interface UsageCost {
  amounts: Record<string, number>;
  priced: number;
  unpriced: number;
  estimated: number;
  missing: number;
  legacy: number;
}

export interface UsagePrice {
  providerInstanceId: string;
  modelName: string | null;
  currency: string;
  inputPerMillion: number;
  outputPerMillion: number;
  cacheReadPerMillion: number;
  cacheWritePerMillion: number;
  effectiveFrom: string;
}

export interface PriceBook {
  options: { id: string; name: string | null; model: string | null }[];
  prices: UsagePrice[];
}

export interface ProjectUsage {
  parts: UsagePart[];
  cost: UsageCost;
  written: number;
  estimatedInput: number;
  estimatedOutput: number;
  timed: number;
  duration: number;
  id: string | null;
  name: string | null;
  requests: number;
  success: number;
  latency: number | null;
  input: number;
  output: number;
  cached: number;
}

export interface UsagePart extends Omit<ProjectUsage, "parts" | "id" | "name" | "latency"> {
  providerInstanceId: string | null;
  provider: string | null;
  model: string | null;
}

export interface RequestLog {
  cost: UsageCost;
  turnId?: string | null;
  turnIndex?: number | null;
  trace?: {
    identity: string;
    requestedModel?: string | null;
    initialModel?: string | null;
    fallbackStatus?: number | null;
    optionRetry: boolean;
    firstChunkMs?: number | null;
    completedMs?: number | null;
    reason?: string | null;
  } | null;
  usageSource: string;
  id: string;
  projectId?: string | null;
  projectName?: string | null;
  projectPath?: string | null;
  sessionId?: string | null;
  conversationId?: string | null;
  conversationName?: string | null;
  activityId?: string | null;
  activityType?: string | null;
  activityName?: string | null;
  correlationId?: string | null;
  agentId?: string | null;
  agentName?: string | null;
  runtimeId?: string | null;
  runtimeName?: string | null;
  providerInstanceId?: string | null;
  providerName?: string | null;
  modelId?: string | null;
  modelName?: string | null;
  requestPath?: string | null;
  statusCode?: number | null;
  durationMs?: number | null;
  errorMessage?: string | null;
  inputTokens?: number | null;
  outputTokens?: number | null;
  estimatedInputTokens?: number | null;
  estimatedOutputTokens?: number | null;
  cacheCreationInputTokens?: number | null;
  cacheReadInputTokens?: number | null;
  cacheCreationCount?: number | null;
  cacheHitCount?: number | null;
  cacheSource?: string | null;
  contextReuseEligibleTokens?: number | null;
  contextReuseRepeatedTokens?: number | null;
  contextReuseNewTokens?: number | null;
  contextReuseHitCount?: number | null;
  contextReuseSource?: string | null;
  messageInputTokens?: number | null;
  toolDefinitionInputTokens?: number | null;
  toolResultInputTokens?: number | null;
  otherInputTokens?: number | null;
  inputBreakdownSource?: string | null;
  createdAt: string;
}

export interface RequestLogStats {
  total: number;
  successCount: number;
  avgLatencyMs: number | null;
}

export interface ActivityLog {
  id: string;
  action: string;
  targetType: string;
  targetId?: string | null;
  targetName?: string | null;
  detail?: string | null;
  createdAt: string;
}

export interface ActivityUsageChildRow {
  cost: UsageCost;
  usageSource: string;
  providerInstanceId?: string | null;
  sessionId?: string | null;
  conversationId?: string | null;
  turnId: string;
  turnIndex: number;
  turnName: string;
  activityId: string;
  activityType: string;
  activityName: string;
  agentName?: string | null;
  runtimeName?: string | null;
  providerName?: string | null;
  modelName?: string | null;
  requestCount: number;
  successCount: number;
  inputTokens: number;
  outputTokens: number;
  estimatedTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  contextReuseRepeatedTokens: number;
  contextReuseNewTokens?: number;
  messageInputTokens?: number;
  toolDefinitionInputTokens?: number;
  toolResultInputTokens?: number;
  totalTokens: number;
  avgLatencyMs?: number | null;
  firstSeenAt: string;
  lastSeenAt: string;
}

export interface ActivityUsageRow {
  cost: UsageCost;
  sessionId?: string | null;
  conversationId: string;
  conversationName: string;
  activityId: string;
  activityType: string;
  activityName: string;
  agentName?: string | null;
  runtimeName?: string | null;
  providerName?: string | null;
  modelName?: string | null;
  requestCount: number;
  successCount: number;
  inputTokens: number;
  outputTokens: number;
  estimatedTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  contextReuseRepeatedTokens: number;
  contextReuseNewTokens?: number;
  messageInputTokens?: number;
  toolDefinitionInputTokens?: number;
  toolResultInputTokens?: number;
  totalTokens: number;
  avgLatencyMs?: number | null;
  firstSeenAt: string;
  lastSeenAt: string;
  children?: ActivityUsageChildRow[];
}

// ── Usage analytics ──

export type TimeRange = "today" | "7days" | "30days";
export type TimeGranularity = "hourly" | "daily";

export interface UsageFilters {
  timeRange: TimeRange;
  agents: string[];
  providers: string[];
  models: string[];
  runtimes: string[];
  /** JS `getTimezoneOffset()` value (UTC − local in minutes). */
  tzOffsetMinutes?: number;
}

export interface UsageSummary {
  reportedRequests: number;
  estimatedRequests: number;
  totalInputTokens: number;
  totalOutputTokens: number;
  /** Tokens written into the provider-side prompt cache. */
  totalCacheCreationTokens: number;
  /** Tokens served from the provider-side prompt cache. */
  totalCacheReadTokens: number;
  /** Number of requests that created cache entries. */
  totalCacheCreationCount: number;
  /** Number of requests that hit cache entries. */
  totalCacheHitCount: number;
  /** Context-reuse estimate: comparable context tokens observed by Agentacle. */
  totalContextReuseEligibleTokens: number;
  /** Context-reuse estimate: tokens repeated from recent similar requests. */
  totalContextReuseRepeatedTokens: number;
  /** Context-reuse estimate: comparable context tokens not seen recently. */
  totalContextReuseNewTokens: number;
  /** Context-reuse estimate: number of requests with meaningful repetition. */
  totalContextReuseHitCount: number;
  /** Request-structure estimate: ordinary message input tokens. */
  totalMessageInputTokens: number;
  /** Request-structure estimate: tool schema/definition input tokens. */
  totalToolDefinitionInputTokens: number;
  /** Request-structure estimate: tool result input tokens. */
  totalToolResultInputTokens: number;
  /** Request-structure estimate: non-message knobs and uncategorized input. */
  totalOtherInputTokens: number;
  totalRequests: number;
  hasCacheData: boolean;
  hasAnthropicData: boolean;
  hasContextReuseData: boolean;
  hasInputBreakdownData: boolean;
  /** cacheRead / (input + cacheCreation + cacheRead) * 100 */
  cacheHitRate: number;
  /** cacheHitCount / (cacheCreationCount + cacheHitCount) * 100 */
  cacheRequestHitRate: number;
  /** repeated context / comparable context * 100 */
  contextReuseRate: number;
  /** repeated-context requests / total requests * 100 */
  contextReuseRequestHitRate: number;
}

export interface TrendPoint {
  cachePromptTokens: number;
  contextSampleCount: number;
  timestamp: string;
  inputTokens: number;
  outputTokens: number;
  cacheCreationTokens: number;
  cacheReadTokens: number;
  cacheCreationCount: number;
  cacheHitCount: number;
  contextReuseEligibleTokens: number;
  contextReuseRepeatedTokens: number;
  contextReuseNewTokens: number;
  contextReuseHitCount: number;
  requestCount: number;
  /** Input breakdown: ordinary message input tokens. */
  messageInputTokens: number;
  /** Input breakdown: tool schema/definition input tokens. */
  toolDefinitionInputTokens: number;
  /** Input breakdown: tool result input tokens. */
  toolResultInputTokens: number;
  /** Input breakdown: non-message knobs and uncategorized input. */
  otherInputTokens: number;
}

export interface FilterOptions {
  agents: string[];
  providers: string[];
  models: string[];
  runtimes: string[];
}

/** Per-provider usage totals over a filtered window (overview panel). */
export interface ProviderUsageRow {
  providerInstanceId: string;
  providerName: string;
  agentName: string;
  inputTokens: number;
  outputTokens: number;
  totalRequests: number;
}

type RawRequestLog = RequestLog & {
  usageSource?: string | null;
  localCacheEligibleTokens?: number | null;
  localCacheReusedTokens?: number | null;
  localCacheNewTokens?: number | null;
  localCacheHitCount?: number | null;
  localCacheSource?: string | null;
};

type RawUsageSummary = UsageSummary & {
  totalLocalCacheEligibleTokens?: number;
  totalLocalCacheReusedTokens?: number;
  totalLocalCacheNewTokens?: number;
  totalLocalCacheHitCount?: number;
  hasLocalCacheData?: boolean;
  localCacheReuseRate?: number;
  localCacheRequestHitRate?: number;
};

type RawTrendPoint = TrendPoint & {
  localCacheEligibleTokens?: number;
  localCacheReusedTokens?: number;
  localCacheNewTokens?: number;
  localCacheHitCount?: number;
};

function mapRequestLog(log: RawRequestLog): RequestLog {
  const {
    usageSource,
    localCacheEligibleTokens,
    localCacheReusedTokens,
    localCacheNewTokens,
    localCacheHitCount,
    localCacheSource,
    ...rest
  } = log;

  return {
    ...rest,
    usageSource: usageSource ?? "legacy",
    contextReuseEligibleTokens:
      rest.contextReuseEligibleTokens ?? localCacheEligibleTokens,
    contextReuseRepeatedTokens:
      rest.contextReuseRepeatedTokens ?? localCacheReusedTokens,
    contextReuseNewTokens: rest.contextReuseNewTokens ?? localCacheNewTokens,
    contextReuseHitCount: rest.contextReuseHitCount ?? localCacheHitCount,
    contextReuseSource: rest.contextReuseSource ?? localCacheSource,
  };
}

function mapUsageSummary(summary: RawUsageSummary): UsageSummary {
  const {
    totalLocalCacheEligibleTokens,
    totalLocalCacheReusedTokens,
    totalLocalCacheNewTokens,
    totalLocalCacheHitCount,
    hasLocalCacheData,
    localCacheReuseRate,
    localCacheRequestHitRate,
    ...rest
  } = summary;

  return {
    ...rest,
    totalContextReuseEligibleTokens:
      rest.totalContextReuseEligibleTokens ?? totalLocalCacheEligibleTokens ?? 0,
    totalContextReuseRepeatedTokens:
      rest.totalContextReuseRepeatedTokens ?? totalLocalCacheReusedTokens ?? 0,
    totalContextReuseNewTokens:
      rest.totalContextReuseNewTokens ?? totalLocalCacheNewTokens ?? 0,
    totalContextReuseHitCount:
      rest.totalContextReuseHitCount ?? totalLocalCacheHitCount ?? 0,
    totalMessageInputTokens: rest.totalMessageInputTokens ?? 0,
    totalToolDefinitionInputTokens: rest.totalToolDefinitionInputTokens ?? 0,
    totalToolResultInputTokens: rest.totalToolResultInputTokens ?? 0,
    totalOtherInputTokens: rest.totalOtherInputTokens ?? 0,
    hasContextReuseData: rest.hasContextReuseData ?? hasLocalCacheData ?? false,
    hasInputBreakdownData: rest.hasInputBreakdownData ?? false,
    contextReuseRate: rest.contextReuseRate ?? localCacheReuseRate ?? 0,
    contextReuseRequestHitRate:
      rest.contextReuseRequestHitRate ?? localCacheRequestHitRate ?? 0,
  };
}

function mapTrendPoint(point: RawTrendPoint): TrendPoint {
  const {
    localCacheEligibleTokens,
    localCacheReusedTokens,
    localCacheNewTokens,
    localCacheHitCount,
    ...rest
  } = point;

  return {
    ...rest,
    contextReuseEligibleTokens:
      rest.contextReuseEligibleTokens ?? localCacheEligibleTokens ?? 0,
    contextReuseRepeatedTokens:
      rest.contextReuseRepeatedTokens ?? localCacheReusedTokens ?? 0,
    contextReuseNewTokens: rest.contextReuseNewTokens ?? localCacheNewTokens ?? 0,
    contextReuseHitCount:
      rest.contextReuseHitCount ?? localCacheHitCount ?? 0,
  };
}

// ── API ──

/** Whether the bare `claude` command routes through Agentacle. */
export interface TakeoverStatus {
  shimsInstalled: boolean;
  pathConfigured: boolean;
  binDir: string;
  enabled: boolean;
}

export const v2Api = {
  listAgents: () => safeInvoke<V2Agent[]>("list_agents"),

  listProviderTemplates: (agentId: string) =>
    safeInvoke<ProviderTemplate[]>("list_provider_templates", { agentId }),

  listProviderInstances: (agentId: string) =>
    safeInvoke<ProviderInstance[]>("list_provider_instances", { agentId }),

  listAllProviderInstances: () =>
    safeInvoke<ProviderInstance[]>("list_all_provider_instances"),

  openChat: (target: ChatTarget | null, create = false) =>
    safeInvoke<void>("open_chat", { target, create }),
  chatTarget: () => safeInvoke<ChatTarget | {create: true} | null>("chat_target"),
  chatDelete: (target: ChatTarget) => safeInvoke<void>("chat_delete", { target, confirmed: true }),
  chatOpenFolder: (target: ChatTarget, file?: string) => safeInvoke<void>("chat_open_folder", { target, file }),
  chatOpenProject: (target: ChatTarget) => safeInvoke<void>("chat_open_folder", { target, project: true }),
  chatReference: ({agentId, projectId, sessionId}: ChatTarget, href: string, external: boolean) =>
    safeInvoke<string | null>("chat_reference", { target: {agentId, projectId, sessionId}, href, external }),
  chatPickProject: (agentId: string, source?: ChatTarget, temporary = false) =>
    safeInvoke<ChatSession | null>("chat_pick_project", {agentId, source, temporary}),
  chatWorkbuddyNew: ({agentId, projectId, sessionId}: ChatTarget) =>
    safeInvoke<number>("chat_workbuddy_new", { target: {agentId, projectId, sessionId} }),
  chatWorkbuddyMatch: ({agentId, projectId, sessionId}: ChatTarget, since: number, prompt: string) =>
    safeInvoke<ChatTarget | null>("chat_workbuddy_match", { target: {agentId, projectId, sessionId}, since, prompt }),
  chatSessions: (refresh = false) =>
    safeInvoke<ChatSession[]>("chat_sessions", { refresh }),
  chatHistory: (target: ChatTarget) =>
    safeInvoke<ChatHistory>("chat_history", { target }),
  chatSend: (turn: ChatTurn, events: import("@tauri-apps/api/core").Channel<ChatProgress>) =>
    safeInvoke<{ answer: string; prompt: string; sessionId?: string; queued: boolean; routeSaveFailed?: boolean }>("chat_send", { turn, events }),
  chatStop: (runId: string) => safeInvoke<void>("chat_stop", { runId }),
  chatDecide: (runId: string, requestId: string, choice: string, answers: string[], target?: ChatTarget) =>
    safeInvoke<void>("chat_decide", { runId, requestId, choice, answers, target }),
  // A conversation running in a terminal `agt` bridges: read that terminal
  // and type into it.
  chatLiveScreen: (target: ChatTarget) =>
    safeInvoke<SessionScreen>("chat_live_screen", { target }),
  chatLiveInput: (target: ChatTarget, input: SessionInput) =>
    safeInvoke<void>("chat_live_input", { target, input }),
  /** Resolves to the redacted echo of what was typed. */
  chatLiveSend: (turn: Pick<ChatTurn, "target" | "prompt" | "attachments" | "attachmentsConfirmed">) =>
    safeInvoke<string>("chat_live_send", { turn }),

  getUsageByProvider: (filters: UsageFilters) =>
    safeInvoke<ProviderUsageRow[]>("get_usage_by_provider", { filters }),

  getProviderSecretPreview: (providerInstanceId: string) =>
    safeInvoke<SecretPreview>("get_provider_secret_preview", {
      providerInstanceId,
    }),

  createProviderInstance: (input: CreateProviderInstanceInput) =>
    safeInvoke<ProviderInstance>("create_provider_instance", { input }),

  updateProviderInstance: (input: UpdateProviderInstanceInput) =>
    safeInvoke<ProviderInstance>("update_provider_instance", { input }),

  deleteProviderInstance: (id: string) =>
    safeInvoke<void>("delete_provider_instance", { id }),

  listModels: (providerInstanceId: string) =>
    safeInvoke<Model[]>("list_models", { providerInstanceId }),

  addModel: (input: AddModelInput) => safeInvoke<Model>("add_model", { input }),

  deleteModel: (id: string) => safeInvoke<void>("delete_model", { id }),

  discoverModels: (providerInstanceId: string) =>
    safeInvoke<DiscoveredModel[]>("discover_models", { providerInstanceId }),

  /** Stateless probe — discover models before saving (replaces transient hack). */
  probeModels: (input: ProbeModelsInput) =>
    safeInvoke<DiscoveredModel[]>("probe_models", { input }),

  /** Replace the full model set of an instance in one call. */
  setModels: (input: SetModelsInput) =>
    safeInvoke<Model[]>("set_models", { input }),

  revealProviderKey: (providerInstanceId: string) =>
    safeInvoke<string>("reveal_provider_key", { providerInstanceId }),

  applyWorkBuddyModels: (providerInstanceId: string, modelNames: string[], viaGateway: boolean) =>
    safeInvoke<number>("apply_workbuddy_models", { providerInstanceId, modelNames, viaGateway }),

  applyHarnessModels: (providerInstanceId: string, modelNames: string[], baseUrl: string) =>
    safeInvoke<number>("apply_harness_models", { providerInstanceId, modelNames, baseUrl }),

  /** Masked preview of a provider instance's extra request headers. */
  getProviderHeadersPreview: (providerInstanceId: string) =>
    safeInvoke<ProviderHeadersPreview>("get_provider_headers_preview", {
      providerInstanceId,
    }),

  /** Quick toggle of a provider instance's enabled flag. */
  toggleProviderInstance: (id: string, enabled: boolean) =>
    safeInvoke<ProviderInstance>("toggle_provider_instance", { id, enabled }),

  /** Check connectivity to a provider instance. */
  checkProviderHealth: (providerInstanceId: string) =>
    safeInvoke<ProviderHealthCheck>("check_provider_health", {
      providerInstanceId,
    }),

  /** Check which runtimes would be affected by disabling a provider. */
  checkProviderDisableImpact: (providerInstanceId: string) =>
    safeInvoke<Runtime[]>("check_provider_disable_impact", {
      providerInstanceId,
    }),

  listRuntimes: (agentId: string) =>
    safeInvoke<Runtime[]>("list_runtimes", { agentId }),

  createRuntime: (input: CreateRuntimeInput) =>
    safeInvoke<Runtime>("create_runtime", { input }),

  updateRuntime: (input: UpdateRuntimeInput) =>
    safeInvoke<Runtime>("update_runtime", { input }),

  deleteRuntime: (id: string) => safeInvoke<void>("delete_runtime", { id }),

  useRuntime: (runtimeId: string) =>
    safeInvoke<UseRuntimeResult>("use_runtime", { runtimeId }),

  // ── CC Switch import ──
  ccSwitchScan: () => safeInvoke<CcSwitchScan>("cc_switch_scan"),
  ccSwitchImport: (keys: string[]) =>
    safeInvoke<CcSwitchImportResult>("cc_switch_import", { keys }),

  // ── Shared runtime options ──
  runtimeOptions: () => safeInvoke<RuntimeOptions>("runtime_options"),
  setRuntimeOptions: (options: RuntimeOptions) =>
    safeInvoke<RuntimeOptions>("set_runtime_options", { options }),
  chatTraceLogs: (target: ChatTarget) => safeInvoke<RequestLog[]>("chat_trace_logs", { target }),
  listTraceSessions: () => safeInvoke<import("./session-trace").TraceSession[]>("session_trace"),
  sessionTrace: ({agentId, projectId, sessionId}: import("./session-trace").TraceSession) =>
    safeInvoke<import("./session-trace").Trace>("session_trace", {agentId, projectId, sessionId}),
  openSession: ({ agentId, projectId, sessionId, action }: ChatTarget & Pick<WorkbenchSession, "action">) =>
    safeInvoke<boolean>("focus_terminal", { agentId, projectId, sessionId, action }),
  listUsagePrices: () => safeInvoke<PriceBook>("list_usage_prices"),
  setUsagePrice: (price: UsagePrice) => safeInvoke<void>("set_usage_price", { price }),
  projectUsage: (since?: string, until?: string) =>
    safeInvoke<ProjectUsage[]>("project_usage", { since, until }),
  projectPlan: (projectId: string, agentId: string) =>
    safeInvoke<string | null>("project_plan", { projectId, agentId }),
  setProjectPlan: (projectId: string, agentId: string, runtimeId: string | null) =>
    safeInvoke<void>("set_project_plan", { projectId, agentId, runtimeId }),
  projectMute: (projectId: string, agentId: string, muted?: boolean) =>
    safeInvoke<boolean>("project_mute", { projectId, agentId, muted }),

  listRequestLogs: (params: {
    limit?: number;
    offset?: number;
    dateStart?: string;
    dateEnd?: string;
    scope?: RequestScope;
    status?: string;
    tzOffset?: number;
  } = {}) =>
    safeInvoke<RawRequestLog[]>("list_request_logs", {
      limit: params.limit ?? 50,
      offset: params.offset ?? 0,
      dateStart: params.dateStart ?? null,
      dateEnd: params.dateEnd ?? null,
      scope: params.scope,
      status: params.status ?? null,
      tzOffsetMinutes: params.tzOffset ?? null,
    }).then((logs) => logs.map(mapRequestLog)),

  countRequestLogs: (params: {
    dateStart?: string;
    dateEnd?: string;
    scope?: RequestScope;
    status?: string;
    tzOffset?: number;
  } = {}) =>
    safeInvoke<number>("count_request_logs", {
      dateStart: params.dateStart ?? null,
      dateEnd: params.dateEnd ?? null,
      scope: params.scope,
      status: params.status ?? null,
      tzOffsetMinutes: params.tzOffset ?? null,
    }),

  getRequestLogStats: (params: {
    dateStart?: string;
    dateEnd?: string;
    tzOffset?: number;
  } = {}) =>
    safeInvoke<RequestLogStats>("get_request_log_stats", {
      dateStart: params.dateStart ?? null,
      dateEnd: params.dateEnd ?? null,
      tzOffsetMinutes: params.tzOffset ?? null,
    }),

  listActivityUsage: (params: {
    scope?: RequestScope;
    limit?: number;
    offset?: number;
    dateStart?: string;
    dateEnd?: string;
    status?: string;
    tzOffset?: number;
  } = {}) =>
    safeInvoke<ActivityUsageRow[]>("list_activity_usage", {
      limit: params.limit ?? 20,
      offset: params.offset ?? 0,
      scope: params.scope,
      dateStart: params.dateStart ?? null,
      dateEnd: params.dateEnd ?? null,
      status: params.status ?? null,
      tzOffsetMinutes: params.tzOffset ?? null,
    }),

  countActivityUsage: (params: {
    scope?: RequestScope;
    dateStart?: string;
    dateEnd?: string;
    status?: string;
    tzOffset?: number;
  } = {}) =>
    safeInvoke<number>("count_activity_usage", {
      scope: params.scope,
      dateStart: params.dateStart ?? null,
      dateEnd: params.dateEnd ?? null,
      status: params.status ?? null,
      tzOffsetMinutes: params.tzOffset ?? null,
    }),

  listActivityLogs: (params: {
    limit?: number;
    offset?: number;
  } = {}) =>
    safeInvoke<ActivityLog[]>("list_activity_logs", {
      limit: params.limit ?? 20,
      offset: params.offset ?? 0,
    }),

  countActivityLogs: () =>
    safeInvoke<number>("count_activity_logs"),

  // ── Claude takeover ──
  takeoverStatus: () => safeInvoke<TakeoverStatus>("takeover_status"),
  ensureClaudeTakeover: () =>
    safeInvoke<TakeoverStatus>("ensure_claude_takeover"),
  removeClaudeTakeover: () =>
    safeInvoke<TakeoverStatus>("remove_claude_takeover"),

  // ── Gateway status ──
  getGatewayStatus: () => safeInvoke<GatewayStatus>("gateway_status"),
  restartGateway: () => safeInvoke<GatewayStatus>("restart_gateway"),

  claudeDesktopProfile: (action: "status" | "apply" | "restore") =>
    safeInvoke<{
      address: string | null;
      models: string[];
      supported: boolean;
      applied: boolean;
      restartRequired: boolean;
      managedPolicy: boolean;
    }>("claude_desktop_profile", { action }),

  getClaudePluginCompatStatus: () =>
    safeInvoke<ClaudePluginCompatStatus>("claude_plugin_compat_status"),
  setClaudePluginCompat: (enabled: boolean) =>
    safeInvoke<ClaudePluginCompatStatus>("set_claude_plugin_compat", {
      enabled,
    }),

  getCodexPluginCompatStatus: () =>
    safeInvoke<CodexPluginCompatStatus>("codex_plugin_compat_status"),
  setCodexPluginCompat: (enabled: boolean) =>
    safeInvoke<CodexPluginCompatStatus>("set_codex_plugin_compat", {
      enabled,
    }),

  getGeminiPluginCompatStatus: () =>
    safeInvoke<GeminiPluginCompatStatus>("gemini_plugin_compat_status"),
  setGeminiPluginCompat: (enabled: boolean) =>
    safeInvoke<GeminiPluginCompatStatus>("set_gemini_plugin_compat", {
      enabled,
    }),

  // ── Usage analytics ──
  getFilterOptions: () => safeInvoke<FilterOptions>("get_filter_options"),
  getUsageSummary: (filters: UsageFilters) =>
    safeInvoke<RawUsageSummary>("get_usage_summary", { filters }).then(
      mapUsageSummary
    ),
  getUsageTrend: (filters: UsageFilters, granularity: TimeGranularity) =>
    safeInvoke<RawTrendPoint[]>("get_usage_trend", { filters, granularity }).then(
      (points) => points.map(mapTrendPoint)
    ),

  // ── App preferences ──
  getCloseBehavior: () =>
    safeInvoke<AppPreferences>("get_close_behavior"),
  setCloseBehavior: (closeToTray: boolean) =>
    safeInvoke<void>("set_close_behavior", { prefs: { closeToTray } }),
  getWidgetPreferences: () =>
    safeInvoke<WidgetPreferences>("get_widget_preferences"),
  setWidgetPreferences: (preferences: WidgetPreferences) =>
    safeInvoke<void>("set_widget_preferences", { preferences }),
  getAgentLaunchMode: (agentId: string) =>
    safeInvoke<AgentLaunchMode>("get_agent_launch_mode", { agentId }),
  setAgentLaunchMode: (agentId: string, mode: AgentLaunchMode) =>
    safeInvoke<AgentLaunchMode>("set_agent_launch_mode", { agentId, mode }),
  getMonitorSnapshot: () => safeInvoke<MonitorSnapshot>("monitor_snapshot"),
  syncMonitorWidget: () => safeInvoke<void>("sync_monitor_widget"),
  previewMonitorSound: (kind: MonitorSoundKind, volume: number) =>
    safeInvoke<void>("preview_monitor_sound", { kind, volume }),
  showAgentacle: () => safeInvoke<void>("show_agentacle"),

  // ── Locale ──
  setLocale: (locale: string) => safeInvoke<void>("set_locale", { locale }),
  getLocale: () => safeInvoke<string | null>("get_locale"),

  // ── System tray ──
  rebuildTrayMenu: () => safeInvoke<void>("rebuild_tray_menu"),
  updateTrayTooltip: () => safeInvoke<void>("update_tray_tooltip"),

  // ── Monitor Protocol Endpoints (MSEP) ──
  listMonitorEndpoints: () =>
    safeInvoke<MonitorEndpoint[]>("list_monitor_endpoints"),
  addMonitorEndpoint: (input: AddMonitorEndpointInput) =>
    safeInvoke<MonitorEndpoint>("add_monitor_endpoint", { input }),
  updateMonitorEndpoint: (input: UpdateMonitorEndpointInput) =>
    safeInvoke<MonitorEndpoint>("update_monitor_endpoint", { input }),
  removeMonitorEndpoint: (id: string) =>
    safeInvoke<void>("remove_monitor_endpoint", { id }),
  testMonitorEndpoint: (endpointUrl: string, authToken?: string | null) =>
    safeInvoke<MonitorConnectionTestResult>("test_monitor_endpoint", {
      input: { endpointUrl, authToken },
    }),
  updateMonitorCategory: (input: {
    agentId: string;
    categoryName?: string;
    iconB64?: string | null;
  }) => safeInvoke<number>("update_monitor_category", { input }),

};

export interface AppPreferences {
  closeToTray: boolean;
  locale?: string | null;
  monitorWidget?: WidgetPreferences;
  agentLaunchModes?: Record<string, AgentLaunchMode>;
}

export type WidgetMode = "standard" | "strip";

export interface WidgetPreferences {
  projectHooks: boolean;
  enabled: boolean;
  soundEnabled: boolean;
  soundVolume: number;
  soundRunning: boolean;
  soundWaiting: boolean;
  soundCompleted: boolean;
  soundError: boolean;
  soundCancelled: boolean;
  alwaysOnTop: boolean;
  autoSnap: boolean;
  mode: WidgetMode;
  standardHeight: number;
  position?: { x: number; y: number } | null;
  workbuddyOverlay: boolean;
}

export type MonitorSoundKind = "running" | "waiting" | "completed" | "error" | "cancelled";

export type MonitorHealth = "blue" | "green" | "amber" | "red" | "gray";
export type MonitorAttention = "completed" | "error" | "cancelled";

export interface MonitorAgentGroup {
  agentId: string;
  name: string;
  categoryName: string;
  categoryIconB64?: string | null;
  health: MonitorHealth;
  phase: string;
  projects: MonitorProjectStatus[];
  hiddenProjectCount: number;
  totalTokens: number;
  attention?: MonitorAttention | null;
  attentionElapsedMs: number;
}

export interface MonitorProjectStatus {
  projectId: string;
  name: string;
  path?: string | null;
  health: MonitorHealth;
  phase: string;
  statusCode?: number | null;
  totalTokens: number;
  lastActivityAt: string;
  activityAgeSeconds: number;
  sessionCount: number;
  attention?: MonitorAttention | null;
  attentionElapsedMs: number;
}

export interface MonitorSummary {
  blue: number;
  green: number;
  amber: number;
  red: number;
  gray: number;
  totalTokens: number;
}

export type ChatTarget = Pick<WorkbenchSession, "agentId" | "projectId" | "sessionId">;
export interface ChatSession extends ChatTarget {
  traceProjectId?: string | null;
  claudeDesktop?: "linked" | "missing";
  title?: string | null;
  projectName: string;
  lastActivityAt: string;
  outcome?: "completed" | "failed" | null;
  /** Set while a terminal `agt` bridges is running this conversation. */
  terminalId?: string | null;
  /** The row is that terminal itself: no conversation is tied to it yet. */
  terminal?: boolean;
}
export interface ChatActivity {
  kind: "command" | "read" | "edit" | "search" | "tool" | "change";
  labels?: string[];
  change?: { file: string; added: number; removed: number; diff: string };
}
export interface ChatMessage {
  images?: (string | null)[];
  role: "user" | "assistant";
  activities?: ChatActivity[];
  content: string;
  at?: number;
  progress?: boolean;
  thinking?: string;
  widget?: {
    viewBox: [number, number, number, number];
    shapes: Array<{ x: number; y: number; tone: string } & (
      | { kind: "rect"; width: number; height: number; rx: number }
      | { kind: "text"; line: number; heading: boolean; middle: boolean; centered: boolean }
    )>;
  };
}
export interface ChatPlan {
  id: string;
  name: string;
  providerId: string;
  provider: string;
  isDefault: boolean;
  automatic?: boolean;
  primaryModel?: string | null;
  models: { id: string; name: string; code: string }[];
}
export interface ChatHistory {
  completedAt?: string;
  route?: { runtimeId: string; providerId: string; modelId?: string | null };
  failure?: string;
  thinking?: boolean;
  plans?: ChatPlan[];
  workbuddyLogin?: boolean;
  codexQuestion?: boolean;
  codexQuestions?: CodexQuestion[];
  workbuddyModels?: string[];
  workbuddyModel?: string;
  messages: ChatMessage[];
  partial: boolean;
  cwd: string;
  reason: string | null;
  fresh: boolean;
  /** Messages can be typed into the terminal the conversation runs in. */
  live: boolean;
  /** Only the terminal is known; there is no history. */
  terminal: boolean;
}
export interface CodexQuestion { id: string; title: string; options: string[] }
export interface DecisionCard {
  id: string;
  kind: "command" | "files" | "question" | "tool";
  detail: string;
  reason: string;
  choices: ("accept" | "decline" | "cancel" | "answer" | "skip")[];
  questions: { title: string; options: [string, string][]; other: boolean }[];
}
export interface ChatProgress { sessionId?: string; answer: string; tool: boolean; prompt?: string; cards?: DecisionCard[]; activity?: string; changes?: ChatActivity[] }
export interface ChatAttachment {
  name: string;
  kind: "text" | "image";
  data: string;
}
export interface ChatTurn {
  afterCompletion?: string;
  runtimeId?: string;
  providerId?: string;
  modelId?: string;
  workbuddyModel?: string;
  queueConfirmed?: boolean;
  attachments?: ChatAttachment[];
  attachmentsConfirmed?: boolean;
  target: ChatTarget;
  runId: string;
  prompt: string;
  trustedCwd?: string;
  fresh: boolean;
}

export interface WorkbenchSession {
  traceProjectId?: string;
  title?: string | null;
  agentId: string;
  projectId: string;
  sessionId: string;
  health: MonitorHealth;
  phase: string;
  lastActivityAt: string;
  activityAgeSeconds: number;
  action: "openThread" | "terminal" | "resume" | "unavailable";
}

export interface MonitorSnapshot {
  sessions?: WorkbenchSession[];
  gatewayRunning: boolean;
  agents: MonitorAgentGroup[];
  summary: MonitorSummary;
  checkedAt: string;
}

// ── Monitor Protocol Endpoints (MSEP) ──

export type MonitorMode = "pull" | "push" | "hybrid";

export interface MonitorEndpoint {
  id: string;
  agentId: string;
  name: string;
  categoryName?: string | null;
  endpointUrl: string;
  mode: MonitorMode;
  pollIntervalSecs: number;
  authToken?: string | null;
  iconB64?: string | null;
  enabled: boolean;
}

export interface AddMonitorEndpointInput {
  agentId: string;
  name: string;
  endpointUrl: string;
  mode?: MonitorMode;
  pollIntervalSecs?: number;
  authToken?: string | null;
  iconB64?: string | null;
  categoryName?: string | null;
}

export interface UpdateMonitorEndpointInput {
  id: string;
  agentId?: string;
  name?: string;
  endpointUrl?: string;
  mode?: MonitorMode;
  pollIntervalSecs?: number;
  authToken?: string;
  iconB64?: string | null;
  enabled?: boolean;
}

export interface MonitorConnectionTestResult {
  ok: boolean;
  health?: string | null;
  phase?: string | null;
  error?: string | null;
  latencyMs: number;
}

// ── Terminal bridge ──

export type SessionKey =
  | "enter"
  | "escape"
  | "tab"
  | "shift-tab"
  | "up"
  | "down"
  | "left"
  | "right"
  | "backspace"
  | "ctrl-c";

/** Applied in order: `text` (pasted as a message), `keystrokes` (typed one
 *  key at a time, for menu choices), `keys`, then Enter when `submit`. */
export interface SessionInput {
  text?: string;
  keystrokes?: string;
  keys?: SessionKey[];
  submit?: boolean;
}

/** What the session's terminal currently shows, as plain text. */
export interface SessionScreen {
  rows: number;
  cols: number;
  lines: string[];
  cursorRow: number;
  cursorCol: number;
  /** Increases whenever the terminal output changed. */
  revision: number;
}

export interface Guardrails {
  dailyTokenBudget: number | null;
  projectDailyTokenBudget: number | null;
  loopGuard: boolean;
  loopThreshold: number | null;
}

/** Options shared with `agt`; they apply to sessions started afterwards
 *  (guardrail limits also apply to sessions already running). */
export interface RuntimeOptions {
  sessionBridge: boolean;
  recordPromptText: boolean;
  guardrails: Guardrails;
}

// ── CC Switch import ──

export interface CcSwitchCandidate {
  key: string;
  agentId: string;
  name: string;
  baseUrl: string;
  models: string[];
  isCurrent: boolean;
  alreadyImported: boolean;
}

export interface CcSwitchScan {
  installed: boolean;
  /** The file CC Switch's providers were read from. */
  source: string | null;
  /** Every place that was looked in. */
  searched: string[];
  candidates: CcSwitchCandidate[];
  /** Providers CC Switch has that cannot be imported. */
  skipped: number;
}

export interface CcSwitchImportResult {
  imported: number;
  alreadyPresent: number;
}
