import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import {
  ArrowLeft,
  Check,
  ExternalLink,
  Eye,
  EyeOff,
  Info,
  KeyRound,
  Loader2,
  Plus,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { SheetTitle } from "@/components/ui/sheet";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import { cn } from "@/lib/utils";
import { ProviderMark } from "@/components/providers/provider-icon";
import { ConfirmDialog } from "@/components/common/confirm-dialog";
import {
  v2Api,
  type ProviderInstance,
  type ProviderTemplate,
  type V2Agent,
} from "@/lib/v2-api";
import {
  useCreateProviderInstanceMutation,
  useModelsQuery,
  useSetModelsMutation,
  useUpdateProviderInstanceMutation,
} from "@/lib/query/v2-hooks";
import { open as openUrl } from "@tauri-apps/plugin-shell";

import { navigate } from "@/lib/workbench";
import { toast as planToast } from "sonner";

interface AddProviderSheetProps {
  agent: V2Agent;
  agents: V2Agent[];
  preferredAgent?: string;
  templates: ProviderTemplate[];
  editingInstance?: ProviderInstance | null;
  onClose: () => void;
  onSaved: () => void;
}

interface ModelDraft {
  /** Stable React key (not the persisted model id). */
  id: string;
  /** The persisted model id from the database (only set in edit mode). */
  persistedModelId?: string;
  displayName: string;
  modelName: string;
  selected: boolean;
}

interface HeaderDraft {
  id: string;
  name: string;
  value: string;
}

/**
 * Schema-driven provider configuration flow. What fields appear is driven by
 * the `agent` (protocol / env-var names) and the selected `template` (auth,
 * preset models) — not a hardcoded field list. Custom mode
 * (no template or a `custom-proxy` template) makes protocol/auth editable and
 * covers agents that have no seeded templates (codex/gemini/cursor today).
 *
 * Flow: pick template → fill key → select/add models → save.
 */
export function AddProviderSheet({
  agent,
  agents,
  preferredAgent,
  templates,
  editingInstance,
  onClose,
  onSaved,
}: AddProviderSheetProps) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const createInstance = useCreateProviderInstanceMutation();
  const updateInstance = useUpdateProviderInstanceMutation();
  const setModelsMutation = useSetModelsMutation();
  const isEditing = !!editingInstance;
  const [assigned, setAssigned] = useState(() => editingInstance?.agentIds ?? (preferredAgent ? [preferredAgent] : []));
  const assignmentChanged = assigned.length !== editingInstance?.agentIds.length ||
    assigned.some(id => !editingInstance?.agentIds.includes(id));
  const isWorkBuddy = assigned.includes("workbuddy");
  const isHarness = assigned.includes("deepseek-harness");
  const usesModelList = isWorkBuddy || isHarness;

  // The custom fallback is appended when the agent has no templates of its own
  // (or none marked custom-proxy), so `selectedTemplate` always resolves.
  const customTemplate = useMemo(() => buildCustomTemplate(agent), [agent]);
  const augmentedTemplates = useMemo(() => {
    return [...templates.filter(tpl => tpl.defaultBaseUrl || tpl.id === editingInstance?.templateId), customTemplate];
  }, [templates, customTemplate, editingInstance?.templateId]);

  const [templateId, setTemplateId] = useState<string>(
    editingInstance
      ? editingInstance.templateId ?? customTemplate.id
      : augmentedTemplates[0]?.id ?? ""
  );
  const [templateSearch, setTemplateSearch] = useState("");
  const [name, setName] = useState(editingInstance?.name ?? "");
  const [remark, setRemark] = useState(editingInstance?.remark ?? "");
  const [baseUrl, setBaseUrl] = useState(editingInstance?.baseUrl ?? "");
  // Protocol / auth are template-driven but editable in custom mode.
  const [protocolType, setProtocolType] = useState(
    editingInstance?.protocolType ?? agent.protocolType
  );
  const [authType] = useState(editingInstance?.authType ?? "api-key");
  const [authHeader, setAuthHeader] = useState(
    editingInstance?.authHeader ?? defaultAuthHeader(agent.protocolType)
  );

  const [apiKey, setApiKey] = useState("");
  const [apiKeyEditing, setApiKeyEditing] = useState(false);
  const [keyPreview, setKeyPreview] = useState<string | null>(null);
  const [keyPreviewLoading, setKeyPreviewLoading] = useState(false);
  const [showApiKey, setShowApiKey] = useState(false);
  const [revealing, setRevealing] = useState(false);
  const revealed = useRef<HTMLInputElement>(null);
  const revealId = useRef(0);

  function hideKey() {
    revealId.current += 1;
    if (revealed.current) revealed.current.value = "";
    setShowApiKey(false);
    setRevealing(false);
  }

  async function toggleKey() {
    if (showApiKey || revealing) return hideKey();
    if (!editingInstance || apiKeyEditing) return setShowApiKey(true);
    const id = ++revealId.current;
    setRevealing(true);
    try {
      const value = await v2Api.revealProviderKey(editingInstance.id);
      if (id !== revealId.current || !revealed.current) return;
      // Keep the saved value out of React state and the editable key field.
      revealed.current.value = value;
      setShowApiKey(true);
    } catch {
      if (id === revealId.current) planToast.error(t("providerForm.keyFailed"));
    } finally {
      if (id === revealId.current) setRevealing(false);
    }
  }

  useEffect(() => {
    hideKey();
    window.addEventListener("blur", hideKey);
    return () => {
      revealId.current += 1;
      window.removeEventListener("blur", hideKey);
    };
  }, [editingInstance?.id, apiKeyEditing, templateId]);

  useEffect(() => {
    if (!showApiKey) return;
    const timeout = window.setTimeout(hideKey, 30000);
    return () => window.clearTimeout(timeout);
  }, [showApiKey]);

  const [models, setModels] = useState<ModelDraft[]>([]);
  const [modelsSeeded, setModelsSeeded] = useState(false);
  const [discovering, setDiscovering] = useState(false);
  const discoveryId = useRef(0);

  const [headers, setHeaders] = useState<HeaderDraft[]>([]);

  // Responses API support — user-selectable for OpenAI-compatible agents (Codex/Cursor/Gemini).
  // "auto" is the explicit default; "native" forwards, "chat-completions" translates.
  const [responsesApi, setResponsesApi] = useState<"auto" | "native" | "chat-completions">(
    (editingInstance?.responsesApi as "auto" | "native" | "chat-completions") ?? "auto"
  );

  const [error, setError] = useState<string | null>(null);
  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});
  const [pendingTemplate, setPendingTemplate] = useState<ProviderTemplate | null>(null);
  const touchedRef = useRef(false);

  const selectedTemplate = useMemo(
    () => augmentedTemplates.find((tpl) => tpl.id === templateId) ?? null,
    [augmentedTemplates, templateId]
  );
  const isCustomMode = !selectedTemplate || selectedTemplate.providerType === "custom-proxy";

  const filteredTemplates = useMemo(() => {
    const q = templateSearch.trim().toLowerCase();
    // Sort by explicit priority so related providers stay adjacent
    // (e.g. 百炼 + Bailian For Coding, MiniMax + MiniMax en).
    const sorted = [...augmentedTemplates].sort((a, b) => {
      const order = [
        "deepseek-harness-deepseek",
        // Claude templates
        "claude-anthropic",
        "claude-openrouter",
        "claude-deepseek",
        "claude-bailian",
        "claude-bailian-coding",
        "claude-kimi",
        "claude-kimi-coding",
        "claude-minimax",
        "claude-minimax-en",
        "claude-siliconflow",
        "claude-siliconflow-en",
        "claude-volcengine",
        // Codex templates
        "codex-deepseek",
        "codex-bailian",
        "codex-kimi",
        "codex-kimi-coding",
        "codex-minimax",
        "codex-siliconflow",
        "codex-volcengine",
      ];
      const ai = order.indexOf(a.id);
      const bi = order.indexOf(b.id);
      // Known templates first (by priority), unknown/custom at the end.
      if (ai !== -1 && bi !== -1) return ai - bi;
      if (ai !== -1) return -1;
      if (bi !== -1) return 1;
      return a.name.localeCompare(b.name);
    });
    if (!q) return sorted;
    return sorted.filter(
      (tpl) =>
        tpl.name.toLowerCase().includes(q) ||
        tpl.defaultBaseUrl.toLowerCase().includes(q)
    );
  }, [augmentedTemplates, templateSearch]);

  // One-time init per editingInstance / agent.
  useEffect(() => {
    if (isEditing) {
      if (!editingInstance) return;
      setTemplateId(editingInstance.templateId ?? customTemplate.id);
      setName(editingInstance.name);
      setRemark(editingInstance.remark ?? "");
      setBaseUrl(editingInstance.baseUrl);
      setProtocolType(editingInstance.protocolType);
      setAuthHeader(editingInstance.authHeader);
      setResponsesApi(
        (editingInstance.responsesApi as "auto" | "native" | "chat-completions") ?? "auto"
      );
      setApiKey("");
      setApiKeyEditing(false);
      setKeyPreview(null);
      setModels([]);
      setModelsSeeded(false);
      setHeaders([]);
      setKeyPreviewLoading(true);
      v2Api
        .getProviderSecretPreview(editingInstance.id)
        .then((result) => setKeyPreview(result.hasSecret ? result.preview ?? null : null))
        .catch(() => setKeyPreview(null))
        .finally(() => setKeyPreviewLoading(false));
      // Load existing header names into editor (values are hidden for security)
      v2Api
        .getProviderHeadersPreview(editingInstance.id)
        .then((result) => {
          if (result.hasHeaders && result.headers) {
            setHeaders(
              Object.keys(result.headers).map((name) => ({
                id: crypto.randomUUID(),
                name,
                value: "",
              }))
            );
          }
        })
        .catch(() => {});
    } else {
      // New instance: apply the initial template's defaults.
      const initial =
        augmentedTemplates.find((tpl) => tpl.id === templateId) ?? augmentedTemplates[0];
      if (initial) applyTemplateDefaults(initial);
    }
    touchedRef.current = false;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [editingInstance, agent.id]);

  // Seed the model draft from the persisted list in edit mode (once).
  const modelsQuery = useModelsQuery(isEditing ? editingInstance?.id : undefined);
  useEffect(() => {
    setDiscovering(false);
    return () => { discoveryId.current += 1; };
  }, [editingInstance?.id, templateId, baseUrl, authHeader, apiKey, apiKeyEditing, headers]);

  async function discoverModels() {
    if (discovering || saving) return;
    const errors = validate({ skipKey: true, requireKey: false });
    if (errors.baseUrl) {
      setFieldErrors({ baseUrl: errors.baseUrl });
      return;
    }
    const saved = editingInstance && !apiKeyEditing;
    if (saved && (baseUrl.trim() !== editingInstance.baseUrl ||
        authHeader.trim() !== editingInstance.authHeader || headers.some(h => h.value))) {
      setError(t("providerForm.changed"));
      return;
    }
    if (!saved && !apiKey.trim()) {
      setFieldErrors({ apiKey: t("v2DiscoverNeedsKey") });
      return;
    }
    const request = ++discoveryId.current;
    setDiscovering(true);
    setError(null);
    setFieldErrors({});
    try {
      const found = saved
        ? await v2Api.discoverModels(editingInstance.id)
        : await v2Api.probeModels({
            baseUrl: baseUrl.trim(), apiKey: apiKey.trim(), authHeader: authHeader.trim(),
            modelDiscoveryPath: selectedTemplate?.modelDiscoveryPath,
            extraHeaders: authoredHeaderMap(),
          });
      if (request !== discoveryId.current) return;
      if (!found.length) {
        setError(t("v2DiscoverEmpty"));
        return;
      }
      const drafts = found.map(m => ({ ...m, id: crypto.randomUUID(), selected: true }));
      setModels(previous => {
        const existing = new Set(previous.map(m => m.modelName.trim()));
        return [...previous, ...drafts.filter(m => !existing.has(m.modelName))];
      });
      planToast.success(t("v2DiscoverFound", { count: found.length }));
    } catch {
      if (request === discoveryId.current) setError(t("providerForm.failed"));
    } finally {
      if (request === discoveryId.current) setDiscovering(false);
    }
  }
  useEffect(() => {
    if (!isEditing || modelsSeeded) return;
    const data = modelsQuery.data;
    // Wait for fresh data — after a save invalidates the cache the query may
    // return stale data while refetching; seeding from stale data and then
    // ignoring the refetch result (modelsSeeded already true) is the root
    // cause of deleted models reappearing on the next edit.
    if (!data || modelsQuery.isFetching) return;
    setModels(
      data.map((m) => ({
        id: crypto.randomUUID(),
        persistedModelId: m.id,
        displayName: m.displayName,
        modelName: m.modelName,
        selected: m.enabled,
      }))
    );
    setModelsSeeded(true);
  }, [isEditing, modelsSeeded, modelsQuery.data, modelsQuery.isFetching]);

  const saving =
    createInstance.isPending ||
    updateInstance.isPending ||
    setModelsMutation.isPending;

  function applyTemplateDefaults(tpl: ProviderTemplate) {
    // Switching templates re-bases the identity fields on the new template —
    // name must follow the selection (the user can still edit it afterwards).
    setName(tpl.name);
    setRemark("");
    setBaseUrl(tpl.defaultBaseUrl);
    setProtocolType(tpl.protocolType);
    setAuthHeader(tpl.authHeader);
    setResponsesApi(
      (tpl.responsesApi as "auto" | "native" | "chat-completions") ?? "auto"
    );
    setModels(
      (tpl.presetModels ?? []).map((m) => ({
        id: crypto.randomUUID(),
        displayName: m.displayName,
        modelName: m.modelName,
        selected: true,
      }))
    );
    setFieldErrors({});
    setError(null);
  }

  function selectTemplate(tpl: ProviderTemplate) {
    if (tpl.id === templateId) return;
    // In edit mode we only re-pin the template (instance values stay). In create
    // mode, confirm before overwriting user input.
    if (!isEditing && touchedRef.current) {
      setPendingTemplate(tpl);
      return;
    }
    setTemplateId(tpl.id);
    if (!isEditing) applyTemplateDefaults(tpl);
  }

  function toggleModel(id: string) {
    setModels((prev) =>
      prev.map((m) => (m.id === id ? { ...m, selected: !m.selected } : m))
    );
    touch();
  }

  function addManualModel() {
    setModels((prev) => [
      ...prev,
      { id: crypto.randomUUID(), displayName: "", modelName: "", selected: true },
    ]);
    touch();
  }

  function updateModel(id: string, patch: Partial<ModelDraft>) {
    setModels((prev) => prev.map((m) => (m.id === id ? { ...m, ...patch } : m)));
    touch();
  }

  function removeModel(id: string) {
    setModels((prev) => prev.filter((m) => m.id !== id));
    touch();
  }

  function addHeader() {
    setHeaders((prev) => [...prev, { id: crypto.randomUUID(), name: "", value: "" }]);
    touch();
  }

  function updateHeader(id: string, patch: Partial<HeaderDraft>) {
    setHeaders((prev) => prev.map((h) => (h.id === id ? { ...h, ...patch } : h)));
    touch();
  }

  function removeHeader(id: string) {
    setHeaders((prev) => prev.filter((h) => h.id !== id));
    touch();
  }

  function touch() {
    touchedRef.current = true;
  }

  function authoredHeaderMap(): Record<string, string> {
    const map: Record<string, string> = {};
    for (const h of headers) {
      const n = h.name.trim();
      if (!n) continue;
      map[n] = h.value;
    }
    return map;
  }

  /** Validate visible fields. Returns a map of field → message (empty = ok). */
  function validate(opts: { skipKey: boolean; requireKey: boolean }): Record<string, string> {
    const errors: Record<string, string> = {};
    if (!name.trim()) errors.name = t("v2ProviderNameRequired");
    if (!baseUrl.trim()) {
      errors.baseUrl = t("v2BaseUrlRequired");
    } else {
      try {
        const u = new URL(baseUrl.trim());
        if ((u.protocol !== "https:" && u.protocol !== "http:") ||
            (isHarness && (u.username || u.password || u.search || u.hash))) {
          errors.baseUrl = t("v2UrlInvalid");
        }
      } catch {
        errors.baseUrl = t("v2UrlInvalid");
      }
    }
    if (!opts.skipKey && !isEditing && opts.requireKey && !apiKey.trim()) {
      errors.apiKey = t("v2ApiKeyRequired");
    }
    return errors;
  }

  async function handleSave() {
    if (!selectedTemplate) return;
    if (!assigned.length) {
      setError(t("providerLibrary.selectAgent"));
      return;
    }
    if (isWorkBuddy && protocolType !== "openai-compatible") {
      setError(t("providerLibrary.workbuddyProtocol"));
      return;
    }
    const errors = validate({ skipKey: !usesModelList, requireKey: !isEditing });
    setFieldErrors(errors);
    if (Object.keys(errors).length) return;

    const chosen = models
      .filter((m) => m.selected && m.modelName.trim().length > 0)
      .map((m) => ({
        displayName: m.displayName.trim() || m.modelName.trim(),
        modelName: m.modelName.trim(),
      }));

    if (usesModelList && (!chosen.length || new Set(chosen.map(m => m.modelName)).size !== chosen.length)) {
      setError(t("workbuddy.modelsRequired"));
      return;
    }

    // Headers: send the authored map only when non-empty (avoids clearing
    // existing headers when the user opens edit without adding anything).
    const headerMap = authoredHeaderMap();
    const extraHeaders: Record<string, string> | null =
      Object.keys(headerMap).length ? headerMap : null;

    try {
      if (isEditing && editingInstance) {
        await updateInstance.mutateAsync({
          id: editingInstance.id,
          agentIds: assignmentChanged ? assigned : undefined,
          name: name.trim(),
          remark: remark.trim() || null,
          baseUrl: baseUrl.trim(),
          protocolType,
          authType,
          authHeader,
          apiKey: apiKeyEditing ? apiKey.trim() || null : null,
          extraHeaders,
          responsesApi,
        });
        await setModelsMutation.mutateAsync({
          providerInstanceId: editingInstance.id,
          models: chosen,
        });
      } else {
        const instance = await createInstance.mutateAsync({
          agentId: assigned.includes(agent.id) ? agent.id : assigned[0],
          agentIds: assigned,
          templateId: selectedTemplate.id === customTemplate.id ? null : selectedTemplate.id,
          name: name.trim(),
          remark: remark.trim() || null,
          baseUrl: baseUrl.trim(),
          protocolType,
          authType,
          authHeader,
          apiKey: apiKey.trim() || null,
          extraHeaders,
          responsesApi,
        });
        if (chosen.length) {
          await setModelsMutation.mutateAsync({
            providerInstanceId: instance.id,
            models: chosen,
          });
          if (!usesModelList && assigned.length === 1) planToast.success(t("wb.saved"), { duration: 12000, action: {
            label: t("wb.create"),
            onClick: () => navigate({page:"runtimes",scope:{agentId:assigned[0],providerInstanceId:instance.id},createPlan:true}),
          }});
        }
      }
      if (isWorkBuddy) planToast.success(t("workbuddy.saved"));
      if (isHarness) planToast.success(t("harness.saved"));
      onSaved();
    } catch (err) {
      const message = err instanceof Error ? err.message : String(err);
      setError(message.includes("providerAgentInUse") ? t("providerLibrary.agentInUse") : message);
    }
  }

  return (
    <div className="flex h-full flex-col animate-fade-in">
      {/* Header: back button + title */}
      <div className="shrink-0 flex items-center gap-3 border-b px-5 py-3">
        <Button
          type="button"
          variant="outline"
          size="icon"
          onClick={onClose}
          disabled={saving}
          aria-label={t("back")}
        >
          <ArrowLeft className="h-4 w-4" />
        </Button>
        <div>
          <div className="flex items-center gap-2">
            <SheetTitle>
              {isEditing ? t("v2EditProvider") : t("v2AddProvider")}
            </SheetTitle>
          </div>
        </div>
      </div>

      {/* Scrollable body */}
      <div className="flex-1 overflow-y-auto px-5 py-4 space-y-4">{/* Template marketplace — schema selection (hidden when editing). */}
      {!isEditing && (
        <div className="rounded-lg border bg-card p-4">
          <div className="mb-4 flex items-center justify-between gap-4">
            <div className="flex items-center gap-2">
              <h3 className="text-sm font-semibold">{t("v2SelectTemplate")}</h3>
            </div>
            <div className="relative w-64">
              <Search className="absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground" />
              <Input
                value={templateSearch}
                onChange={(e) => setTemplateSearch(e.target.value)}
                placeholder={t("v2SearchTemplates")}
                className="h-9 pl-9"
              />
            </div>
          </div>

          <div className="grid grid-cols-3 gap-1.5 md:grid-cols-4 xl:grid-cols-5">
            {filteredTemplates.map((tpl) => {
              // Only the client-synthesized fallback (no bundled template)
              // gets the localized "自定义" label + dashed affordance. Real
              // custom-proxy presets (DeepSeek / 硅基流动 / 火山方舟 / the
              // bundled 自定义) carry their own name and must keep it —
              // otherwise every custom-proxy button reads "自定义".
              const isCustomFallback = tpl.id === customTemplate.id;
              return (
                <button
                  key={tpl.id}
                  type="button"
                  onClick={() => selectTemplate(tpl)}
                  className={cn(
                    "flex h-9 min-w-0 items-center gap-1.5 rounded-lg border px-2.5 text-left text-xs font-medium transition-colors",
                    tpl.id === templateId
                      ? "border-primary bg-primary text-primary-foreground shadow-sm"
                      : "border-transparent bg-muted/70 text-muted-foreground hover:bg-muted hover:text-foreground",
                    isCustomFallback && tpl.id !== templateId && "border-dashed"
                  )}
                >
                  <ProviderMark logo={tpl.logo} className="h-3.5 w-3.5 shrink-0" />
                  <span className="truncate">
                    {isCustomFallback ? t("v2Custom") : tpl.name}
                  </span>
                </button>
              );
            })}
          </div>
          {filteredTemplates.length === 0 && (
            <p className="py-6 text-center text-sm text-muted-foreground">
              {t("v2NoTemplates")}
            </p>
          )}
        </div>
      )}

      {selectedTemplate && (
        <div className="space-y-5">
          <fieldset className="rounded-lg border bg-card p-4">
            <div className="mb-3">
              <h3 className="text-sm font-semibold" id="provider-agents-label">{t("providerLibrary.agents")}</h3>
              <p className="mt-1 text-xs text-muted-foreground">{t("providerLibrary.assignmentHint")}</p>
            </div>
            <div className="flex flex-wrap gap-2" role="group" aria-labelledby="provider-agents-label">
              {agents.map(candidate => {
                const checked = assigned.includes(candidate.id);
                const unavailable = candidate.id === "workbuddy" && protocolType !== "openai-compatible";
                return <label key={candidate.id} className="rd-agent-assignment" data-selected={checked}>
                  <input type="checkbox" className="rd-check" checked={checked}
                    disabled={saving || (!checked && unavailable)}
                    onChange={() => setAssigned(previous => checked ? previous.filter(id => id !== candidate.id) : [...previous, candidate.id])} />
                  {candidate.name}
                </label>;
              })}
            </div>
          </fieldset>
          {/* Identity + connection */}
          <section className="rounded-lg border bg-card p-4">
            <div className="grid gap-4 md:grid-cols-2">
              <Field
                label={t("v2ProviderName")}
                error={fieldErrors.name}
                labelSuffix={
                  selectedTemplate?.website ? (
                    <button
                      type="button"
                      onClick={() => openUrl(selectedTemplate.website!)}
                      className="inline-flex items-center gap-0.5 text-xs font-normal text-primary hover:underline"
                      title={t("v2VisitWebsite")}
                    >
                      <ExternalLink className="h-3.5 w-3.5" />
                    </button>
                  ) : undefined
                }
              >
                <Input
                  value={name}
                  onChange={(e) => {
                    setName(e.target.value);
                    touch();
                  }}
                  placeholder={t("v2ProviderNamePlaceholder")}
                />
              </Field>
              <Field label={t("v2Remark")} hint={undefined}>
                <Input
                  value={remark}
                  onChange={(e) => {
                    setRemark(e.target.value);
                    touch();
                  }}
                  placeholder={t("v2RemarkPlaceholder")}
                />
              </Field>
            </div>

            {authType === "api-key" && (
              <Field
                label={t("v2ApiKey")}
                className="mt-4"
                error={fieldErrors.apiKey}
              >
                <div className="relative" onBlur={(e) => {
                  if (!e.currentTarget.contains(e.relatedTarget)) hideKey();
                }}>
                  <KeyRound className="absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground" />
                  <Input ref={revealed} readOnly autoComplete="off" spellCheck={false}
                    aria-label={t("v2ApiKey")}
                    className={isEditing && !apiKeyEditing && showApiKey ? "pl-9 pr-28" : "hidden"} />
                  <Input
                    type={
                      isEditing && !apiKeyEditing && keyPreview
                        ? "text"
                        : showApiKey
                          ? "text"
                          : "password"
                    }
                    value={
                      isEditing && !apiKeyEditing
                        ? keyPreviewLoading
                          ? t("v2ApiKeyPreviewLoading")
                          : keyPreview ?? ""
                        : apiKey
                    }
                    onChange={(e) => {
                      setApiKey(e.target.value);
                      touch();
                    }}
                    placeholder={
                      isEditing
                        ? t("v2ApiKeyEditPlaceholder")
                        : t("v2ApiKeyPlaceholder")
                    }
                    className={isEditing && !apiKeyEditing && showApiKey ? "hidden" : isEditing ? "pl-9 pr-28" : "pl-9 pr-12"}
                    autoComplete="off"
                    readOnly={isEditing && !apiKeyEditing}
                  />
                  <div className="absolute right-1 top-1/2 flex -translate-y-1/2 items-center gap-0.5">
                    {isEditing && !apiKeyEditing && (
                      <button
                        type="button"
                        onClick={() => {
                          setApiKeyEditing(true);
                          setApiKey("");
                        }}
                        className="flex h-7 items-center rounded-md px-2 text-xs font-medium text-muted-foreground hover:bg-muted hover:text-foreground"
                      >
                        {t("v2ModifyKey")}
                      </button>
                    )}
                    {isEditing && apiKeyEditing && (
                      <button
                        type="button"
                        onClick={() => {
                          setApiKeyEditing(false);
                          setApiKey("");
                        }}
                        className="flex h-7 items-center rounded-md px-2 text-xs font-medium text-muted-foreground hover:bg-muted hover:text-foreground"
                      >
                        {t("v2CancelModifyKey")}
                      </button>
                    )}
                    {(!isEditing || apiKeyEditing || keyPreview) && (
                      <button
                        type="button"
                        onClick={toggleKey}
                        className="flex h-7 w-7 items-center justify-center rounded-md text-muted-foreground hover:bg-muted hover:text-foreground"
                        aria-label={showApiKey ? t("hide") : t("show")}
                      >
                        {revealing ? <Loader2 className="h-4 w-4 animate-spin" /> : showApiKey ? (
                          <EyeOff className="h-4 w-4" />
                        ) : (
                          <Eye className="h-4 w-4" />
                        )}
                      </button>
                    )}
                  </div>
                </div>
                {isEditing && !keyPreviewLoading && !keyPreview && !apiKeyEditing && (
                  <p className="mt-2 text-xs text-destructive">
                    {t("v2ApiKeyMissingValue")}
                  </p>
                )}
              </Field>
            )}

            <Field
              label={t("v2BaseUrl")}
              className="mt-4"
              error={fieldErrors.baseUrl}
            >
              <Input
                value={baseUrl}
                onChange={(e) => {
                  setBaseUrl(e.target.value);
                  touch();
                }}
                placeholder="https://api.example.com/v1"
              />
            </Field>

            {/* Protocol + auth — inline "no black box". Read-only unless custom. */}
            <div className="mt-4 grid gap-4 md:grid-cols-2">
              <Field label={t("v2Protocol")}>
                {isCustomMode && !isWorkBuddy ? (
                  <select
                    value={protocolType}
                    onChange={(e) => {
                      const next = e.target.value as V2Agent["protocolType"];
                      setProtocolType(next);
                      setAuthHeader(defaultAuthHeader(next));
                      touch();
                    }}
                    className="h-9 w-full rounded-md border border-input bg-transparent px-3 text-sm"
                  >
                    <option value="anthropic">{t("v2ProtocolAnthropic")}</option>
                    <option value="openai-compatible">{t("v2ProtocolOpenAI")}</option>
                  </select>
                ) : (
                  <ReadonlyChip>
                    <ProtocolBadge protocol={protocolType} />
                  </ReadonlyChip>
                )}
              </Field>
              <Field label={t("v2AuthHeader")}>
                {isCustomMode && !usesModelList ? (
                  <Input
                    value={authHeader}
                    onChange={(e) => {
                      setAuthHeader(e.target.value);
                      touch();
                    }}
                    placeholder="Authorization / x-api-key"
                    className="font-mono text-xs"
                  />
                ) : (
                  <ReadonlyChip>
                    <code className="font-mono text-xs">{authHeader}</code>
                  </ReadonlyChip>
                )}
              </Field>
            </div>

            {/* Responses API support — only for OpenAI-compatible agents (Codex/Cursor/Gemini) */}
            {!isWorkBuddy && agent.protocolType === "openai-compatible" && (!isHarness || protocolType === "openai-compatible") && (
              <Field
                label={t("v2ResponsesApi")}
                hint={t("v2ResponsesApiHint")}
                className="mt-4"
              >
                <select
                  value={responsesApi}
                  onChange={(e) => {
                    setResponsesApi(
                      e.target.value as "auto" | "native" | "chat-completions"
                    );
                    touch();
                  }}
                  className="h-9 w-full rounded-md border border-input bg-transparent px-3 text-sm"
                >
                  <option value="auto">{t("v2ResponsesApiAuto")}</option>
                  <option value="native">{t("v2ResponsesApiNative")}</option>
                  <option value="chat-completions">
                    {t("v2ResponsesApiChatCompletions")}
                  </option>
                </select>
              </Field>
            )}

            {/* Custom request headers (agent-agnostic escape hatch). */}
            {usesModelList ? <p className="mt-3 text-xs text-muted-foreground">{t(isHarness ? "harness.hint" : "workbuddy.hint")}</p> : (
            <Field label={t("v2ExtraHeaders")} hint={t("v2ExtraHeadersHint")} className="mt-4">
              <HeadersEditor
                headers={headers}
                onAdd={addHeader}
                onUpdate={updateHeader}
                onRemove={removeHeader}
              />
            </Field>
            )}
          </section>

          {/* Models — visible in both create and edit. */}
          <section className="rounded-lg border bg-card p-4">
            <div className="mb-4 flex items-center justify-between gap-3">
              <div className="flex items-center gap-2">
                <h3 className="text-sm font-semibold">{t("v2Models")}</h3>
              </div>
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="ml-auto gap-2"
                disabled={discovering || saving || (isEditing && !modelsSeeded && !modelsQuery.isError)}
                onClick={discoverModels}
              >
                {discovering && <Loader2 className="h-4 w-4 animate-spin" />}
                {t("v2DiscoverModels")}
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                className="gap-2"
                onClick={addManualModel}
              >
                <Plus className="h-4 w-4" />
                {t("v2AddModel")}
              </Button>
            </div>

            {models.length === 0 ? (
              <p className="rounded-lg border border-dashed bg-muted/30 py-6 text-center text-sm text-muted-foreground">
                {t("v2NoModelsYet")}
              </p>
            ) : (
              <div className="space-y-2">
                {models.map((m) => (
                  <div
                    key={m.id}
                    className={cn(
                      "grid grid-cols-[36px_minmax(0,1fr)_minmax(0,1fr)_36px] items-center gap-2 rounded-lg border px-2 py-1.5 transition-colors md:grid-cols-[36px_minmax(0,1fr)_minmax(0,1fr)_36px]",
                      m.selected ? "border-primary/30 bg-primary/5" : "border-border"
                    )}
                  >
                    <button
                      type="button"
                      onClick={() => toggleModel(m.id)}
                      className={cn(
                        "flex h-7 w-7 items-center justify-center rounded-md border transition-colors",
                        m.selected
                          ? "border-primary bg-primary text-primary-foreground"
                          : "border-input text-transparent hover:border-muted-foreground/40"
                      )}
                      aria-label={m.selected ? t("v2Deselect") : t("v2Select")}
                    >
                      <Check className="h-4 w-4" />
                    </button>
                    <Input
                      value={m.displayName}
                      onChange={(e) => updateModel(m.id, { displayName: e.target.value })}
                      placeholder={t("v2ModelDisplayName")}
                      className="h-8"
                    />
                    <Input
                      value={m.modelName}
                      onChange={(e) => {
                        const newModelName = e.target.value;
                        const patch: Partial<ModelDraft> = { modelName: newModelName };
                        if (!m.displayName.trim() || (usesModelList && m.displayName === m.modelName)) {
                          patch.displayName = newModelName;
                        }
                        updateModel(m.id, patch);
                      }}
                      placeholder={t("v2ModelName")}
                      className="h-8 font-mono text-xs"
                    />
                    <button
                      type="button"
                      onClick={() => removeModel(m.id)}
                      className="flex h-7 w-7 items-center justify-center rounded-md text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
                      aria-label={t("delete")}
                    >
                      <Trash2 className="h-4 w-4" />
                    </button>
                  </div>
                ))}
              </div>
            )}
          </section>
        </div>
      )}

      {error && (
        <p className="flex items-start gap-2 rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-sm text-destructive">
          <X className="mt-0.5 h-4 w-4 shrink-0" />
          {error}
        </p>
      )}
      </div>{/* end scrollable body */}

      {/* Sticky footer: cancel + save */}
      <div className="shrink-0 border-t bg-background px-5 py-3 flex justify-end gap-2">
        <Button
          type="button"
          variant="ghost"
          onClick={onClose}
          disabled={saving}
          className="text-muted-foreground"
        >
          {t("cancel")}
        </Button>
        <Button
          type="button"
          onClick={handleSave}
          disabled={saving || discovering}
          className="min-w-[104px] gap-2"
        >
          {saving ? (
            <Loader2 className="h-4 w-4 animate-spin" />
          ) : (
            <Check className="h-4 w-4" />
          )}
          {t("v2SaveProvider")}
        </Button>
      </div>

      <ConfirmDialog
        open={!!pendingTemplate}
        title={t("v2SwitchTemplateTitle")}
        description={t("v2SwitchTemplateConfirm")}
        confirmLabel={t("v2SwitchTemplateTitle")}
        cancelLabel={t("cancel")}
        onConfirm={() => {
          if (pendingTemplate) {
            setTemplateId(pendingTemplate.id);
            applyTemplateDefaults(pendingTemplate);
            touchedRef.current = false;
          }
          setPendingTemplate(null);
        }}
        onCancel={() => setPendingTemplate(null)}
      />
    </div>
  );
}

