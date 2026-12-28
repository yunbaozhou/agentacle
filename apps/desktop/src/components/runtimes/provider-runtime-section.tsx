import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronRight, Plus } from "lucide-react";
import { HealthIndicator } from "@/components/providers/health-indicator";
import { ProviderMark } from "@/components/providers/provider-icon";
import { RuntimeCard } from "@/components/runtimes/runtime-card";
import type { ProviderInstance, ProviderHealthCheck, Model, Runtime } from "@/lib/v2-api";

interface ProviderRuntimeSectionProps {
  instance: ProviderInstance;
  templateLogo?: string | null;
  runtimes: Runtime[];
  agentId: string;
  models?: Model[];
  health: ProviderHealthCheck | null;
  /** Whether a health check is currently in flight for this instance. */
  healthTesting: boolean;
  /** Pre-filled provider when user clicks the section's "+" button. */
  onAddRuntime: (providerInstanceId: string) => void;
  onUseRuntime: (runtimeId: string) => void;
  onEditRuntime: (runtime: Runtime) => void;
  onDeleteRuntime: (runtime: Runtime) => void;
  useRuntimePending: boolean;
  useRuntimeVariables: string | undefined;
}

export function ProviderRuntimeSection({
  instance,
  templateLogo,
  runtimes,
  models,
  agentId,
  health,
  healthTesting,
  onAddRuntime,
  onUseRuntime,
  onEditRuntime,
  onDeleteRuntime,
  useRuntimePending,
  useRuntimeVariables,
}: ProviderRuntimeSectionProps) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState(true);

  return (
    <section className="rd-panel overflow-hidden">
      <div className="rd-plan-group">
        <button
          type="button"
          aria-expanded={expanded}
          onClick={() => setExpanded(!expanded)}
          className="flex min-w-0 flex-1 items-center gap-2.5 py-3 text-left"
        >
          <ChevronRight size={15} className="rd-chevron" />
          <ProviderMark logo={templateLogo} className="size-5 shrink-0" />
          <span className="min-w-0">
            <span className="block truncate font-semibold" title={instance.name}>{instance.name}</span>
            {instance.remark && (
              <span className="block truncate text-xs text-muted-foreground" title={instance.remark}>
                {instance.remark}
              </span>
            )}
          </span>
          <span className="shrink-0 text-xs tabular-nums text-muted-foreground">
            {t("v2RuntimeCount", { count: runtimes.length })}
          </span>
        </button>
        {instance.enabled ? (
          <HealthIndicator
            health={health}
            testing={healthTesting}
            className={!health || healthTesting ? "text-muted-foreground" : health.ok
              ? "text-emerald-700 dark:text-emerald-300"
              : "text-red-700 dark:text-red-300"}
          />
        ) : (
          <span className="text-xs text-muted-foreground">{t("v2Disabled")}</span>
        )}
        <button
          type="button"
          className="inline-flex size-7 shrink-0 items-center justify-center rounded-md text-primary hover:bg-primary/10 disabled:text-muted-foreground"
          onClick={() => onAddRuntime(instance.id)}
          disabled={!instance.enabled}
          title={t("v2AddRuntime")}
          aria-label={t("v2AddRuntime") + " · " + instance.name}
        >
          <Plus size={16} />
        </button>
      </div>
      {expanded && runtimes.map((runtime) => (
        <RuntimeCard
          key={runtime.id}
          runtime={runtime}
          agentId={agentId}
          modelName={models?.find((model) => model.id === runtime.modelId)?.modelName}
          disabled={useRuntimePending || !instance.enabled}
          applying={useRuntimePending && useRuntimeVariables === runtime.id}
          onUse={() => onUseRuntime(runtime.id)}
          onEdit={onEditRuntime}
          onDelete={onDeleteRuntime}
        />
      ))}
    </section>
  );
}
