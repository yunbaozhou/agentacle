import type { ChatHistory, ChatProgress, DecisionCard, WorkbenchSession } from "@/lib/v2-api";

export function followUpRoute(
  view: ChatHistory | undefined,
  fresh: boolean,
  running: boolean,
  codex: boolean,
  live: boolean,
) {
  if (running) return "defer";
  if (fresh) return "send";
  if (live || view?.live) return "live";
  if (view?.reason === "busy") return "defer";
  if (codex && view?.reason === "codexLocked") return "queue";
  return "send";
}

// Keep clipboard access in the click handler and never pass the text to the launcher.
export async function startWorkbuddyTask(
  draft: string,
  copy: (text: string) => Promise<void>,
  open: () => Promise<number>,
) {
  if (!draft.trim()) return "copyFailed";
  try {
    await copy(draft);
  } catch {
    return "copyFailed";
  }
  try {
    return await open();
  } catch {
    return "workbuddyNewFailed";
  }
}

interface ApprovalThread {
  run?: string;
  autoApprove?: boolean;
  progress?: ChatProgress;
}

export function canAutoApprove(card: DecisionCard) {
  return (card.kind === "command" || card.kind === "files") && card.choices.includes("accept");
}

export function manualCards(thread: ApprovalThread) {
  const cards = thread.run ? thread.progress?.cards : undefined;
  return thread.autoApprove ? cards?.filter(card => !canAutoApprove(card)) : cards;
}

// Each progress update can repeat the entire pending list, including requests
// already sent but not yet acknowledged. Retain IDs only while they are pending.
export function syncApprovals(threads: Record<string, ApprovalThread>, sent: Set<string>,
  approve: (key: string, run: string, id: string) => void) {
  const pending = new Set<string>();
  for (const [key, thread] of Object.entries(threads)) {
    if (!thread.run || !thread.autoApprove) continue;
    for (const card of thread.progress?.cards ?? []) {
      if (!canAutoApprove(card)) continue;
      pending.add(card.id);
      if (!sent.has(card.id)) approve(key, thread.run, card.id);
    }
  }
  return pending;
}

interface Delivery {
  sending?: boolean;
  submittingQueue?: boolean;
  outcome?: string;
  awaitingSince?: number;
}

// A user echo can arrive before the monitor sees the agent start this turn.
export function waitingForReply(thread: Delivery, view: ChatHistory | undefined,
  external: WorkbenchSession | undefined, blocked: boolean) {
  if (thread.sending || thread.submittingQueue) return !thread.outcome;
  const since = thread.awaitingSince;
  if (since == null || blocked || view?.failure) return false;
  if (view?.completedAt && Date.parse(view.completedAt) >= since) return false;
  const tail = view?.messages[view.messages.length - 1];
  if (tail?.role === "assistant" && (tail.at ?? 0) >= since) return false;
  if (external && Date.parse(external.lastActivityAt) >= since) {
    return external.health === "blue" && external.phase === "running";
  }
  return true;
}
