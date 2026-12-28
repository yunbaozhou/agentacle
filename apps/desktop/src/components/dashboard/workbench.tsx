import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Layers3, Hourglass, Play, CheckCircle2, Plus, Search, ArrowUpRight, RefreshCw, MessagesSquare,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { useMonitorSnapshotQuery } from "@/lib/query/v2-hooks";
import { v2Api, type MonitorHealth, type RequestScope, type WorkbenchSession } from "@/lib/v2-api";
import { navigate, sessionLabel, sessionRows } from "@/lib/workbench";
import { PageHeader } from "../layout/page-header";
import { TodayUsage } from "./today-usage";
import { SessionTrace } from "../logs/session-trace";
import { getAgentLogo } from "@/lib/agent-logos";

const rank = { amber: 0, red: 1, blue: 2, green: 3, gray: 4 };
const categories = ["all", "attention", "blue", "green"] as const;

export function Workbench({ scope, onChat }: { scope?: RequestScope; onChat: (session: WorkbenchSession | null, create?: boolean) => void }) {
  const { t } = useTranslation();
  const query = useMonitorSnapshotQuery();
  const [selected, select] = useState(scope);
  const selectedButton = useRef<HTMLButtonElement>(null);
  const [filter, setFilter] = useState<string>("all");
  const [term, setTerm] = useState("");
  const [agentId, setAgentId] = useState("");
  const [opening, setOpening] = useState<string>();
  const [trace, setTrace] = useState<WorkbenchSession>();
  useEffect(() => {
    select(scope);
    setFilter("all");
    setTerm("");
    setAgentId(scope?.agentId && !scope.projectId ? scope.agentId : "");
  }, [scope]);

  const rows = (query.data?.agents ?? []).flatMap((agent) =>
    sessionRows(agent, query.data?.sessions)
  ).sort((a, b) =>
    rank[a.status.health] - rank[b.status.health] ||
    (a.status.health === "amber" ? -1 : 1) *
      (a.status.activityAgeSeconds - b.status.activityAgeSeconds) ||
    a.key.localeCompare(b.key)
  );
  const match = (status: { health: MonitorHealth }, tab: string) =>
    tab === "all" || (tab === "attention" ? rank[status.health] < 2 : status.health === tab);
  const filtered = rows.filter(({ agent, project, session }) =>
    (!agentId || agent.agentId === agentId) &&
    [agent.name, project.path, project.name, session?.title, session?.sessionId].join(" ")
      .toLowerCase().includes(term.trim().toLowerCase())
  );
  const visible = filtered.filter((r) => match(r.status, filter));
  const current = visible.find(({ agent, project, session }) =>
    (!selected?.agentId || agent.agentId === selected.agentId) &&
    project.projectId === selected?.projectId &&
    (!selected.sessionId || session?.sessionId === selected.sessionId)
  );
  useEffect(() => {
    selectedButton.current?.scrollIntoView({ block: "nearest" });
  }, [selected, current?.key]);

  async function openSession(key: string, session?: WorkbenchSession) {
    if (opening || !session || session.action === "unavailable") return;
    setOpening(key);
    try {
      if (!(await v2Api.openSession(session))) toast.error(t("wb.openFailed"));
    } catch {
      toast.error(t("wb.openFailed"));
    } finally {
      setOpening(undefined);
    }
  }
  const refresh=()=>query.refetch();
  const icons=[Layers3,Hourglass,Play,CheckCircle2];
  return <section>
    <PageHeader title={t("dashboard")} description={t("chat.subtitle")}>
      <TodayUsage />
      <Button size="sm" variant="outline" onClick={()=>navigate({page:"providers",createConnection:true})}><Plus className="size-4"/>{t("wb.connect")}</Button>
      <Button size="sm" variant="outline" onClick={()=>onChat(null)}><MessagesSquare />{t("chat.title")}</Button>
      <Button size="sm" onClick={()=>onChat(null,true)}><Plus />{t("chat.create")}</Button>
    </PageHeader>
    <div className="rd-states rd-panel">
      {categories.map((tab,i)=>{const Icon=icons[i];return <button key={tab} aria-pressed={filter===tab} onClick={()=>{setFilter(tab);select(undefined)}}>
        <span className={"rd-state-icon rd-"+tab}><Icon size={17}/></span>
        <span>{t("wb."+tab)}</span><b>{query.data?filtered.filter(r=>match(r.status,tab)).length:"—"}</b>
      </button>})}
    </div>
    <div className="rd-tools">
      <label className="rd-search"><Search size={15}/><input aria-label={t("wb.search")} placeholder={t("wb.search")} value={term} onChange={e=>setTerm(e.target.value)}/></label>
      <select className="max-w-40" aria-label={t("agents")} value={agentId} onChange={e=>setAgentId(e.target.value)}>
        <option value="">{t("deck.allAgents")}</option>
        {query.data?.agents.map(a=><option key={a.agentId} value={a.agentId}>{a.name}</option>)}
      </select>
      <button className="ml-auto flex items-center gap-2 text-xs text-muted-foreground" onClick={refresh} aria-label={t("wb.refresh")} title={t("wb.refresh")}>
        {query.data&&new Date(query.data.checkedAt).toLocaleTimeString()} <RefreshCw size={14} className={query.isFetching?"animate-spin":""}/>
      </button>
    </div>
    {query.isError&&<div role="alert" className="mb-3 flex items-center gap-3 text-destructive">{t("wb.stale")}<Button variant="outline" size="sm" onClick={refresh}>{t("wb.refresh")}</Button></div>}
      <div className="rd-panel rd-rows">
        {query.isPending?<div className="rd-empty">{t("loading")}</div>:
        visible.length===0?<div className="rd-empty"><Layers3 size={24}/>{t(rows.length?"wb.none":query.isError?"wb.stale":"wb.empty")}
        {rows.length?<Button variant="outline" onClick={()=>{setTerm("");setFilter("all");setAgentId("")}}>{t("wb.clear")}</Button>:<Button variant="outline" onClick={()=>navigate({page:"help"})}>{t("helpQuickStartTitle")}</Button>}</div>:
        <>
        <div className="rd-project rd-columns">
          <span>{t("wb.conversation")}</span>
          <span className="rd-agent-name">{t("agents")}</span>
          <span>{t("logStatus")}</span>
          <span className="text-right">{t("deck.activity")}</span>
          <span className="text-right">{t("wb.action")}</span>
        </div>
        {visible.map(({ key, agent, project: p, session, status }) => {
          const logo = getAgentLogo(agent.agentId);
          const name = p.name === "__unattributed__" ? t("widgetUnattributedProject") : p.name;
          const id = session?.sessionId;
          const action = session?.action ?? "unavailable";
          const canChat = session && !session.sessionId.startsWith("cli-session-");
          const active = current?.key === key;
          const label = sessionLabel(id);
          return (
            <div className="rd-session-row" key={key}>
            <button
              ref={active ? selectedButton : undefined}
              className="rd-project"
              aria-current={active ? "true" : undefined}
              aria-busy={opening === key}
              disabled={(!canChat && action === "unavailable") || !!opening}
              title={[session?.title, p.path || name, id, !canChat && action === "unavailable" && t("wb.noTarget")].filter(Boolean).join("\n")}
              onClick={() => canChat ? onChat(session) : void openSession(key, session)}
            >
              <span className="min-w-0">
                <span className="flex items-center gap-2">
                  <b className="truncate">{session?.title || name}</b>
                  {label && <span className="font-mono text-xs text-muted-foreground shrink-0" title={id}>{label}</span>}
                </span>
                <span className="block truncate text-xs text-muted-foreground">
                  <span className="rd-agent-small">{agent.name} · </span>
                  {session?.title && name + " · "}{p.path || p.projectId}
                </span>
              </span>
              <span className="rd-agent-name">
                {logo ? <img src={logo} alt="" className="rd-project-logo" /> : <Layers3 size={18} />}
                <span className="truncate">{agent.name}</span>
              </span>
              <span className={"rd-badge rd-" + status.health}>
                {t("widgetPhase." + status.phase, { defaultValue: status.phase })}
              </span>
              <time className="text-right tabular-nums text-muted-foreground">
                {new Date(status.lastActivityAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}
              </time>
              <span className="flex items-center justify-end gap-1 text-xs">
                {canChat ? <><MessagesSquare size={14} />{t("chat.open")}</> : opening === key ? <RefreshCw size={14} className="animate-spin" /> : <>
                  {t(action === "unavailable" ? "wb.unavailableTarget" : "wb." + action)}
                  {action !== "unavailable" && <ArrowUpRight size={14} aria-hidden />}
                </>}
              </span>
            </button>
            {session && ["claude","codex","workbuddy"].includes(session.agentId) &&
              <button className="rd-trace-link" onClick={() => setTrace(session)}
                aria-label={t("analysis.sessions") + " · " + (session.title || label)}>{t("traceView.open")}</button>}
            </div>
          );
        })}
        </>}
      </div>
    {trace && <SessionTrace session={trace} close={() => setTrace(undefined)} />}
    {selected?.projectId&&!current&&!query.isLoading&&<button className="mt-3 text-primary" onClick={()=>navigate({page:"logs",scope:selected})}>{t("wb.stale")} · {t("logs")}</button>}
  </section>
}
