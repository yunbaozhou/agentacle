import { v2Api, type ChatSession } from "@/lib/v2-api";
import { fingerprint } from "@/lib/session-labels";
import { targetKey as keyOf } from "./work-activity";

// Share only opaque lookups for renamed or archived sessions with the workbench.
export const traceLabelsKey = "agentacle-trace-labels";
export const removedKey = "agentacle-chat-removed";

export function readKeys(key: string): Set<string> {
  try {
    const keys = JSON.parse(localStorage.getItem(key) ?? "[]");
    return new Set(Array.isArray(keys) ? keys : []);
  } catch { return new Set(); }
}

export async function loadSessions(refresh = false) {
  const sessions = uniqueSessions(await v2Api.chatSessions(refresh));
  const folders = new Map<string, Promise<string>>();
  return Promise.all(sessions.map(async s => {
    if (!folders.has(s.projectId)) folders.set(s.projectId, fingerprint(s.projectId));
    return { ...s, fingerprint: await fingerprint(keyOf(s)), folder: await folders.get(s.projectId)! };
  }));
}

function uniqueSessions(rows: ChatSession[]) {
  // Discovery lists newest first. Duplicate React keys can leave stale rows after filtering.
  const seen = new Set<string>();
  return rows.filter(row => {
    const key = keyOf(row);
    if (seen.has(key)) return false;
    seen.add(key);
    return true;
  });
}
