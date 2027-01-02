import { useEffect, useState } from "react";
import { useSessionAliases } from "@/lib/session-labels";
import { widgetDestination, widgetTarget, sessionLabel, sessionRows } from "@/lib/workbench";
import { useTranslation } from "react-i18next";
import type { i18n as I18nInstance } from "i18next";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ExternalLink, GripHorizontal, PanelRightClose, X } from "lucide-react";
import {
  v2Api,
  type MonitorAgentGroup,
  type MonitorAttention,
  type MonitorHealth,
  type WorkbenchSession,
} from "@/lib/v2-api";
import {
  useMonitorSnapshotQuery,
  useSetWidgetPreferencesMutation,
  useWidgetPreferencesQuery,
} from "@/lib/query/v2-hooks";
import { cn } from "@/lib/utils";
import { useTheme } from "@/hooks/use-theme";
import { getAgentLogo } from "@/lib/agent-logos";

const healthClass: Record<MonitorHealth, string> = {
  blue: "monitor-lamp-blue",
  green: "monitor-lamp-green",
  amber: "monitor-lamp-amber",
  red: "monitor-lamp-red",
  gray: "monitor-lamp-gray",
};

function lampTarget(agent: Pick<MonitorAgentGroup, "agentId" | "health">, sessions: WorkbenchSession[] | undefined, original: boolean) {
  if (!original || agent.agentId !== "claude") return widgetTarget(agent, sessions);
  const live = sessions?.filter(s => s.action === "terminal" || s.action === "openThread");
  return widgetTarget(agent, live) ?? widgetTarget(agent, sessions?.filter(s => s.action === "resume"));
}

async function openTarget(session: WorkbenchSession, t: I18nInstance["t"]) {
  if (session.agentId !== "deepseek-harness" && localStorage.getItem(widgetDestination) === "agent") {
    if (session.agentId === "claude" && session.action === "resume" &&
        !window.confirm(t("widgetClaudeResume", { id: sessionLabel(session.sessionId) }))) return true;
    return session.action !== "unavailable" && v2Api.openSession(session);
  }
  await v2Api.openChat(session);
  return true;
}

