import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ChevronLeft, ChevronRight, RefreshCw, TriangleAlert } from "lucide-react";
import { Sheet, SheetContent, SheetDescription, SheetTitle } from "@/components/ui/sheet";
import { v2Api, type RequestLog } from "@/lib/v2-api";
import { sessionLabel } from "@/lib/workbench";
import { elapsed, findings, gatewayTurns, modelSummary, usageTotals, type TraceSession, type Turn, type Step } from "@/lib/session-trace";
import { num, pct, ms } from "../analytics/request-view";
import { Cost, sumCosts } from "../analytics/usage-cost";
import "./session-trace.css";

const agents: Record<string,string> = {codex:"Codex", claude:"Claude Code", workbuddy:"WorkBuddy", "deepseek-harness":"DeepSeek Harness"};
function duration(n?: number | null) {
  if (n == null) return "—";
  if (n < 1000) return ms(n);
  return n < 60000 ? (n/1000).toFixed(1)+" s" : Math.floor(n/60000)+"m "+Math.floor(n%60000/1000)+"s";
}
function time(n:number) {
  return new Date(n).toLocaleTimeString([], {hour12:false});
}
function sessionName(s:TraceSession) {
  return s.title || s.projectName || sessionLabel(s.sessionId);
}

export function TraceSessions() {
  const {t}=useTranslation();
  const query=useQuery({queryKey:["trace-sessions"],queryFn:()=>v2Api.listTraceSessions(),refetchInterval:30000});
  const [selected,select]=useState<TraceSession>();
  const [agent,filter]=useState("");
  const [search,setSearch]=useState("");
  const rows=(query.data??[]).filter(s=>(!agent || agent===s.agentId) &&
    [s.projectName,s.sessionId,s.title,agents[s.agentId]].join(" ").toLowerCase().includes(search.trim().toLowerCase()));
  return <>
    <div className="rd-tools">
      <select aria-label={t("agents")} value={agent} onChange={e=>filter(e.target.value)}>
        <option value="">{t("deck.allAgents")}</option>
        {Object.entries(agents).map(([id,name])=><option value={id} key={id}>{name}</option>)}
      </select>
      <input type="search" placeholder={t("analysis.search")} aria-label={t("analysis.search")} value={search} onChange={e=>setSearch(e.target.value)}/>
      <button className="rv-action ml-auto" disabled={query.isFetching} onClick={()=>void query.refetch()}>
        <RefreshCw size={13} className={query.isFetching?"animate-spin":""}/>{t("analysis.refresh")}
      </button>
    </div>
    <p className="rv-note">{t("traceView.scope")}</p>
    <section className="rd-panel">
      {query.isError ? <p role="alert">{t("wb.failed")}</p> : query.isPending ? t("loading") :
        !rows.length ? t(query.data?.length?"deck.none":"traceView.empty") : rows.map(s=>
        <button className="rv-row text-left" key={JSON.stringify([s.agentId,s.projectId,s.sessionId])} onClick={()=>select(s)}>
          <span className="w-24 shrink-0">{agents[s.agentId]}</span>
          <span className="min-w-0 flex-1"><b className="block truncate">{sessionName(s)}</b>
            <small className="block truncate">{sessionLabel(s.sessionId)}</small>
          </span>
          <small>{new Date(s.lastActivityAt).toLocaleString()}</small>
          <span className="rv-link">{t("traceView.open")} ›</span>
        </button>)}
    </section>
    {selected && <SessionTrace session={selected} close={()=>select(undefined)}/>}
  </>;
}

