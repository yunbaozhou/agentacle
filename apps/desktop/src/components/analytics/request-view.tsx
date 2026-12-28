import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ArrowLeft, RefreshCw, SlidersHorizontal } from "lucide-react";
import { PageHeader } from "@/components/layout/page-header";
import { v2Api } from "@/lib/v2-api";
import { navigate, sessionLabel, type Destination } from "@/lib/workbench";
import { dateKey, dates, enrich, sessionTitleKey, dimensions, groupRows, matches, scopeFilters, issues, stats,
  type Dimension, type Filters, type Links, type ViewState, type Row } from "@/lib/request-analysis";
import { Cost, sumCosts } from "./usage-cost";
import "./request-view.css";

const linkKey = "agt.project-links.v1";
export function useRequests(page:"analytics"|"logs", target?:Destination) {
  const {t} = useTranslation();
  const label = (k:string)=>t("analysis."+k);
  const [view, set] = useState<ViewState>(()=>target?.analysis ?? {
    tab:page==="logs"?"trace":"overview", period:target?.range ?? (target?.scope?"all":"7days"),
    filters:scopeFilters(target?.scope), start:dateKey(new Date()), end:dateKey(new Date()),
    group:"agent", sort:"count", mode:"auto", metric:"measured", page:1,
  });
  const [advanced,setAdvanced]=useState(!!(view.filters.session||view.filters.provider||view.filters.runtime||view.filters.source||view.filters.issue));
  const [links,setLinks] = useState<Links>(()=>{
    try {return JSON.parse(localStorage.getItem(linkKey) || "{}") || {}} catch {return {}}
  });
  const [saveError,setError] = useState(false);
  function link(key:string,project:string) {
    if (!key) return;
    const next={...links};
    if (project.trim()) next[key]=project.trim();
    else delete next[key];
    try {localStorage.setItem(linkKey,JSON.stringify(next));setLinks(next);setError(false)}
    catch {setError(true)}
  }
  const [aliases,setAliases]=useState<Links>(()=>{
    try {return JSON.parse(localStorage.getItem("agt.session-names.v1") || "{}") || {}} catch {return {}}
  });
  function rename(key:string,value:string) {
    const next={...aliases};
    if (value.trim()) next[key]=value.trim();
    else delete next[key];
    try {localStorage.setItem("agt.session-names.v1",JSON.stringify(next));setAliases(next);setError(false)}
    catch {setError(true)}
  }
  const range=dates(view.period,view.start,view.end);
  const invalid=view.period==="custom" && (!view.start || !view.end || view.start>view.end);
  const query=useQuery({
    queryKey:["request-analysis",range,new Date().getTimezoneOffset()],
    enabled:!invalid && !["operations","sessions"].includes(view.tab),
    queryFn:()=>v2Api.listRequestLogs({...range,limit:-1,tzOffset:new Date().getTimezoneOffset()}),
    refetchInterval:page==="logs"?10000:30000, gcTime:60000,
  });
  const sessionQuery=useQuery({
    queryKey:["trace-sessions"],
    queryFn:()=>v2Api.listTraceSessions(),
    enabled:page==="analytics",
    staleTime:30000,
    refetchInterval:page==="analytics"?30000:false,
  });
  const sessionDescriptions=useMemo(()=>new Map(
    (sessionQuery.data??[]).map(s=>[
      sessionTitleKey(s.agentId,s.sessionId),
      {title:s.title,projectName:s.projectName},
    ]),
  ),[sessionQuery.data]);
  const all=useMemo(()=>query.data?.map(r=>enrich(r,links,sessionDescriptions))??[],
    [query.data,links,sessionDescriptions]);
  const titles=useMemo(()=>{
    const result=new Map<string,string>();
    for(const x of all) if(x.key && x.title && !result.has(x.key)) result.set(x.key,x.title);
    return result;
  },[all]);
  const rows=useMemo(()=>all.filter(x=>matches(x,view.filters) ||
    (view.filters.search && (aliases[x.session]||titles.get(x.key))?.toLowerCase().includes(view.filters.search.toLowerCase()) &&
    matches(x,{...view.filters,search:undefined}))),[all,view.filters,aliases,titles]);
  const f=view.filters;
  function update(changes:Partial<ViewState>) {set(v=>({...v,page:1,...changes}))}
  function filter(changes:Filters) {update({filters:{...f,...changes}})}
  function go(dest:"logs"|"analytics", filters:Filters={},group=view.group) {
    const next={...view,filters:{...f,...filters},tab:dest==="logs"?"trace":"details",group,page:1,mode:dest==="logs" && filters.session ? "request":"auto"};
    if(dest===page){if(filters.issue||filters.source||filters.session)setAdvanced(true);set(next);return}
    navigate({page:dest,analysis:next,previous:{
      page,analysis:view,scroll:document.querySelector("main")?.scrollTop,
      previous:target?.previous ? {...target.previous,previous:undefined} : undefined,
    }});
  }
  const scroll=useRef(target?.scroll);
  useEffect(()=>{
    if(!query.isPending && scroll.current!=null){
      const main=document.querySelector("main");
      if(main)main.scrollTop=scroll.current;
      scroll.current=undefined;
    }
  },[query.isPending]);
  function name(x:Row,d:Dimension) {
    const a=x.r.agentName||x.agent;
    if(d==="agent")return a;
    if(d==="project")return x.linked ? x.r.projectName || x.linked : a+" · "+label("unlinked");
    if(d==="session") {
      const alias=aliases[x.session];
      if(!x.key) return (alias||a+" · "+x.model)+" · "+x.slot.slice(5);
      const id=x.r.sessionId && !x.r.sessionId.startsWith("gateway-session-") && x.r.trace?.identity!=="conversation" ? x.r.sessionId : x.r.conversationId||x.r.sessionId||"";
      return (alias||titles.get(x.key)||a+" · "+label("session"))+" · "+sessionLabel(id);
    }
    if(d==="runtime")return x.r.runtimeName||(x.runtime==="—"?label("noPlan"):x.runtime);
    if(d==="provider")return x.r.providerName ? x.r.providerName+" · "+x.provider.slice(0,6) : x.provider;
    return x.model;
  }
  function sessionContext(x:Row) {
    return [x.r.agentName||x.agent,x.sessionProjectName||x.linked||label("unlinked")]
      .join(" · ");
  }
  const groups=useMemo(()=>dimensions.map(d=>({d,items:groupRows(all,x=>x[d])})),[all]);
  const previous=target?.previous;
  const extra=["session","provider","runtime","source","issue"] as const;
  const selected=extra.filter(k=>f[k]).length;
  const more=advanced;
  const reset=()=>update({filters:{},period:"all"});
  const header=<>
    <PageHeader title={t(page)}>
      {previous && <button className="rv-action" onClick={()=>navigate(previous)}><ArrowLeft size={14}/>{t(previous.page)}</button>}
      {!previous && target?.scope && <button className="rv-action" onClick={()=>navigate({page:"dashboard",scope:target.scope})}>← {t("dashboard")}</button>}
      {!["operations","sessions"].includes(view.tab) && <button className="rv-action" disabled={invalid || query.isFetching} onClick={()=>void query.refetch()}>
        <RefreshCw size={13} className={query.isFetching?"animate-spin":""}/>{label("refresh")}</button>}
    </PageHeader>
    <div className="rd-tabs">{(page==="logs"?["trace","sessions","anomalies","operations"]:["overview","details","context"]).map(k=>
      <button key={k} aria-pressed={view.tab===k} onClick={()=>update({tab:k})}>{label(k)}</button>)}</div>
    {!["operations","sessions"].includes(view.tab) && <>
      <div className="rd-tools rv-tools">
        <select aria-label={label("period")} value={view.period} onChange={e=>update({period:e.target.value as ViewState["period"],filters:{...f,bucket:undefined}})}>
          {["today","yesterday","7days","30days","all","custom"].map(k=><option value={k} key={k}>{label(k)}</option>)}
        </select>
        {view.period==="custom" && (["start","end"] as const).map(k=><input type="date" key={k} value={view[k]} aria-label={label(k)} onChange={e=>update({[k]:e.target.value,filters:{...f,bucket:undefined}})}/>)}
        {groups.filter(({d})=>more||["agent","project","model"].includes(d)).map(({d,items})=><select aria-label={label(d)} key={d} className={f[d]?"rv-active":""} value={f[d]||""} onChange={e=>filter({[d]:e.target.value})}>
          <option value="">{label(d)}</option>
          {f[d] && !items.some(g=>g.id===f[d]) && <option value={f[d]}>{d==="session"?label("session"):f[d]}</option>}
          {items.map(g=>{
            const optionName=name(g.items[0],d);
            const text=d==="session"?optionName+" · "+sessionContext(g.items[0]):optionName;
            return <option key={g.id} value={g.id} title={text}>{d==="session" && !g.items[0].key ? label("slot")+" · ":""}{text}</option>;
          })}
        </select>)}
        {(["status","source","issue"] as const).filter(k=>more||k==="status").map(k=><select key={k} value={f[k]||""} aria-label={label(k)} onChange={e=>filter({[k]:e.target.value})}>
          <option value="">{label(k)}</option>
          {(k==="status"?["success","failed"]:k==="source"?["reported","estimated","missing","legacy"]:Object.keys(issues)).map(v=>
            <option key={v} value={v}>{label(v)}</option>)}
        </select>)}
        <button className="rv-action" aria-expanded={more} onClick={()=>setAdvanced(!advanced)}><SlidersHorizontal size={13}/>{label("more")}{selected?" · "+selected:""}</button>
        <input type="search" placeholder={label("search")} aria-label={label("search")} value={f.search||""} onChange={e=>filter({search:e.target.value})}/>
        {(["rawSession","bucket","code"] as const).map(k=>f[k] && <button key={k} className="rv-action" onClick={()=>filter({[k]:undefined})}>{f[k]} ×</button>)}
        {Object.values(f).some(Boolean) && <button className="text-primary" onClick={()=>update({filters:{}})}>{t("deck.clear")}</button>}
      </div>
      {saveError && <p role="alert">{label("saveError")}</p>}
    </>}
  </>;
  const empty=invalid?label("invalid"):query.isError?t("wb.failed"):query.isPending?t("loading"):!rows.length?(all.length?t("deck.none"):label("noData")):null;
  return {view,update,filter,go,rows,all,name,sessionContext,label,link,rename,aliases,header,empty:empty && <div className="rd-panel rd-empty">
    {empty}
    {!invalid && !query.isPending && !query.isError && (all.length?
      <button className="rv-action" onClick={()=>update({filters:{}})}>{t("deck.clear")}</button>:
      view.period!=="all" && <button className="rv-action" onClick={reset}>{label("showAll")}</button>)}
  </div>};
}
export type Requests=ReturnType<typeof useRequests>;
export const num=(n?:number|null)=>n==null?"—":n.toLocaleString();
export const pct=(n:number,d:number)=>d?(100*n/d).toFixed(1)+"%":"—";
export const ms=(n?:number|null)=>n==null?"—":num(n)+" ms";
export function Summary({q,usage=false}:{q:Requests;usage?:boolean}) {
  const {rows,label:l,go}=q;
  const s=stats(rows);
  const tiles=usage?[
    [l("count"),num(s.count),l("success")+" "+pct(s.count-s.failed,s.count),{}],
    [l("measured"),s.reported?num(s.measured):"—",l("estimate")+" "+num(s.estimate),{source:"reported"}],
    [l("cost"),<Cost cost={sumCosts(rows.map(x=>x.r))}/>,l("priced")+" "+pct(rows.filter(x=>x.r.cost.priced).length,s.count),{}],
    [l("coverage"),pct(s.reported,s.count),l("reported")+" "+s.reported+" / "+s.count,{source:"reported"}],
  ] as const:[
    [l("count"),num(s.count),l("success")+" "+pct(s.count-s.failed,s.count),{}],
    [l("failed"),num(s.failed),l("failure")+" "+pct(s.failed,s.count),{status:"failed"}],
    [l("slow"),num(s.slow),"P95 · "+ms(s.p95),{issue:"slow"}],
    [l("estimated"),num(rows.filter(issues.estimated).length),l("coverage")+" "+pct(s.reported,s.count),{source:"estimated"}],
  ] as const;
  return <div className="rd-panel rv-summary">{tiles.map(([title,value,note,scope])=>
    <button key={title} onClick={()=>go("logs",scope)}><span>{title}</span><strong>{value}</strong><span>{note}</span></button>)}</div>
}
export function Pager({q,total,size}:{q:Requests;total:number;size:number}) {
  const pages=Math.ceil(total/size), page=Math.min(q.view.page,pages);
  return pages>1?<div className="flex items-center justify-end gap-3 py-2">
    <button className="rv-action" disabled={page<=1} onClick={()=>q.update({page:page-1})}>‹</button>
    {page} / {pages} · {num(total)}
    <button className="rv-action" disabled={page>=pages} onClick={()=>q.update({page:page+1})}>›</button>
  </div>:null;
}
