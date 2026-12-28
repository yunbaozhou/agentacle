import { navigate } from "@/lib/workbench";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { useTranslation } from "react-i18next";
import {
  Pencil,
  Trash2,
  Activity,
  ChevronDown,
  Plus,
} from "lucide-react";
import * as SwitchPrimitives from "@radix-ui/react-switch";
import { cn } from "@/lib/utils";
import { ProviderMark } from "@/components/providers/provider-icon";
import { HealthIndicator } from "@/components/providers/health-indicator";
import { WorkBuddyApply } from "@/components/providers/workbuddy-apply";
import { HarnessApply } from "@/components/providers/harness-apply";
import type { ProviderInstance, ProviderHealthCheck, Model } from "@/lib/v2-api";

interface ProviderInstanceCardProps {
  instance: ProviderInstance;
  /** Logo key from the associated template, if any. */
  templateLogo?: string | null;
  /** Pre-fetched models for this instance (from batch query). */
  models: Model[];
  planCount: number;
  /** Health check result, if tested. */
  health: ProviderHealthCheck | null;
  /** Whether a health check is in flight. */
  healthTesting: boolean;
  onEdit: (instance: ProviderInstance) => void;
  onDelete: (instance: ProviderInstance) => void;
  onToggleEnabled: (instance: ProviderInstance, enabled: boolean) => void;
  onTestConnection: (instance: ProviderInstance) => void;
}

const MAX_VISIBLE_MODELS = 3;

/**
 * A provider instance card with uniform height, always-visible actions,
 * and at-a-glance health + model info.
 */
export function ProviderInstanceCard({
  instance,
  templateLogo,
  models,
  planCount,
  health,
  healthTesting,
  onEdit,
  onDelete,
  onToggleEnabled,
  onTestConnection,
}: ProviderInstanceCardProps) {
  const { t } = useTranslation();

  const enabledModels = models.filter((m) => m.enabled);
  const [expanded, setExpanded] = useState(false);
  const visibleModels = expanded ? enabledModels : enabledModels.slice(0, MAX_VISIBLE_MODELS);

  return (
<article className="rd-connection">
<div className="flex items-center gap-3 min-w-0">
<div className="grid size-10 shrink-0 place-items-center rounded-lg border bg-muted/30"><ProviderMark logo={templateLogo} className="size-5"/></div>
<div className="min-w-0">
<h3 className="truncate text-sm font-semibold" title={instance.name}>{instance.name}</h3>
{instance.enabled?<HealthIndicator health={health} testing={healthTesting}/> : <span className="text-xs text-muted-foreground">{t("v2Disabled")}</span>}
{instance.remark && <p className="mt-1 truncate text-xs text-muted-foreground" title={instance.remark}>{instance.remark}</p>}
</div></div>
<div className="min-w-0">
  <div className="flex flex-wrap items-center gap-3 text-xs">
    <button className="flex items-center gap-1 font-medium enabled:hover:text-primary" disabled={!enabledModels.length}
      onClick={() => setExpanded(!expanded)} aria-expanded={expanded}>
      {enabledModels.length ? t("v2ModelCount", { count: enabledModels.length }) : t("deck.noModels")}
      {!!enabledModels.length && <ChevronDown size={13} className={expanded ? "rotate-180" : ""} />}
    </button>
    {planCount > 0 &&
      <button className="text-primary hover:underline" onClick={() => navigate({page:"runtimes",scope:{agentId:instance.agentId}})}>
        {t("v2RuntimeCount", { count: planCount })}
      </button>}
  </div>
  {!!visibleModels.length && <div className="rd-model-list" data-expanded={expanded}>
    {visibleModels.map(m => <span key={m.id} title={m.modelName}>{m.displayName || m.modelName}</span>)}
    {!expanded && enabledModels.length > MAX_VISIBLE_MODELS && <span>+{enabledModels.length - MAX_VISIBLE_MODELS}</span>}
  </div>}
</div>
<div className="flex items-center gap-1">
{instance.agentId === "workbuddy" ? (
  <WorkBuddyApply instance={instance} models={enabledModels} />
) : instance.agentId === "deepseek-harness" ? (
  <>
    <Button variant="ghost" size="icon" className="size-8" disabled={!instance.enabled || !enabledModels.length}
      aria-label={t("v2AddRuntime")} title={t("v2AddRuntime")}
      onClick={() => navigate({page:"runtimes",scope:{agentId:instance.agentId,providerInstanceId:instance.id},createPlan:true})}>
      <Plus size={15}/>
    </Button>
    <HarnessApply instance={instance} models={enabledModels} />
  </>
) : (
  <Button variant="outline" size="sm" disabled={!instance.enabled} onClick={()=>navigate({page:"runtimes",scope:{agentId:instance.agentId,providerInstanceId:instance.id},createPlan:true})}><Plus size={14}/>{t("v2AddRuntime")}</Button>
)}
<SwitchPrimitives.Root
          checked={instance.enabled}
          onCheckedChange={(checked) => onToggleEnabled(instance, checked)}
          className={cn(
            "mx-2 inline-flex h-3.5 w-6 shrink-0 cursor-pointer items-center rounded-full border border-transparent transition-colors",
            "data-[state=checked]:bg-primary/70 data-[state=unchecked]:bg-muted-foreground/25",
            "focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring"
          )}
          aria-label={instance.name}
        >
          <SwitchPrimitives.Thumb
            className={cn(
              "pointer-events-none block h-2.5 w-2.5 rounded-full bg-white shadow-sm ring-0 transition-transform",
              "data-[state=checked]:translate-x-[10px] data-[state=unchecked]:translate-x-0.5"
            )}
          />
        </SwitchPrimitives.Root>
{[{label:t("v2TestConnection"),Icon:Activity,action:onTestConnection,disabled:healthTesting||!instance.enabled},{label:t("edit"),Icon:Pencil,action:onEdit},{label:t("delete"),Icon:Trash2,action:onDelete}].map(({label,Icon,action,disabled})=>
<Button key={label} variant="ghost" size="icon" className={cn("size-8 text-muted-foreground",Icon===Trash2&&"hover:text-destructive")} disabled={disabled} onClick={()=>action(instance)} title={label} aria-label={label}><Icon size={16}/></Button>)}
</div></article>
);
}