interface Props {
  fromChat?: boolean;
  focusAt?: number;
  session?: TraceSession;
  requests?: RequestLog[];
  title?: string;
  close: ()=>void;
}
export function SessionTrace({session,requests,title,close,fromChat,focusAt}:Props) {
  const {t}=useTranslation();
  const [preferGateway,setGateway]=useState(!session);
  const scope=session && {agentId:session.agentId,projectId:session.projectId,sessionId:session.sessionId};
  const logs=useQuery({
    queryKey:["trace-requests",scope,fromChat],enabled:!!session,
    queryFn:()=>fromChat ? v2Api.chatTraceLogs(scope!) :
      v2Api.listRequestLogs({scope:session && {agentId:session.agentId,sessionId:session.sessionId},limit:-1}),retry:false,refetchInterval:10000,gcTime:0,
  });
  const hasLogs=!!(requests?.length || logs.data?.length);
  const local=useQuery({
    queryKey:["session-trace",scope],enabled:!!session,queryFn:()=>v2Api.sessionTrace(session!),
    retry:false,refetchInterval:preferGateway && hasLogs?false:10000,gcTime:0,
  });
  const hasLocal=!!local.data?.turns.length;
  const gateway=hasLogs && (preferGateway || (!local.isPending && !hasLocal));
  const turns=useMemo(()=>gateway ? gatewayTurns(requests??logs.data??[]) : local.data?.turns??[],
    [gateway,requests,logs.data,local.data]);
  const loading=!!session && (local.isPending || (!turns.length && logs.isPending));
  return <Sheet open onOpenChange={open=>{if(!open)close()}}>
    <SheetContent className="rv trace-view max-w-[960px] gap-0 p-0 overflow-hidden">
      <header className="tv-header">
        <div className="flex items-center gap-3">
          <SheetTitle>{t("analysis.sessions")}</SheetTitle>
          {session && <button className="rv-action" aria-label={t("analysis.refresh")} disabled={local.isFetching||logs.isFetching}
            onClick={()=>{void local.refetch();void logs.refetch()}}><RefreshCw size={13} className={local.isFetching||logs.isFetching?"animate-spin":""}/></button>}
          {hasLocal && hasLogs && <div className="tv-sources ml-auto">
            <button aria-pressed={!gateway} onClick={()=>setGateway(false)}>{t("traceView.local")}</button>
            <button aria-pressed={gateway} onClick={()=>setGateway(true)}>Gateway</button>
          </div>}
        </div>
        <SheetDescription className="truncate text-xs">{session ? [agents[session.agentId],sessionName(session),sessionLabel(session.sessionId)].join(" · ") : title}</SheetDescription>
        {(local.isError||logs.isError) && <small role="alert">{t("traceView.unavailable")} · {local.isError?t("traceView.local"):"Gateway"}</small>}
        {!gateway && local.data?.partial && <small role="alert">{t("traceView.partial")}</small>}
      </header>
      {loading ? <div className="rd-empty">{t("loading")}</div> : !turns.length ?
        <div className="rd-empty">{t("traceView.empty")}</div> :
        <TraceBody key={String(gateway)} turns={turns} gateway={gateway} focusAt={focusAt}/>}
    </SheetContent>
  </Sheet>;
}