export function MonitorWidgetApp() {
  useTheme();
  const { t, i18n } = useTranslation();
  useWidgetLocaleSync(i18n);
  const { data: preferences } = useWidgetPreferencesQuery();
  const { data: snapshot, isError, isLoading } = useMonitorSnapshotQuery();
  const setPreferences = useSetWidgetPreferencesMutation();
  const [original, setOriginal] = useState(() => localStorage.getItem(widgetDestination) === "agent");
  useEffect(() => {
    const update = (event: StorageEvent) => {
      if (event.key === widgetDestination) setOriginal(event.newValue === "agent");
    };
    window.addEventListener("storage", update);
    return () => window.removeEventListener("storage", update);
  }, []);
  const strip = preferences?.mode === "strip";
  const aliases=useSessionAliases(strip?undefined:snapshot?.sessions);
  const stripHorizontal = useStripOrientation();
  const stripAgents: Array<Pick<MonitorAgentGroup, "agentId" | "name" | "categoryName" | "categoryIconB64" | "health" | "attention">> = snapshot?.agents.length
    ? snapshot.agents
    : [{ agentId: "inactive", name: t("widgetNoActiveTasks"), categoryName: "", categoryIconB64: null, health: "gray", attention: null }];

  useEffect(() => {
    // The optimistic strip can render before Rust has saved the new window mode.
    if (!strip || setPreferences.isPending) return;
    const frame = window.requestAnimationFrame(() => {
      v2Api.syncMonitorWidget().catch(() => {});
    });
    return () => window.cancelAnimationFrame(frame);
  }, [strip, stripAgents.length, setPreferences.isPending]);

  function changeMode(mode: "standard" | "strip") {
    if (preferences) setPreferences.mutate({ ...preferences, mode, position: null });
  }

  if (strip) {
    return (
      <main className={cn("widget-strip", stripHorizontal && "widget-strip-horizontal")} onMouseDown={startWindowDrag}>
        <div className={cn("widget-signal-stack", stripAgents.length === 1 && "widget-signal-stack-single")}>
          {stripAgents.map((agent) => (
            <StatusLamp
              key={agent.agentId}
              agentId={agent.agentId}
              categoryName={agent.categoryName}
              categoryIconB64={agent.categoryIconB64}
              health={agent.health}
              attention={agent.attention}
              title={agent.name}
              size="strip"
              onOpen={agent.agentId === "inactive" ? undefined : async () => {
                const target = lampTarget(agent, snapshot?.sessions, original);
                if (!target || !(await openTarget(target, t).catch(() => false))) changeMode("standard");
              }}
            />
          ))}
        </div>
        <button type="button" className="widget-strip-expand" onClick={() => changeMode("standard")} aria-label={t("widgetExpand")}>
          <PanelRightClose className="h-4 w-4" />
        </button>
      </main>
    );
  }

  return (
    <main className="widget-shell">
      <header className="widget-header">
        <div className="flex h-full flex-1 items-center gap-2" onMouseDown={startWindowDrag}>
        <GripHorizontal className="h-4 w-4 text-muted-foreground/60" />
        <strong className="text-[13px] font-semibold tracking-tight">Agentacle</strong>
        </div>
        <div className="ml-auto flex items-center gap-0.5">
          <button type="button" className="widget-icon-button !w-auto gap-1 px-2 text-xs" onClick={() => changeMode("strip")} aria-label={t("widgetCollapse")} title={t("widgetCollapse")}>
            <PanelRightClose className="h-3.5 w-3.5" />{t("collapseSidebar")}
          </button>
          <button
            className="widget-icon-button"
            onClick={() => preferences && setPreferences.mutate({ ...preferences, enabled: false })}
            disabled={!preferences || setPreferences.isPending}
            aria-label={t("widgetHide")}
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      </header>

      <section className="widget-agent-groups">
        {isLoading ? (
          <WidgetMessage text={t("loading")} />
        ) : isError ? (
          <WidgetMessage text={t("widgetUnavailable")} danger />
        ) : (snapshot?.agents.length ?? 0) === 0 ? (
          <WidgetMessage text={t("widgetNoActiveTasks")} />
        ) : (
          snapshot?.agents.map((agent) => <AgentGroup key={agent.agentId} agent={agent} sessions={snapshot.sessions} aliases={aliases} original={original} />)
        )}
      </section>

      <footer className="widget-footer">
        <span className={cn("h-2 w-2 rounded-full", snapshot?.gatewayRunning ? "bg-emerald-400" : "bg-red-400")} />
        <span className="text-[10px] text-muted-foreground">
          {snapshot?.gatewayRunning ? t("widgetGatewayHealthy") : t("widgetGatewayOffline")}
        </span>
        {snapshot && <span className="ml-auto font-mono text-[10px] text-muted-foreground/70">{formatTokens(snapshot.summary.totalTokens)}</span>}
        <button className="widget-open-button" onClick={() => v2Api.showAgentacle()} aria-label={t("widgetOpenApp")}>
          <ExternalLink className="h-3.5 w-3.5" />
        </button>
      </footer>
      <button
        type="button"
        className="widget-resize-handle"
        onMouseDown={startHeightResize}
        aria-label={t("widgetResizeHeight")}
      >
        <GripHorizontal className="h-3.5 w-3.5" />
      </button>
    </main>
  );
}

function useStripOrientation() {
  const [horizontal, setHorizontal] = useState(() => window.innerWidth > window.innerHeight);

  useEffect(() => {
    const update = () => setHorizontal(window.innerWidth > window.innerHeight);
    window.addEventListener("resize", update);
    update();
    return () => window.removeEventListener("resize", update);
  }, []);

  return horizontal;
}

