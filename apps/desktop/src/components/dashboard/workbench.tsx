import { useQuery } from "@tanstack/react-query";
import { activityDay, agentNames, currentTaskTitles, recentCompletions, targetKey, taskPriority } from "./work-activity";
import { loadSessions, readKeys, removedKey, traceLabelsKey } from "./session-inventory";
import { Fragment, lazy, Suspense, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Activity, ArrowRight, ArrowUpRight, Cable, CircleCheck, Folder, Inbox } from "lucide-react";
import { toast } from "sonner";
import { useAllProviderInstancesQuery, useMonitorSnapshotQuery } from "@/lib/query/v2-hooks";
import { v2Api, type ChatTarget, type RequestScope } from "@/lib/v2-api";
import { navigate, sessionLabel, sessionRows } from "@/lib/workbench";
import { fingerprint, labelsKey, useSessionAliases } from "@/lib/session-labels";
import { getAgentLogo } from "@/lib/agent-logos";
import { PageHeader } from "../layout/page-header";
const Resources = lazy(() => import("./today-usage").then(module => ({ default: module.Resources })));
const TodayUsage = lazy(() => import("./today-usage").then(module => ({ default: module.TodayUsage })));

export function Workbench({ scope, onChat }: { scope?: RequestScope; onChat: (session?: ChatTarget) => void }) {
  const { t } = useTranslation();
  const [health,setHealth]=useState("");
  const [tab,setTab]=useState<"summary"|"activity"|"resources">("summary");
  return <section className="rd-overview">
    <PageHeader title={t("dashboard")} />
    <div className="rd-tabs">{(["summary","activity","resources"] as const).map(key=>
      <button key={key} aria-pressed={tab===key} onClick={()=>{setHealth("");setTab(key)}}>{t("overview."+key)}</button>)}</div>
    <div className="rd-overview-stack">
      {tab==="resources" ? <Suspense fallback={<div className="rd-empty">{t("loading")}</div>}><Resources/></Suspense> :
        <ActivityPanel key={tab} scope={scope} onChat={onChat} activity={tab==="activity"} health={health} openActivity={(filter="")=>{setHealth(filter);setTab("activity")}}/>}
    </div>
  </section>;
}

