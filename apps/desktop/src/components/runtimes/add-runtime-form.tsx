import { useEffect, useMemo, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ArrowLeft, Check, Info, Loader2, Wand2, X } from "lucide-react";
import { SheetTitle } from "@/components/ui/sheet";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Switch } from "@/components/ui/switch";
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip";
import {
  useModelsQuery,
  useProviderInstancesQuery,
  useCreateRuntimeMutation,
  useUpdateRuntimeMutation,
} from "@/lib/query/v2-hooks";
import type { Runtime } from "@/lib/v2-api";
import { recommendModels, routeLabels } from "./model-selection";

interface AddRuntimeFormProps {
  agentId: string;
  agentName?: string;
  runtime?: Runtime | null;
  /** Pre-select a specific provider instance (e.g., when "+" is clicked from a section header). */
  defaultProviderInstanceId?: string;
  quickName?: string;
  onClose: () => void;
  onSaved: () => void;
}

/**
 * Per-agent model roles. Each agent's runtime maps its own set of roles to
 * concrete models — Claude exposes the four Anthropic tiers. Adding Codex/Gemini
 * later means adding their role arrays here, not reworking the form.
 */
const AGENT_ROLES: Record<string, string[]> = {
  claude: ["sonnet", "opus", "haiku", "fable"],
  codex: ["default"],
  gemini: ["default"],
  cursor: ["default"],
};

function rolesForAgent(agentId: string): string[] {
  return AGENT_ROLES[agentId] ?? AGENT_ROLES.codex;
}

/**
 * Full-height drawer form to create or edit a runtime. Layout mirrors the
 * provider sheet: header (back + title) → scrollable card sections → sticky
 * footer (cancel + save).
 */