// ── Sub-components ──────────────────────────────────────────────────────

/** Small Info icon with a tooltip — used next to section/field labels. */
function FieldHintTooltip({ hint }: { hint: string }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <Info className="h-3.5 w-3.5 cursor-help text-muted-foreground/60 transition-colors hover:text-muted-foreground" />
      </TooltipTrigger>
      <TooltipContent side="top" align="start" className="max-w-xs text-xs">
        {hint}
      </TooltipContent>
    </Tooltip>
  );
}

function Field({
  label,
  hint,
  labelSuffix,
  className,
  error,
  children,
}: {
  label: string;
  hint?: string;
  labelSuffix?: ReactNode;
  className?: string;
  error?: string;
  children: ReactNode;
}) {
  return (
    <div className={className}>
      <Label className="mb-2 flex items-center gap-1.5 text-sm font-medium">
        {label}
        {hint && <FieldHintTooltip hint={hint} />}
        {labelSuffix}
      </Label>
      {children}
      {error && <p className="mt-1.5 text-xs text-destructive">{error}</p>}
    </div>
  );
}

function ReadonlyChip({ children }: { children: ReactNode }) {
  return (
    <div className="flex h-9 items-center rounded-md border border-input bg-muted/40 px-3">
      {children}
    </div>
  );
}