function ActivityPanel({scope,onChat,activity,health,openActivity}:{scope?:RequestScope;onChat:(session?:ChatTarget)=>void;activity:boolean;health:string;openActivity:(filter?:string)=>void}) {
  const { t, i18n } = useTranslation();
  const monitor = useMonitorSnapshotQuery("overview");
  const connections = useAllProviderInstancesQuery();
  const [opening, setOpening] = useState<string>();
  const snapshot = monitor.data;
  const aliases=useSessionAliases(snapshot?.sessions);
  const rows = (snapshot?.agents ?? []).flatMap(agent => sessionRows(agent, snapshot?.sessions));
  const attention = rows.filter(({ status }) => status.health === "amber" || status.health === "red")
    .sort((a, b) => Number(b.status.health === "amber") - Number(a.status.health === "amber") ||
      a.status.activityAgeSeconds - b.status.activityAgeSeconds || a.key.localeCompare(b.key));
  const running = rows.filter(({status})=>status.health==="blue");
  const history = useQuery({
    queryKey: ["trace-sessions"], queryFn: () => v2Api.listTraceSessions(), enabled: activity,
    staleTime: 60_000, refetchInterval: activity ? 60_000 : false, retry: false,
  });
  const [labels,setLabels]=useState(new Map<string,string|null>());
  useEffect(()=>{
    if (!activity || !history.data) return;
    let generation=0;
    async function read() {
      const request=++generation;
      const result=new Map<string,string|null>();
      try {
        const refs=JSON.parse(localStorage.getItem(traceLabelsKey)??"{}");
        const names=JSON.parse(localStorage.getItem(labelsKey)??"{}");
        const removed=readKeys(removedKey);
        if(Object.keys(refs).length) await Promise.all((history.data??[]).map(async s=>{
          const key=targetKey(s);
          const token=refs[await fingerprint(key)];
          if(removed.has(token)) result.set(key,null);
          else if(names[token]?.alias) result.set(key,names[token].alias);
        }));
      } catch { /* Native titles remain available without local labels. */ }
      if(generation===request)setLabels(result);
    }
    const changed=(e:StorageEvent)=>{if([removedKey,traceLabelsKey,labelsKey].includes(e.key??""))void read()};
    void read();
    window.addEventListener("storage",changed);
    return ()=>{generation++;window.removeEventListener("storage",changed)};
  },[activity,history.data]);
  const current = [...attention, ...running].sort((a,b) =>
    taskPriority(a.status)-taskPriority(b.status) || a.status.activityAgeSeconds-b.status.activityAgeSeconds);
  const activeTargets = current.flatMap(row => row.session ? [{...row.session,projectId:row.session.traceProjectId??row.session.projectId}] : []);
  const traceTitles = currentTaskTitles(activity ? snapshot?.sessions ?? [] : [], history.data ?? []);
  // A new conversation may appear in the monitor before the next trace refresh.
  const missingTitles = current.filter(({session, key}) =>
    activity && session && !session.sessionId.startsWith("cli-session-") && !aliases.has(key) && !traceTitles.get(key));
  const chat = useQuery({
    queryKey: ["chat-sessions"], queryFn: () => loadSessions(),
    enabled: !history.isPending && missingTitles.length > 0, retry: false,
    refetchInterval: query => !query.state.error && missingTitles.some(({key, project, status}) =>
      status.activityAgeSeconds < 60 && !query.state.data?.some(s => targetKey(s) === key && s.title && s.title !== project.name)
    ) ? 10000 : false,
  });
  const completed = recentCompletions((history.data ?? []).filter(s => labels.get(targetKey(s))!==null), activeTargets);
  const projects = new Map(current.filter(x=>x.project.name!=="__unattributed__")
    .map(x=>[x.session?.traceProjectId||x.project.path||x.project.projectId,x.project.name]));
  const activeCount = projects.size;
  const agents = new Map(current.map(x=>[x.agent.agentId,x.agent.name]));
  for (const s of completed) {
    projects.set(s.projectId, s.projectName||t("widgetUnattributedProject"));
    if (!agents.has(s.agentId)) agents.set(s.agentId,agentNames[s.agentId]??s.agentId);
  }
  const [expanded,setExpanded]=useState(false);
  const [showHistory,setShowHistory]=useState(false);
  const [agentId,setAgent]=useState("");
  const [project,setProject]=useState("");
  const matches=(agent:string,path:string)=>(!agentId||agent===agentId)&&(!project||project===path);
  const visible=activity ? current.filter(row=>
    (!health||row.status.health===health)&&matches(row.agent.agentId,row.session?.traceProjectId||row.project.path||row.project.projectId)) : attention;
  const past=completed.filter(s=>matches(s.agentId,s.projectId));
  const limit=activity?12:3;
  const now=new Date();
  const clock=new Intl.DateTimeFormat(i18n.language,{hour:"2-digit",minute:"2-digit"});
  const date=new Intl.DateTimeFormat(i18n.language,{month:"short",day:"numeric"});
  const age=(seconds:number)=>seconds<60?t("justNow"):seconds<3600?
    t("widgetAgeMinutes",{count:Math.floor(seconds/60)}):t("widgetAgeHours",{count:Math.floor(seconds/3600)});
  const count=(n:number)=>snapshot?n:"—";
  const statusBar=<div className="rd-status-strip">
    <button onClick={()=>openActivity("blue")}><i className="bg-primary"/>{t("wb.blue")} <b>{count(running.length)}</b></button>
    <button onClick={()=>openActivity("amber")}><i className="bg-amber-500"/>{t("overview.waiting")} <b>{count(attention.filter(x=>x.status.health==="amber").length)}</b></button>
    <button onClick={()=>openActivity("red")}><i className="bg-destructive"/>{t("overview.errors")} <b>{count(attention.filter(x=>x.status.health==="red").length)}</b></button>
    <button onClick={()=>openActivity()}>{t("overview.projects")} <b>{count(activeCount)}</b></button>
  </div>;
  return <>
      {!activity ? <Suspense fallback={<div className="rd-panel rd-empty" role="status">{t("todayUsage.loading")}</div>}>
        <TodayUsage>{statusBar}</TodayUsage>
      </Suspense> : <header className="rd-work-head">
        <h2>{t("overview.current")} <small>{count(visible.length)}</small></h2>
        {health&&<button onClick={()=>openActivity()}>{t(health==="blue"?"wb.blue":health==="amber"?"overview.waiting":"overview.errors")} ×</button>}
        <select className="rd-field" aria-label={t("analysis.project")} value={project} onChange={e=>setProject(e.target.value)}>
          <option value="">{t("overview.allProjects")}</option>
          {project&&!projects.has(project)&&<option value={project}>{project}</option>}
          {Array.from(projects,([id,name])=><option key={id} value={id} title={id}>{name}</option>)}
        </select>
        <select className="rd-field" aria-label={t("analysis.agent")} value={agentId} onChange={e=>setAgent(e.target.value)}>
          <option value="">{t("overview.allAgents")}</option>
          {agentId&&!agents.has(agentId)&&<option value={agentId}>{agentNames[agentId]??agentId}</option>}
          {Array.from(agents,([id,name])=><option key={id} value={id}>{name}</option>)}
        </select>
      </header>}
      <section className={"rd-panel rd-inbox"+(activity?" rd-tasks":"")} aria-label={t(activity?"overview.current":"wb.attention")}>
        {!activity&&(!!attention.length||monitor.isError||monitor.isPending)&&<header className="rd-overview-heading">
          <span className="rd-overview-icon"><Inbox size={18} aria-hidden /></span>
          <div><h2 id="rd-inbox-title">{t("wb.attention")}</h2><p>{t("overview.inboxDescription")}</p></div>
          {snapshot && <b className="rd-overview-count">{visible.length}</b>}
        </header>}
        {monitor.isError && <p className="rd-overview-error" role="alert">{t("overview.statusUnavailable")}</p>}
        {monitor.isPending ? <div className="rd-empty" role="status">{t("loading")}</div> :
          visible.length > 0 ? <ul className="rd-inbox-list">{visible.slice(0,expanded?undefined:limit).map(({ key, agent, project, session, status }) => {
            const logo = getAgentLogo(agent.agentId);
            const projectName = project.name === "__unattributed__" ? t("widgetUnattributedProject") : project.name;
            const canChat = session && !session.sessionId.startsWith("cli-session-");
            const canOpen = session && (session.action === "openThread" || session.action === "terminal");
            const target = { agentId: agent.agentId, projectId: project.projectId, sessionId: session?.sessionId };
            const chatTitle = activity && !traceTitles.get(key) && chat.data?.find(s => targetKey(s) === key)?.title;
            const title = aliases.get(key) || traceTitles.get(key) ||
              [chatTitle, session?.title].find(name => name && name !== projectName) ||
              (activity ? sessionLabel(session?.sessionId) || t("analysis.session") : projectName);
            const description = [agent.name, title!==projectName ? projectName : undefined, session?.lastActivityAt ? new Date(session.lastActivityAt).toLocaleString() : undefined].filter(Boolean).join(" · ");
            const primary = scope?.agentId === target.agentId && scope.projectId === target.projectId &&
              (!scope.sessionId || scope.sessionId === target.sessionId);
            async function open() {
              if (canChat) return onChat(session);
              if (!canOpen) return navigate({ page: "logs", scope: target });
              setOpening(key);
              try {
                if (!(await v2Api.openSession(session))) navigate({ page: "logs", scope: target });
              } catch {
                toast.error(t("wb.openFailed"));
              } finally { setOpening(undefined); }
            }
            return <li key={key}>
              <button className="rd-inbox-row" data-highlight={primary || undefined} disabled={opening === key}
                title={[title, project.path || projectName, new Date(status.lastActivityAt).toLocaleString()].join("\n")} onClick={() => void open()}>
                <span className="rd-inbox-agent">{logo ? <img src={logo} className="rd-project-logo" alt="" /> :
                  <Activity size={16} aria-hidden />}</span>
                <span className="rd-inbox-name"><strong>{title}</strong>
                  {activity ? <small>
                    <Folder size={13} aria-hidden />
                    <span className="truncate" title={project.path || projectName}>{projectName}</span>
                    <span className="truncate">{agent.name}</span>
                  </small> : <small>{description}</small>}
                </span>
                <span className={"rd-badge rd-" + status.health}>{t("widgetPhase." + status.phase, { defaultValue: status.phase })}</span>
                {activity&&<time dateTime={status.lastActivityAt} title={new Date(status.lastActivityAt).toLocaleString()}>{age(status.activityAgeSeconds)}</time>}
                <ArrowUpRight size={15} aria-hidden />
              </button>
            </li>;
          })}</ul> : !monitor.isError && <div className="rd-empty rd-inbox-empty">
            <CircleCheck size={17} aria-hidden />
            <strong id="rd-empty-status">{t(activity?(health||project||agentId?"deck.none":"overview.idle"):"overview.clear")}</strong>
          </div>}
        {visible.length>limit&&<button className="rd-overview-link" onClick={()=>setExpanded(!expanded)}>{t(expanded?"overview.less":"overview.all")}</button>}
      </section>
      {activity&&<section className="rd-history">
        <header className="rd-work-head">
          <h2>{t("overview.completed")}</h2>
          {past.length>10&&<button onClick={()=>setShowHistory(!showHistory)}>{t(showHistory?"overview.less":"overview.all")}</button>}
        </header>
        {history.isError&&<p role="alert" className="rd-overview-error">{t("overview.historyError")}</p>}
        {history.isPending?<p role="status">{t("loading")}</p>:!past.length&&!history.isError?<p>{t("overview.noCompleted")}</p>:
          past.slice(0,showHistory?undefined:10).map((s,index)=>{
            const at=new Date(s.lastActivityAt);
            const group=activityDay(at,now);
            const first=!index||activityDay(new Date(past[index-1].lastActivityAt),now)!==group;
            const key=targetKey(s);
            const title=labels.get(key)||s.title||s.projectName||t("analysis.session");
            const agent=agents.get(s.agentId);
            return <Fragment key={key}>
              {first&&<h3>{t(group)}</h3>}
              <button className="rd-history-row" onClick={()=>onChat({agentId:s.agentId,projectId:"trace:"+s.projectId,sessionId:s.sessionId})}
                title={[title,s.projectName,agent,at.toLocaleString()].join("\n")}>
                <time dateTime={s.lastActivityAt}>{group==="overview.earlier"?date.format(at):clock.format(at)}</time>
                <i aria-hidden/><strong className="truncate">{title}</strong>
                <span className="truncate">{title!==s.projectName?s.projectName:""}</span>
                <span className="truncate">{agent}</span>
                <ArrowUpRight size={14} aria-hidden/>
              </button>
            </Fragment>
          })}
      </section>}
        {!activity && connections.isSuccess && !connections.isFetching && connections.data.length === 0 && <section className="rd-panel">
          <header className="rd-overview-heading">
            <span className="rd-overview-icon"><Cable size={18} aria-hidden /></span>
            <div><h2>{t("providers")}</h2><p>{t("overview.noConnections")}</p></div>
          </header>
          <button className="rd-overview-link" onClick={() => navigate({ page: "providers", createConnection: true })}>
            {t("v2AddProvider")}<ArrowRight size={14} aria-hidden />
          </button>
        </section>}
  </>;
}
