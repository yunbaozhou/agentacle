import type { Model } from "@/lib/v2-api";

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
