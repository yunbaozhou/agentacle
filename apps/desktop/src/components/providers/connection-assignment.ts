import type { Model, ProviderInstance, UpdateProviderInstanceInput } from "@/lib/v2-api";

export function connectionBlock(instance: ProviderInstance, agentId: string, models?: Model[]) {
  if (!instance.enabled) return "v2Disabled";
  if (agentId === "workbuddy" && instance.protocolType !== "openai-compatible") {
    return "providerLibrary.workbuddyProtocol";
  }
  if (agentId === "workbuddy" || agentId === "deepseek-harness") {
    const names = models?.filter(m => m.enabled).map(m => m.modelName.trim());
    if (!names?.length || names.includes("") || new Set(names).size !== names.length) {
      return "workbuddy.modelsRequired";
    }
  }
}

export function addAssignment(
  selected: ProviderInstance, fresh: ProviderInstance | undefined, agentId: string, models?: Model[],
): UpdateProviderInstanceInput | undefined {
  if (!fresh || fresh.id !== selected.id || fresh.updatedAt !== selected.updatedAt ||
      fresh.agentIds.includes(agentId) || connectionBlock(fresh, agentId, models)) return;
  const { id, name, remark, baseUrl, protocolType, authType, authHeader } = fresh;
  return { id, name, remark, baseUrl, protocolType, authType, authHeader, agentIds: [...fresh.agentIds, agentId] };
}
