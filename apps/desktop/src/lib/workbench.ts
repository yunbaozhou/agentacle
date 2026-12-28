import type { PageId } from "@/types";
import type { MonitorAgentGroup, RequestScope, WorkbenchSession } from "./v2-api";

export function sessionRows(agent: MonitorAgentGroup, all: WorkbenchSession[] = []) {
  return agent.projects.flatMap((project) => {
    const sessions = all.filter((s) =>
      s.agentId === agent.agentId && s.projectId === project.projectId
    );
    // Snapshot session order comes from a Rust hash map and can change on refresh.
    sessions.sort((a, b) =>
      a.activityAgeSeconds - b.activityAgeSeconds || a.sessionId.localeCompare(b.sessionId)
    );
    const targets: (WorkbenchSession | undefined)[] = sessions.length ? sessions : [undefined];
    return targets.map((session) => ({
      agent, project, session, status: session ?? project,
      key: JSON.stringify([agent.agentId, project.projectId, session?.sessionId]),
    }));
  });
}

export function sessionLabel(id?: string) {
  if (id?.startsWith("cli-session-")) return "PID " + id.split("-")[2];
  return id && id.length > 18 ? id.slice(0, 6) + "…" + id.slice(-8) : id;
}

export interface Destination {
  analysis?: import("./request-analysis").ViewState;
  previous?: Destination;
  scroll?: number;
  page: PageId;
  scope?: RequestScope;
  range?: import("./v2-api").TimeRange;
  createPlan?: boolean;
  createConnection?: boolean;
  section?: "gateway" | "plugins";
}

const pending = "agt.pending-destination";
export function navigate(destination: Destination) {
  window.dispatchEvent(
    new CustomEvent<Destination>("agt:navigate", { detail: destination }),
  );
}

export function openFromWidget(scope?: RequestScope, page: "dashboard" | "providers" = "dashboard") {
  localStorage.setItem(
    pending,
    JSON.stringify({ page, scope, at: Date.now() }),
  );
}

export const widgetDestination = "agt.widget-destination";

export function widgetTarget(agent: Pick<MonitorAgentGroup, "agentId" | "health">, sessions: WorkbenchSession[] = []) {
  return sessions.filter(s => s.agentId === agent.agentId).sort((a,b) =>
    Number(b.health === agent.health) - Number(a.health === agent.health) ||
    a.activityAgeSeconds - b.activityAgeSeconds || a.sessionId.localeCompare(b.sessionId)
  )[0];
}

export function receiveNavigation(onOpen: (destination: Destination) => void) {
  const read = () => {
    const value = localStorage.getItem(pending);
    if (!value) return;
    localStorage.removeItem(pending);
    try {
      const { page, scope, at } = JSON.parse(value);
      if ((page === "dashboard" || page === "providers") && Date.now() - at < 60_000 && (scope == null || typeof scope.agentId === "string")) {
        onOpen({ page, scope });
      }
    } catch {
      /* Discard an incomplete navigation from a closed window. */
    }
  };
  const local = (e: Event) => onOpen((e as CustomEvent<Destination>).detail);
  window.addEventListener("storage", read);
  window.addEventListener("agt:navigate", local);
  read();
  return () => {
    window.removeEventListener("storage", read);
    window.removeEventListener("agt:navigate", local);
  };
}

export function diagnosticKey(code?: number | null) {
  if (code === 401 || code === 403) return "wb.auth";
  if (code === 429) return "wb.quota";
  if (!code || code >= 500) return "wb.network";
  if (code >= 400) return "wb.request";
  return "wb.ok";
}
