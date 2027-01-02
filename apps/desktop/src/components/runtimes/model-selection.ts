import type { Model, ProviderInstance, Runtime } from "@/lib/v2-api";

export const routeLabels = {
  "@reasoning": "v2DeepRoute",
  "@tools": "v2ToolRoute",
  "@fallback": "v2BackupRoute",
} as const;

export function recommendModels(models: Model[], roles: string[]) {
  const candidates = models.filter((m) =>
    m.enabled && m.modelName.trim() &&
    !/embed|rerank|whisper|moderation|\b(tts|image|audio|video)\b/i.test(m.modelName)
  );
  const score = (m: Model, role: string) => {
    const name = m.modelName.toLowerCase();
    const tier = role === "haiku" ? /flash|mini|lite|fast/
      : role === "opus" ? /reason|pro\b|thinking|\br1\b/
      : /coder|codex|sonnet|chat|plus/;
    return (role !== "default" && name.includes(role) ? 20 : 0)
      + (tier.test(name) ? 5 : 0)
      + (m.supportTool ? 2 : 0) + (m.supportStream ? 1 : 0);
  };
  return Object.fromEntries(roles.map((role) => {
    const best = candidates.reduce<Model | undefined>((prev, m) =>
      !prev || score(m, role) > score(prev, role) ? m : prev, undefined);
    return [role, best?.modelName ?? ""];
  }));
}

export function singleChatModel(models: Model[] = []) {
  const enabled = models.filter(m => m.enabled);
  return enabled.length === 1 ? recommendModels(enabled, ["default"]).default : "";
}

// Keep the CLI preview in sync with selectable_agent_runtimes and select_launch_plan.
// One-time launch overrides are not visible to the desktop app.
export function launchSelection(
  agentId: string, plans: Runtime[], instances: ProviderInstance[], models: Map<string, Model[]> | undefined,
  pinned?: string | null,
) {
  const providers = new Set(instances.filter(item => item.enabled && item.agentIds.includes(agentId)).map(item => item.id));
  const eligible = plans.filter(plan => plan.enabled && plan.agentId === agentId && providers.has(plan.providerInstanceId)
    && (!plan.modelId || models?.get(plan.providerInstanceId)?.some(m => m.id === plan.modelId && m.enabled)));
  const selected = pinned ? eligible.find(p => p.id === pinned) : eligible.find(p => p.isDefault) ?? eligible[0];
  return { eligible, selected };
}