function TraceBody({turns,gateway,focusAt}:{turns:Turn[];gateway:boolean;focusAt?:number}) {
  const {t}=useTranslation();
  const [picked,pick]=useState<number>();
  const [tab,setTab]=useState("timeline");
  const [jump,setJump]=useState<number>();
  const [all,setAll]=useState(false);
  const focused = useMemo(() => {
    if (focusAt == null) return turns.length - 1;
    const distance = (r: Turn) => Math.max(r.start - focusAt, focusAt - r.end, 0);
    return turns.reduce((best, r, i) => distance(r) <= distance(turns[best]) ? i : best, 0);
  }, [focusAt, turns]);
  const current=picked==null ? focused : Math.min(picked,turns.length-1);
  const turn=turns[current];
  const steps=turn.steps;
  const info=useMemo(()=>turns.map(turn=>({duration:turn.end-turn.start,issues:findings(turn)})),[turns]);
  const peak=info.reduce((n,r)=>Math.max(n,r.duration),1);
  const issues=info[current].issues;
  const byStep=useMemo(()=>{
    const map=new Map<number,typeof issues>();
    for(const issue of issues) map.set(issue.index,[...(map.get(issue.index)??[]),issue]);
    return map;
  },[issues]);
  // Keep original indices for issue links and full steps for usage totals.
  const timeline = useMemo(() => {
    const rows = steps.map((step,index)=>({step,index}));
    const visible = rows.filter(({step,index}) =>
      step.kind !== "model" || step.end != null || step.request || byStep.has(index));
    return visible.length ? visible : rows;
  },[steps,byStep]);
  const active=useRef<HTMLButtonElement>(null);
  const body=useRef<HTMLDivElement>(null);
  const target=useRef<HTMLDetailsElement>(null);
  const bar=useRef<HTMLButtonElement>(null);
  useEffect(()=>{
    active.current?.scrollIntoView({block:"nearest"});
    bar.current?.scrollIntoView({block:"nearest",inline:"nearest"});
  },[current]);
  useEffect(()=>{
    if(jump!=null && target.current){
      target.current.open=true;
      target.current.focus();
      target.current.scrollIntoView({block:"center"});
    }else body.current?.scrollTo(0,0);
  },[current,tab,jump]);
  const select=(i:number)=>{pick(i);setJump(undefined)};
  const label=(i:number)=>t("analysis.turn")+" "+(i+1);
  const model=useMemo(()=>modelSummary(steps),[steps]);
  const modelNames=model.names.join(" / ");
  const tiles:[string,number|null][]=[
    ["span",info[current].duration || (steps.length>1?0:null)],
    ["model",model.duration],["tool",elapsed(steps,"tool")],["wait",elapsed(steps,"wait")],
  ];
  const toolName=(s:Step)=>s.name||t("traceView."+s.kind);
  const actions=(s:Step)=>s.actions?.map(key=>t("traceView.actions."+key)) ?? [];
  const name=(s:Step)=>actions(s)[0]||toolName(s);
  return <div className="tv-layout">
    <aside aria-label={t("analysis.turn")}>
      {turns.map((r,i)=><button key={i} ref={i===current?active:null} aria-pressed={current===i} onClick={()=>select(i)}>
        <span>{label(i)} {info[i].issues.length>0 && <i className="tv-dot"/>}</span>
        <span>{duration(info[i].duration||null)}</span>
        {r.preview && <span className="tv-snippet" title={r.preview}>{r.preview}</span>}
        <small>{new Date(r.start).toLocaleString()}</small>
      </button>)}
    </aside>
    <div className="tv-main">
      <div className="rv-line">
        <div className="rv-switch">
          <button aria-label={t("traceView.prev")} disabled={!current} onClick={()=>select(current-1)}><ChevronLeft size={14}/></button>
          <b>{label(current)} / {turns.length}</b>
          <button aria-label={t("traceView.next")} disabled={current===turns.length-1} onClick={()=>select(current+1)}><ChevronRight size={14}/></button>
        </div>
        <small>{time(turn.start)} – {time(turn.end)} · {timeline.length} {t("traceView.steps")}</small>
      </div>
      {turns.length>1 && <div className="tv-bars">{info.map((item,i)=><button key={i} title={label(i)+" · "+duration(item.duration||null)}
        ref={i===current?bar:null} aria-pressed={i===current} aria-label={label(i)} onClick={()=>select(i)}>
        <span style={{height:Math.max(7,item.duration/peak*100)+"%"}}/>
      </button>)}</div>}
      <div className="tv-metrics">{tiles.map(([key,value])=><div key={key}>
        <small className="block truncate" title={key==="model"?modelNames:undefined}>
          {t("traceView."+key)}{key==="model" && modelNames && " · "+modelNames}
        </small>
        <b>{key==="model" && value==null
          ? model.count ? t("traceView.events",{count:model.count}) : t("traceView.noModel")
          : duration(value)}</b>
      </div>)}</div>
      <small>{t(gateway?"traceView.gatewayNote":"traceView.localNote")}</small>
      <div className="rd-tabs">{["timeline","usage","issues"].map(k=>
        <button key={k} aria-pressed={tab===k} onClick={()=>{setTab(k);setJump(undefined)}}>
          {t("traceView."+k)}{k==="issues"?" · "+issues.length:""}
        </button>)}</div>
      <div key={current} className="tv-body" ref={body}>
        {tab==="timeline" && <>
          <div className="tv-grid tv-axis">
            <small>{t("traceView.step")}</small>
            <small className="flex justify-between">{[0,.5,1].map(f=><span key={f}>{duration(info[current].duration*f)}</span>)}</small>
            <small>{t("analysis.duration")}</small>
          </div>
          {!steps.length && <p className="rd-empty">{t("traceView.empty")}</p>}
          {timeline.map(({step:s,index:i},position)=>{
            const span=Math.max(1,info[current].duration);
            const length=s.end!=null?s.end-s.at:null;
            const flags=byStep.get(i)??[];
            const labels=actions(s);
            const description=labels.join(" · ");
            return <details key={i} tabIndex={-1} ref={jump===i?target:null} className={jump===i?"tv-focus":""}>
              <summary className="tv-grid">
                <span className="flex items-center gap-2"><small>{position+1}</small>
                  <span className="truncate" title={description||toolName(s)}>{labels[0]||toolName(s)}</span>
                  {labels.length>1 && <small className="shrink-0" title={description}>+{labels.length-1}</small>}
                  {flags.length>0 && <TriangleAlert size={13} className="tv-alert shrink-0" aria-label={t("traceView.issues")}/>}
                </span>
                <span className="tv-track"><i className={"tv-"+s.kind} style={{left:Math.max(0,(s.at-turn.start)/span*100)+"%",width:(length??0)/span*100+"%"}}/></span>
                <span>{s.kind==="model" && length==null ? <time title={new Date(s.at).toLocaleString()} dateTime={new Date(s.at).toISOString()}>@ {time(s.at)}</time> : duration(length)}</span>
              </summary>
              <div className="tv-detail">
                {description && <p className="font-medium">{description}</p>}
                <p>{t("traceView."+s.kind)}{s.name && " · "+s.name} · {time(s.at)}{s.end!=null && " – "+time(s.end)}</p>
                {s.exit!=null && <p>{t("traceView.exit")} {s.exit}</p>}
                {s.request && <p>{s.request.providerName} · HTTP {s.request.statusCode??"—"} · {t("analysis.first")} {ms(s.request.trace?.firstChunkMs)} · {t("analysis.recorded")} {ms(s.request.durationMs)} · {t("analysis."+s.request.usageSource)}</p>}
                {s.usage && <p>{t("traceView.input")} {num(s.usage.input)} · {t("analysis.output")} {num(s.usage.output)} · {t("analysis.read")} {num(s.usage.read)}</p>}
                {flags.map(f=><p key={f.code} className="tv-alert">{t("traceView."+f.code)}</p>)}
              </div>
            </details>
          })}
        </>}
        {tab==="usage" && <Usage turns={turns} turn={turn} all={all} setAll={setAll}/>}
        {tab==="issues" && <>
          <p className="rv-note my-3">{t("traceView.rules")}</p>
          {!issues.length && <p className="rd-empty">{t("traceView.clean")}</p>}
          {issues.map(({code,index})=><button key={code+index} className="rv-row text-left" onClick={()=>{setJump(index);setTab("timeline")}}>
            <TriangleAlert className="tv-alert shrink-0" size={15}/>
            <span className="min-w-0 flex-1">{t("traceView."+code)}
              <small className="block truncate">#{timeline.findIndex(row=>row.index===index)+1} · {name(steps[index])} · {time(steps[index].at)}</small>
            </span>
            <span className="rv-link">{t("traceView.jump")} ›</span>
          </button>)}
        </>}
      </div>
    </div>
  </div>;
}