function ProtocolBadge({ protocol }: { protocol: string }) {
  const { t } = useTranslation();
  return (
    <Badge
      variant={protocol === "anthropic" ? "default" : "secondary"}
      className="h-5 text-[10px]"
    >
      {protocol === "anthropic" ? t("v2ProtocolAnthropic") : t("v2ProtocolOpenAI")}
    </Badge>
  );
}

function HeadersEditor({
  headers,
  onAdd,
  onUpdate,
  onRemove,
}: {
  headers: HeaderDraft[];
  onAdd: () => void;
  onUpdate: (id: string, patch: Partial<HeaderDraft>) => void;
  onRemove: (id: string) => void;
}) {
  const { t } = useTranslation();
  return (
    <div className="space-y-2">
      {headers.map((h) => (
        <div
          key={h.id}
          className="grid grid-cols-1 items-center gap-2 rounded-lg border px-2 py-1.5 sm:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_36px]"
        >
          <Input
            value={h.name}
            onChange={(e) => onUpdate(h.id, { name: e.target.value })}
            placeholder={t("v2ExtraHeaderName")}
            className="h-8 font-mono text-xs"
          />
          <Input
            value={h.value}
            onChange={(e) => onUpdate(h.id, { value: e.target.value })}
            placeholder={t("v2ExtraHeaderValue")}
            className="h-8 font-mono text-xs"
          />
          <button
            type="button"
            onClick={() => onRemove(h.id)}
            className="flex h-7 w-7 items-center justify-center rounded-md text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
            aria-label={t("delete")}
          >
            <Trash2 className="h-4 w-4" />
          </button>
        </div>
      ))}
      <Button
        type="button"
        variant="outline"
        size="sm"
        className="gap-2"
        onClick={onAdd}
      >
        <Plus className="h-4 w-4" />
        {t("v2AddHeader")}
      </Button>
    </div>
  );
}

// ── Helpers ─────────────────────────────────────────────────────────────

function defaultAuthHeader(protocol: V2Agent["protocolType"]): string {
  return protocol === "anthropic" ? "x-api-key" : "Authorization";
}

function buildCustomTemplate(agent: V2Agent): ProviderTemplate {
  return {
    id: `__custom__${agent.id}`,
    agentId: agent.id,
    name: "Custom",
    logo: "custom",
    providerType: "custom-proxy",
    protocolType: agent.protocolType,
    defaultBaseUrl: "",
    authType: "api-key",
    authHeader: defaultAuthHeader(agent.protocolType),
    modelDiscoveryType: "endpoint",
    modelDiscoveryPath: "/models",
    presetModels: [],
    enabled: true,
    version: 1,
  };
}