function AgentGroup({ agent, sessions, original, aliases }: {
  aliases: Map<string,string>;
  original: boolean;
  agent: MonitorAgentGroup;
  sessions?: WorkbenchSession[];
}) {
  const rows = sessionRows(agent, sessions);
  const { t } = useTranslation();
  return (
    <article className="widget-agent-group">
      <div className="widget-agent-head">
        <StatusLamp agentId={agent.agentId} categoryName={agent.categoryName} categoryIconB64={agent.categoryIconB64} health={agent.health} attention={agent.attention} title={agent.name} size="agent"
          onOpen={() => {
            const target = lampTarget(agent, sessions, original);
            if (target) void openTarget(target, t).catch(() => false);
          }} />
        <div className="min-w-0 flex-1">
          <div className="flex items-baseline gap-2">
            <strong className="text-[13px] font-semibold text-foreground">{agent.name}</strong>
            <span className={cn("truncate text-[10px]", phaseTextClass(agent.health))}>{t(`widgetPhase.${agent.phase}`)}</span>
          </div>
        </div>
        <span className="font-mono text-[10px] text-muted-foreground/70">{formatTokens(agent.totalTokens)}</span>
      </div>

      <div className="widget-agent-projects">
        {rows.length ? (
          rows.map((row) => <SessionRow alias={aliases.get(row.key)} key={row.key} row={row} original={original && agent.agentId !== "deepseek-harness"} />)
        ) : (
          <div className="widget-agent-empty">{t("widgetNoAgentProjects")}</div>
        )}
      </div>
    </article>
  );
}

function SessionRow({ row, original, alias }: {
  alias?: string;
  original: boolean;
  row: ReturnType<typeof sessionRows>[number];
}) {
  const { t } = useTranslation();
  const [opening, setOpening] = useState(false);
  const [failed, setFailed] = useState(false);
  const { project, session, status } = row;
  const name = project.name === "__unattributed__" ? t("widgetUnattributedProject") : project.name;
  const title = alias || session?.title || name;
  const unavailable = !session || (original && session.action === "unavailable");
  const action = unavailable ? t("wb.noTarget") : original ? t("wb." + session.action) : t("widgetChat");
  async function open() {
    if (!session || unavailable || opening) return;
    setFailed(false);
    setOpening(true);
    try {
      setFailed(!(await openTarget(session, t)));
    } catch {
      setFailed(true);
    } finally {
      setOpening(false);
    }
  }
  return (
    <>
      <button
        className="widget-project-row"
        disabled={unavailable || opening}
        aria-busy={opening}
        title={[title, project.path, session?.sessionId, action].filter(Boolean).join("\n")}
        onClick={() => void open()}
      >
        <StatusLamp health={status.health} attention={project.health === status.health ? project.attention : null} title={title} size="project" />
        <span className="min-w-0 flex-1 text-left">
          <strong className="block truncate text-[11px] font-medium text-foreground/85">{title}</strong>
          <span className="flex gap-1 text-[10px] text-muted-foreground">
            <span className="truncate">{alias || session?.title ? name : project.path || name}</span>
            {session && <span className="shrink-0">{new Date(session.lastActivityAt).toLocaleTimeString()}</span>}
          </span>
        </span>
        <span className={cn("max-w-[66px] truncate text-right text-[9px]", phaseTextClass(status.health))}>
          {t(`widgetPhase.${status.phase}`, { defaultValue: status.phase })}
        </span>
        <span className="widget-project-age">{unavailable ? t("wb.unavailableTarget") : formatAge(status.activityAgeSeconds, t)}</span>
      </button>
      {failed && <div role="alert" className="px-1 text-[10px] text-destructive">{t("wb.openFailed")}</div>}
    </>
  );
}

function WidgetMessage({ text, danger = false }: { text: string; danger?: boolean }) {
  return <div className={cn("widget-message", danger && "text-red-600 dark:text-red-300")}>{text}</div>;
}

function startWindowDrag(event: React.MouseEvent<HTMLElement>) {
  if (event.button !== 0 || (event.target as HTMLElement).closest("button")) return;
  event.preventDefault();
  getCurrentWindow().startDragging().catch(() => {});
}

function startHeightResize(event: React.MouseEvent<HTMLButtonElement>) {
  if (event.button !== 0) return;
  event.preventDefault();
  event.stopPropagation();
  getCurrentWindow().startResizeDragging("South").catch(() => {});
}

