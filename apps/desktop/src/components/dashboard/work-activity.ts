import type { ChatTarget } from "@/lib/v2-api";

export const agentNames: Record<string, string> = {
  codex: "Codex", claude: "Claude Code", workbuddy: "WorkBuddy", deepseek: "DeepSeek", codebuddy: "CodeBuddy",
  gemini: "Gemini CLI", "deepseek-harness": "DeepSeek Harness",
};

export function targetKey(s: ChatTarget) {
  return JSON.stringify([s.agentId, s.projectId, s.sessionId]);
}

export function currentTaskTitles(
  sessions: (ChatTarget & {traceProjectId?: string})[],
  history: (ChatTarget & {title?: string | null; projectName?: string})[],
) {
  const titles = new Map(history.map(s => [targetKey(s), s.title !== s.projectName ? s.title : null]));
  return new Map(sessions.map(s => [
    targetKey(s), titles.get(targetKey({...s, projectId: s.traceProjectId ?? s.projectId})),
  ]));
}

export function taskPriority(status: { health: string; phase: string }) {
  if (status.health === "amber") return status.phase === "waiting_for_permission" ? 0 : 1;
  return status.health === "red" ? 2 : 3;
}

export function recentCompletions<T extends ChatTarget & {completed?:boolean;lastActivityAt:string}>(history: T[], active: ChatTarget[]) {
  const seen = new Set(active.map(targetKey));
  return history.filter(s => s.completed && Number.isFinite(Date.parse(s.lastActivityAt)))
    .sort((a,b) => Date.parse(b.lastActivityAt) - Date.parse(a.lastActivityAt))
    .filter(s => {
      const key = targetKey(s);
      if (seen.has(key)) return false;
      seen.add(key);
      return true;
    });
}

export function activityDay(at: Date, now: Date) {
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (at.toDateString() === now.toDateString()) return "analysis.today";
  return at.toDateString() === yesterday.toDateString() ? "analysis.yesterday" : "overview.earlier";
}