export function AddRuntimeForm({
  agentId,
  agentName,
  runtime,
  defaultProviderInstanceId,
  quickName,
  onClose,
  onSaved,
}: AddRuntimeFormProps) {
  const { t } = useTranslation();
  const { data: instances } = useProviderInstancesQuery(agentId);
  const createRuntime = useCreateRuntimeMutation();
  const updateRuntime = useUpdateRuntimeMutation();
  const isEditing = !!runtime;
  const saving = createRuntime.isPending || updateRuntime.isPending;

  const roles = useMemo(() => rolesForAgent(agentId), [agentId]);
  const harness = agentId === "deepseek-harness";

  const [name, setName] = useState(runtime?.name ?? quickName ?? "");
  const [providerInstanceId, setProviderInstanceId] = useState(
    runtime?.providerInstanceId ?? ""
  );
  const [drafts, setDrafts] = useState<Record<string, Record<string, string>>>({});
  const [isDefault, setIsDefault] = useState(!!quickName && !runtime);
  const [error, setError] = useState<string | null>(null);
  const [fieldErrors, setFieldErrors] = useState<Record<string, string>>({});

  // Default to the specified provider, or the first provider once loaded.
  useEffect(() => {
    if (!providerInstanceId && instances && instances.length > 0) {
      const preferred = defaultProviderInstanceId
        ? instances.find((i) => i.id === defaultProviderInstanceId)
        : undefined;
      const first = instances.find(i => i.enabled);
      setProviderInstanceId(preferred?.id ?? first?.id ?? instances[0].id);
    }
  }, [instances, providerInstanceId, defaultProviderInstanceId]);

  const query = useModelsQuery(providerInstanceId || undefined);
  const models = useMemo(() => (query.data ?? []).filter(
    (m) => m.enabled && m.providerInstanceId === providerInstanceId && m.modelName.trim()
  ), [query.data, providerInstanceId]);
  const recommended = useMemo(() => recommendModels(models, roles), [models, roles]);
  const hasProviders = (instances?.length ?? 0) > 0;
  const original = runtime?.providerInstanceId === providerInstanceId ? runtime : null;
  const legacy = models.find((m) => m.id === original?.modelId);
  const initial = original ? {
    ...(legacy ? { [roles[0]]: legacy.modelName } : {}),
    ...original.roleModels,
  } : recommended;
  const roleModels = { ...initial, ...drafts[providerInstanceId] };

  function changeModels(changes: Record<string, string>) {
    setDrafts((prev) => ({
      ...prev,
      [providerInstanceId]: { ...prev[providerInstanceId], ...changes },
    }));
    setError(null);
  }

  function roleLabel(role: string): string {
    // v2RoleSonnet / v2RoleOpus / … fall back to the capitalized role name.
    const key = `v2Role${role.charAt(0).toUpperCase()}${role.slice(1)}`;
    const translated = t(key);
    return translated === key
      ? role.charAt(0).toUpperCase() + role.slice(1)
      : translated;
  }

  function validate(): boolean {
    const errs: Record<string, string> = {};
    if (!name.trim()) {
      errs.name = t("v2RuntimeNameRequired");
    }
    if ((agentId === "codex" || Object.keys(routeLabels).some((key) => roleModels[key]))
        && !roleModels[roles[0]]?.trim()) {
      errs.roles = t("v2PrimaryRequired", { role: roleLabel(roles[0]) });
    }
    if (harness && !models.some(m => m.modelName === roleModels.default)) {
      errs.roles = t("v2UnavailableModel");
    }
    if (!instances?.some((i) => i.id === providerInstanceId && ((isEditing && !harness) || i.enabled))) {
      errs.provider = t("v2NoProviderForRuntime");
    }
    setFieldErrors(errs);
    return Object.keys(errs).length === 0;
  }

  async function handleSave() {
    setError(null);
    if (!validate()) return;

    const mapped = Object.fromEntries(
      Object.entries(roleModels)
        .map(([r, value]) => [r, value.trim()])
        .filter(([, v]) => v.length > 0)
    );

    try {
      if (runtime) {
        await updateRuntime.mutateAsync({
          id: runtime.id,
          name: name.trim(),
          providerInstanceId,
          roleModels: mapped,
        });
        onSaved();
        return;
      }

      await createRuntime.mutateAsync({
        agentId,
        name: name.trim(),
        providerInstanceId,
        roleModels: mapped,
        isDefault,
      });
      onSaved();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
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
              {isEditing ? t("v2EditRuntime") : t("v2AddRuntime")}
            </SheetTitle>
          </div>
          {agentName && (
            <p className="mt-0.5 text-xs text-muted-foreground">
              {t("v2RuntimeAgent")}: {agentName}
            </p>
          )}
        </div>
      </div>

      {/* Scrollable body */}
      <div className="flex-1 overflow-y-auto px-5 py-4 space-y-4">
        {!hasProviders ? (
          <p className="rounded-lg border border-amber-300 bg-amber-50 px-3 py-2 text-sm text-amber-700 dark:border-amber-900/60 dark:bg-amber-950/30 dark:text-amber-300">
            {t("v2NoProviderForRuntime")}
          </p>
        ) : (
          <>
            {/* ── Basic Info ── */}
            <section className="rounded-lg border bg-card p-4">
              <h3 className="mb-4 text-sm font-semibold">
                {t("v2RuntimeBasicInfo")}
              </h3>
              <div className="space-y-4">
                <Field
                  label={t("v2RuntimeName")}
                  hint={t("v2RuntimeNameHint")}
                  error={fieldErrors.name}
                >
                  <Input
                    value={name}
                    onChange={(e) => {
                      setName(e.target.value);
                      if (fieldErrors.name) {
                        setFieldErrors((prev) => {
                          const next = { ...prev };
                          delete next.name;
                          return next;
                        });
                      }
                    }}
                    placeholder={t("v2RuntimeNamePlaceholder")}
                  />
                </Field>

                <Field
                  label={t("v2RuntimeProvider")}
                  hint={t("v2RuntimeProviderHint")}
                  error={fieldErrors.provider}
                >
                  <select
                    value={providerInstanceId}
                    onChange={(e) => {
                      setProviderInstanceId(e.target.value);
                      setFieldErrors({});
                      setError(null);
                    }}
                    className="flex h-10 w-full rounded-md border border-input bg-background px-3 text-sm focus:outline-none focus:ring-2 focus:ring-ring"
                  >
                    {instances?.map((inst) => (
                      <option key={inst.id} value={inst.id} disabled={(!isEditing || harness) && !inst.enabled}>
                        {inst.name}{!inst.enabled && " · " + t("v2Disabled")}
                      </option>
                    ))}
                  </select>
                </Field>

                {!isEditing && (
                  <div className="flex items-center justify-between rounded-lg border border-dashed border-border/60 p-3">
                    <div>
                      <Label className="text-sm font-medium">
                        {t("v2SetDefault")}
                      </Label>
                      <p className="mt-0.5 text-xs text-muted-foreground">
                        {t("v2SetDefaultHint")}
                      </p>
                    </div>
                    <Switch
                      checked={isDefault}
                      onCheckedChange={setIsDefault}
                    />
                  </div>
                )}
              </div>
            </section>

            {/* ── Model Mapping ── */}
            {harness ? (
              <section className="rounded-lg border bg-card p-4">
                <Field label={t("setup.primary")} hint={t("harness.plans")} error={fieldErrors.roles}>
                  <select className="h-10 w-full rounded-md border border-input bg-background px-3 text-sm"
                    aria-label={t("setup.primary")} disabled={query.isLoading || saving}
                    value={roleModels.default ?? ""}
                    onChange={e => { changeModels({ default: e.target.value }); setFieldErrors({}); }}>
                    <option value="">{t(query.isLoading ? "loading" : models.length ? "harness.pick" : "deck.noModels")}</option>
                    {roleModels.default && !models.some(m => m.modelName === roleModels.default) &&
                      <option disabled value={roleModels.default}>{roleModels.default} · {t("v2UnavailableModel")}</option>}
                    {models.map(m => <option key={m.id} value={m.modelName}>{m.modelName}</option>)}
                  </select>
                  {query.isError && <button type="button" onClick={() => void query.refetch()}>{t("deck.retry")}</button>}
                </Field>
              </section>
            ) : <>
            <section className="rounded-lg border bg-card p-4">
              <div className="mb-4 flex items-center justify-between">
                <h3 className="text-sm font-semibold">
                  {t(roles.length > 1 ? "v2RoleMapping" : "setup.primary")}
                </h3>
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  className="gap-2"
                  onClick={() => changeModels(recommended)}
                  disabled={!recommended[roles[0]] || saving}
                >
                  <Wand2 className="h-4 w-4" />
                  {t("v2OneClickSet")}
                </Button>
              </div>
              <p className="mb-4 text-xs text-muted-foreground">
                {query.isLoading ? t("loading") : query.isError ? (
                  <button type="button" className="underline" onClick={() => query.refetch()}>
                    {t("v2ModelsFailed")} · {t("v2GatewayRetry")}
                  </button>
                ) : !recommended[roles[0]] ? t("v2ManualHint") : roles.length > 1 ? t("v2RecommendHint") : null}
              </p>

              {fieldErrors.roles && (
                <p className="mb-3 rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-xs text-destructive">
                  {fieldErrors.roles}
                </p>
              )}

              <datalist id="runtime-model-options">
                {models?.map((m) => (
                  <option key={m.id} value={m.modelName}>
                    {m.displayName}
                  </option>
                ))}
              </datalist>
              <div className="space-y-2">
                {roles.map((role) => (
                  <div key={role} className={roles.length > 1 ? "grid grid-cols-[88px_1fr] items-center gap-3" : ""}>
                    {roles.length > 1 && <span className="text-sm font-medium text-muted-foreground">
                      {roleLabel(role)}
                    </span>}
                    <Input
                      list="runtime-model-options"
                      value={roleModels[role] ?? ""}
                      aria-label={roles.length > 1 ? roleLabel(role) : t("setup.primary")}
                      onChange={(e) => {
                        changeModels({ [role]: e.target.value });
                        if (fieldErrors.roles) setFieldErrors({});
                      }}
                      placeholder={t("v2ActualModelPlaceholder")}
                    />
                  </div>
                ))}
              </div>
            </section>

            <details className="rounded-lg border bg-card p-4" open={Object.keys(routeLabels).some(key => !!original?.roleModels?.[key])}>
              <summary className="cursor-pointer text-sm font-semibold">{t("advancedOptions")} · {t("v2TaskRouting")}</summary>
              <p className="my-3 text-xs leading-5 text-muted-foreground">{t("v2RoutingHint")}</p>
              <div className="space-y-2">
                {Object.entries(routeLabels).map(([key, label]) => (
                  <label key={key} className="grid grid-cols-[112px_minmax(0,1fr)] items-center gap-3 text-sm">
                    {t(label)}
                    <select
                      className="h-10 rounded-md border border-input bg-background px-3"
                      value={roleModels[key] ?? ""}
                      disabled={saving || query.isLoading}
                      onChange={(e) => changeModels({ [key]: e.target.value })}
                    >
                      <option value="">{t("v2RouteOff")}</option>
                      {roleModels[key] && !models.some((m) => m.modelName === roleModels[key]) && (
                        <option disabled value={roleModels[key]}>{roleModels[key]} · {t("v2UnavailableModel")}</option>
                      )}
                      {models.map((m) => <option key={m.id} value={m.modelName}>{m.modelName}</option>)}
                    </select>
                  </label>
                ))}
              </div>
            </details>
            </>}
          </>
        )}

        {/* Top-level error (server/flow errors) */}
        {error && (
          <p className="flex items-start gap-2 rounded-lg border border-destructive/30 bg-destructive/10 px-3 py-2 text-sm text-destructive">
            <X className="mt-0.5 h-4 w-4 shrink-0" />
            {error}
          </p>
        )}
      </div>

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
          disabled={saving || !hasProviders || !providerInstanceId || query.isLoading}
          className="min-w-[104px] gap-2"
        >
          {saving ? (
            <Loader2 className="h-4 w-4 animate-spin" />
          ) : (
            <Check className="h-4 w-4" />
          )}
          {t("v2SaveRuntime")}
        </Button>
      </div>
    </div>
  );
}

// ── Sub-components ──────────────────────────────────────────────────────

/** Small Info icon with a tooltip — used next to field labels. */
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
