import type { ChatHistory, WorkbenchSession } from "@/lib/v2-api";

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