function Usage({turns,turn,all,setAll}:{turns:Turn[];turn:Turn;all:boolean;setAll:(v:boolean)=>void}) {
  const {t}=useTranslation();
  const scope=all?turns:[turn];
  const steps=scope.flatMap(r=>r.steps).filter(s=>s.kind==="model");
  const u=usageTotals(steps);
  const requests=steps.flatMap(s=>s.request?[s.request]:[]);
  const latest=scope[scope.length-1];
  const models=new Map<string,Step[]>(), purposes=new Map<string,Step[]>();
  for (const step of steps) {
    const model=[step.request?.providerName,step.name||t("unknown")].filter(Boolean).join(" / ");
    const purpose=step.purpose||"unclassified";
    for (const [map,key] of [[models,model],[purposes,purpose]] as const) {
      if (!map.has(key)) map.set(key,[]);
      map.get(key)!.push(step);
    }
  }
  const estimate=requests.filter(r=>r.usageSource==="estimated").reduce((n,r)=>n+(r.estimatedInputTokens??0)+(r.estimatedOutputTokens??0),0);
  return <div className="space-y-4 pt-3">
    <div className="rv-line">
      <div className="rv-switch">
        <button aria-pressed={!all} onClick={()=>setAll(false)}>{t("traceView.current")}</button>
        <button aria-pressed={all} onClick={()=>setAll(true)}>{t("traceView.all")}</button>
      </div>
      <small>{t("traceView.samples")} {u.count} / {steps.length}</small>
    </div>
    <div className="tv-metrics">
      <div><small>{t("traceView.input")}</small><b>{num(u.input)}</b></div>
      <div><small>{t("analysis.output")}</small><b>{num(u.output)}</b></div>
      <div><small>{t("traceView.hit")}</small><b>{u.read!=null && u.input?pct(u.read,u.input):"—"}</b></div>
    </div>
    {!!requests.length && <div className="rv-line"><span>{t("analysis.cost")}</span><Cost cost={sumCosts(requests)}/>
      {estimate>0 && <span>{t("analysis.estimate")} {num(estimate)}</span>}
    </div>}
    {!u.count ? <p className="rv-note">{t("traceView.noUsage")}</p> : <>
      <h3>{t("traceView.purpose")}</h3>
      {Array.from(purposes,([key,items])=>{
        const part=usageTotals(items);
        return <div key={key} className="tv-purpose">
          {t("traceView."+key)}<span>{part.count?num(part.total):"—"}</span>
          <div><i style={{width:pct(part.total,u.total||1)}}/></div>
        </div>;
      })}
      <div className="overflow-x-auto"><table className="rv-table"><thead><tr>
        <th>{t("analysis.model")}</th><th>{t("traceView.input")}</th><th>{t("analysis.read")}</th>
        <th>{t("analysis.write")}</th><th>{t("analysis.output")}</th>
      </tr></thead><tbody>
        {Array.from(models,([key,items])=>{
          const row=usageTotals(items);
          return <tr key={key}><td className="max-w-56 truncate" title={key}>{key}</td><td>{num(row.input)}</td>
            <td>{num(row.read)}</td><td>{num(row.write)}</td><td>{num(row.output)}</td></tr>;
        })}
      </tbody></table></div>
    </>}
    <p>{t("traceView.context")} · {num(latest.context)} / {num(latest.window)}</p>
  </div>;
}