function StatusLamp({
  onOpen,
  agentId,
  categoryName,
  categoryIconB64,
  health,
  attention,
  size,
  title,
}: {
  agentId?: string;
  onOpen?: () => void;
  categoryName?: string;
  categoryIconB64?: string | null;
  health: MonitorHealth;
  attention?: MonitorAttention | null;
  size: "agent" | "project" | "strip";
  title: string;
}) {
  const builtInLogo = size !== "project" && agentId ? getAgentLogo(agentId) : undefined;
  // categoryIconB64 is stored as a full data URL (data:image/...;base64,...)
  // from FileReader.readAsDataURL, so use it directly without re-prefixing.
  const iconSrc = categoryIconB64 || builtInLogo;
  const fallbackLetter = (categoryName || title).charAt(0).toUpperCase() || "?";
  return (
    <span
      role={onOpen ? "button" : "img"}
      tabIndex={onOpen ? 0 : undefined}
      onKeyDown={e => { if (e.key === "Enter" || e.key === " ") onOpen?.(); }}
      onPointerDown={e => {
        if (!onOpen || e.button !== 0) return;
        e.currentTarget.setPointerCapture(e.pointerId);
        const { screenX, screenY } = e;
        const lamp = e.currentTarget;
        const clear = () => {
          lamp.removeEventListener("pointermove", drag);
          lamp.removeEventListener("pointerup", finish);
          lamp.removeEventListener("lostpointercapture", clear);
        };
        const drag = (end: PointerEvent) => {
          if (Math.hypot(screenX - end.screenX, screenY - end.screenY) < 4) return;
          clear();
          lamp.releasePointerCapture(e.pointerId);
          getCurrentWindow().startDragging().catch(() => {});
        };
        const finish = () => { clear(); onOpen(); };
        lamp.addEventListener("pointermove", drag);
        lamp.addEventListener("pointerup", finish);
        lamp.addEventListener("lostpointercapture", clear);
      }}
      onMouseDown={onOpen ? e => e.stopPropagation() : undefined}
      aria-label={title}
      className={cn(
        "monitor-lamp",
        healthClass[health],
        attention && `monitor-lamp-alert-${attention}`,
        size === "agent" ? "h-7 w-7" : size === "strip" ? "h-12 w-12" : "h-3.5 w-3.5 border-2",
      )}
    >
      {iconSrc ? (
        <img
          src={iconSrc}
          alt=""
          className={cn("monitor-lamp-agent-logo", size === "agent" && "monitor-lamp-agent-logo-standard")}
          draggable={false}
        />
      ) : size !== "project" ? (
        <span
          className={cn(
            "monitor-lamp-fallback-letter",
            size === "strip" && "monitor-lamp-fallback-letter-strip",
            size === "agent" && "monitor-lamp-fallback-letter-agent",
          )}
        >
          {fallbackLetter}
        </span>
      ) : null}
    </span>
  );
}

function useWidgetLocaleSync(i18n: I18nInstance) {
  useEffect(() => {
    let disposed = false;

    v2Api.getLocale().then((locale) => {
      if (!disposed && (locale === "zh" || locale === "en" || locale === "ja")) void i18n.changeLanguage(locale);
    }).catch(() => {});

    const unlisten = listen<string>("locale-changed", (event) => {
      if (event.payload === "zh" || event.payload === "en" || event.payload === "ja") void i18n.changeLanguage(event.payload);
    });

    return () => {
      disposed = true;
      unlisten.then((stopListening) => stopListening()).catch(() => {});
    };
  }, [i18n]);
}

function phaseTextClass(health: MonitorHealth) {
  if (health === "blue") return "text-sky-500 dark:text-sky-400";
  if (health === "green") return "text-emerald-600 dark:text-emerald-400";
  if (health === "amber") return "text-amber-600 dark:text-amber-400";
  if (health === "red") return "text-red-600 dark:text-red-400";
  return "text-muted-foreground";
}

function formatTokens(value: number) {
  if (value >= 1_000_000) return `${(value / 1_000_000).toFixed(1)}M`;
  if (value >= 1_000) return `${(value / 1_000).toFixed(1)}k`;
  return String(value);
}

function formatAge(seconds: number, t: (key: string, options?: Record<string, unknown>) => string) {
  if (seconds < 60) return t("widgetAgeSeconds", { count: seconds });
  if (seconds < 3600) return t("widgetAgeMinutes", { count: Math.floor(seconds / 60) });
  return t("widgetAgeHours", { count: Math.floor(seconds / 3600) });
}
