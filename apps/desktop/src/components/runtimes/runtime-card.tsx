import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Check, ChevronRight, Copy, ListTree, Loader2, Pencil, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { navigate } from "@/lib/workbench";
import { Button } from "@/components/ui/button";
import type { Runtime } from "@/lib/v2-api";
import { routeLabels } from "./model-selection";

interface RuntimeCardProps {
  runtime: Runtime;
  agentId: string;
  modelName?: string;
  applying: boolean;
  disabled: boolean;
  onUse: () => void;
  onEdit: (runtime: Runtime) => void;
  onDelete: (runtime: Runtime) => void;
}

export function primaryModel(runtime: Runtime, modelName?: string) {
  const roles = Object.entries(runtime.roleModels ?? {}).filter(([key, value]) => value && !key.startsWith("@"));
  return runtime.roleModels?.sonnet || runtime.roleModels?.default || roles[0]?.[1] || modelName;
}

export function RuntimeCard({
  runtime,
  agentId,
  modelName,
  applying,
  disabled,
  onUse,
  onEdit,
  onDelete,
}: RuntimeCardProps) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState(false);
  const mappings = Object.entries(runtime.roleModels ?? {}).filter(([, value]) => value);
  const roles = mappings.filter(([key]) => !key.startsWith("@"));
  const models = [...new Set(mappings.map(([, value]) => value))];
  const primary = primaryModel(runtime, modelName);
  const alternatives = models.filter((name) => name !== primary);
  const canCopy = ["claude", "codex", "gemini"].includes(agentId) && /^[a-zA-Z0-9_-]+$/.test(runtime.id);

  function roleLabel(role: string) {
    const route = routeLabels[role as keyof typeof routeLabels];
    if (route) return t(route);
    const label = role.charAt(0).toUpperCase() + role.slice(1);
    return t("v2Role" + label, { defaultValue: label });
  }

  async function copyCommand() {
    const command = navigator.platform.includes("Win")
      ? 'cmd /d /c "set AGT_RUNTIME_ID=' + runtime.id + '&& agt ' + agentId + '"'
      : "AGT_RUNTIME_ID=" + runtime.id + " agt " + agentId;
    try {
      await navigator.clipboard.writeText(command);
      toast.success(t("wb.copied"));
    } catch {
      toast.error(t("wb.failed"));
    }
  }

  return (
    <article className="rd-plan" data-default={runtime.isDefault}>
      <div className="rd-plan-row">
        <button
          type="button"
          className="rd-plan-summary"
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
          title={t("wb.mapping")}
        >
          <ChevronRight className="rd-chevron" size={15} />
          <span className="truncate font-semibold" title={runtime.name}>{runtime.name}</span>
          <span className="rd-plan-model" title={[primary, ...alternatives].filter(Boolean).join("\n")}>
            <span className="truncate">{primary || t("unconfigured")}</span>
            {alternatives.length > 0 && <span className="shrink-0 text-primary">+{alternatives.length}</span>}
          </span>
        </button>
        {runtime.isDefault ? (
          <span className="inline-flex items-center justify-center gap-1 text-xs font-semibold text-primary">
            <Check size={15} />{t("deck.current")}
          </span>
        ) : (
          <Button
            variant="outline"
            size="sm"
            className="h-7 bg-transparent px-2 hover:border-primary hover:text-primary"
            disabled={disabled}
            onClick={onUse}
          >
            {applying && <Loader2 className="animate-spin" />}
            {t("v2SetDefault")}
          </Button>
        )}
        <Button
          size="icon"
          variant="ghost"
          className="size-8 text-muted-foreground"
          title={t("edit")}
          aria-label={t("edit") + " · " + runtime.name}
          onClick={() => onEdit(runtime)}
        >
          <Pencil />
        </Button>
      </div>
      {expanded && (
        <div className="rd-plan-detail">
          <dl>
            {!roles.length && <><dt>{t("v2RuntimeModel")}</dt><dd>{primary || t("unconfigured")}</dd></>}
            {mappings.map(([key, model]) => (
              <div key={key} className="contents">
                <dt>{roleLabel(key)}</dt>
                <dd>{model}</dd>
              </div>
            ))}
          </dl>
          <div className="flex flex-wrap items-center gap-1">
            {canCopy && (
              <Button size="sm" variant="outline" onClick={copyCommand}>
                <Copy />{t("wb.once")}
              </Button>
            )}
            <Button size="sm" variant="ghost" onClick={() => navigate({
              page: "logs", scope: { agentId, runtimeId: runtime.id },
            })}>
              <ListTree />{t("logs")}
            </Button>
            <Button size="sm" variant="ghost" className="ml-auto text-muted-foreground hover:text-destructive" onClick={() => onDelete(runtime)}>
              <Trash2 />{t("delete")}
            </Button>
          </div>
        </div>
      )}
    </article>
  );
}
