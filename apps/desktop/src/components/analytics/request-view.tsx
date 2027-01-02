import { useEffect, useMemo, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ArrowLeft, Search, RefreshCw, SlidersHorizontal } from "lucide-react";
import { PageHeader } from "@/components/layout/page-header";
import { v2Api, type ChatTarget } from "@/lib/v2-api";
import { useSessionAliases } from "@/lib/session-labels";
import { navigate, type Destination } from "@/lib/workbench";
import { dateKey, dates, enrich, sessionReference, linkKey, projectLinks, sessionTitleKey, dimensions, groupRows, matches, scopeFilters, issues, stats,
  type Dimension, type Filters, type Links, type ViewState, type Row } from "@/lib/request-analysis";
import { Cost, sumCosts } from "./usage-cost";
import "./request-view.css";

export function useRequests(page:"analytics"|"logs", target?:Destination) {
  const {t} = useTranslation();
  const label = (k:string)=>t("analysis."+k);
  const [view, set] = useState<ViewState>(()=>target?.analysis ?? {
    tab:page==="logs"?"trace":"overview", period:target?.range ?? (target?.scope?"all":"7days"),
    filters:scopeFilters(target?.scope), start:dateKey(new Date()), end:dateKey(new Date()),
    group:"agent", sort:"count", mode:"auto", metric:"measured", page:1,
  });
  const [draft,setDraft]=useState<Filters | null>(null);
  const popover=useRef<HTMLDialogElement>(null);
  const [search,setSearch]=useState(view.filters.search??"");
  useEffect(()=>setSearch(view.filters.search??""),[view.filters.search]);
  useEffect(()=>{
    if(search===(view.filters.search??"")) return;
    const timer=setTimeout(()=>set(v=>({...v,page:1,filters:{...v.filters,search}})),220);
    return ()=>clearTimeout(timer);
  },[search,view.filters.search]);
  const [links,setLinks] = useState<Links>(projectLinks);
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
    staleTime:15000, refetchInterval:page==="logs"?30000:60000, gcTime:300000,
  });
  const sessionQuery=useQuery({
    queryKey:["trace-sessions"],
    queryFn:()=>v2Api.listTraceSessions(),
    enabled:!["operations","sessions"].includes(view.tab),
    staleTime:30000,
    refetchInterval:60000,
  });
  const targets=useMemo(()=>{
    const unique=new Map<string,ChatTarget>();
    for(const r of query.data??[]) {
      const projectId=r.projectPath||r.projectId;
      const sessionId=sessionReference(r);
      if(r.agentId&&projectId&&sessionId)unique.set(JSON.stringify([r.agentId,projectId,sessionId]),{agentId:r.agentId,projectId,sessionId});
    }
    return Array.from(unique.values());
  },[query.data]);
  const chatNames=useSessionAliases(targets);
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
    for(const x of all) if(x.key) {
      const r=x.r;
      const alias=chatNames.get(JSON.stringify([r.agentId,r.projectPath||r.projectId,sessionReference(r)]));
      if(alias) result.set(x.key,alias);
      else if(x.title&&!result.has(x.key))result.set(x.key,x.title);
    }
    return result;
  },[all,chatNames]);
  const firstSeen=useMemo(()=>{
    const times=new Map<string,number>();
    for(const x of all) if(x.key)times.set(x.key,Math.min(times.get(x.key)??Infinity,Date.parse(x.r.createdAt)));
    return times;
  },[all]);
  const rows=useMemo(()=>all.filter(x=>matches(x,view.filters) ||
    (view.filters.search && (aliases[x.session]||titles.get(x.key))?.toLowerCase().includes(view.filters.search.toLowerCase()) &&
    matches(x,{...view.filters,search:undefined}))),[all,view.filters,aliases,titles]);
  const f=view.filters;
  function update(changes:Partial<ViewState>) {set(v=>({...v,page:1,...changes}))}
  function filter(changes:Filters) {update({filters:{...f,...changes}})}
  function go(dest:"logs"|"analytics", filters:Filters={},group=view.group) {
    const next={...view,filters:{...f,...filters},tab:dest==="logs"?"trace":"details",group,page:1,mode:dest==="logs" && filters.session ? "request":"auto"};
    if(dest===page){set(next);return}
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
      const title=alias||titles.get(x.key);
      if(title) return title;
      const project=x.sessionProjectName||a;
      const time=firstSeen.get(x.key);
      return project+" · "+(time ? new Date(time).toLocaleString(undefined,{month:"short",day:"numeric",hour:"2-digit",minute:"2-digit",second:"2-digit"}) : label("session"));
    }
    if(d==="runtime")return x.r.runtimeName||(x.runtime==="—"?label("noPlan"):x.runtime);
    if(d==="provider")return x.r.providerName || x.provider;
    return x.model;
  }
  function sessionContext(x:Row) {
    return [x.r.agentName||x.agent,x.sessionProjectName||x.linked||label("unlinked")]
      .join(" · ");
  }
  const groups=useMemo(()=>dimensions.map(d=>({d,items:groupRows(all,x=>x[d])})),[all]);
  const previous=target?.previous;
  const extra=["session","model","provider","runtime","source","issue"] as const;
  const selected=extra.filter(k=>f[k]).length;
  function fields(keys:readonly string[],values:Filters,change:(next:Filters)=>void) {
    return <>
        {groups.filter(({d})=>keys.includes(d)).map(({d,items})=><select aria-label={label(d)} key={d} className={values[d]?"rv-active":""} value={values[d]||""} onChange={e=>change({[d]:e.target.value})}>
          <option value="">{label(d)}</option>
          {values[d] && !items.some(g=>g.id===values[d]) && <option value={values[d]}>{d==="session"?label("session"):values[d]}</option>}
          {items.map(g=>{
            const optionName=name(g.items[0],d);
            const text=d==="session"?optionName+" · "+sessionContext(g.items[0]):optionName;
            return <option key={g.id} value={g.id} title={text}>{d==="session" && !g.items[0].key ? label("slot")+" · ":""}{text}</option>;
          })}
        </select>)}
        {(["status","source","issue"] as const).filter(k=>keys.includes(k)).map(k=><select key={k} value={values[k]||""} aria-label={label(k)} onChange={e=>change({[k]:e.target.value})}>
          <option value="">{label(k)}</option>
          {(k==="status"?["success","failed"]:k==="source"?["reported","estimated","missing","legacy"]:Object.keys(issues)).map(v=>
            <option key={v} value={v}>{label(v)}</option>)}
        </select>)}
    </>;
  }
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
        <div className="rv-primary">{fields(["agent","project","status"],f,filter)}</div>
        <button className="rv-action" aria-expanded={!!draft} onClick={()=>{setDraft(f);popover.current?.showModal()}}><SlidersHorizontal size={13}/>{label("more")}{selected?" · "+selected:""}</button>
        <label className="rv-search"><Search size={14}/><input type="search" placeholder={label("search")} aria-label={label("search")} value={search} onChange={e=>setSearch(e.target.value)}/></label>
        <dialog ref={popover} className="rv-filters" aria-label={label("more")} onClose={()=>setDraft(null)} onClick={e=>{if(e.target===popover.current)popover.current.close()}}>
          {draft && <div>
            <div className="rv-line"><h3>{label("more")}</h3><button className="rv-link" onClick={()=>setDraft({})}>{t("deck.clear")}</button></div>
            <div className="rv-filter-grid">{fields([...dimensions,"status","source","issue"],draft,next=>setDraft({...draft,...next}))}</div>
            <div className="flex justify-end gap-2"><button className="rv-action" onClick={()=>popover.current?.close()}>{t("cancel")}</button>
              <button className="rv-action rv-active" onClick={()=>{update({filters:draft});popover.current?.close()}}>{t("overview.apply")}</button></div>
          </div>}
        </dialog>
      </div>
      {(view.period==="custom"||Object.values(f).some(Boolean)) && <div className="rd-tools rv-tools rv-tags">
        {view.period==="custom" && (["start","end"] as const).map(k=><input type="date" key={k} value={view[k]} aria-label={label(k)} onChange={e=>update({[k]:e.target.value,filters:{...f,bucket:undefined}})}/>)}
        {([...dimensions,"source","issue","status","rawSession","bucket","code"] as const).map(k=>{
          if(!f[k])return null;
          const group=groups.find(g=>g.d===k);
          const row=group?.items.find(g=>g.id===f[k])?.items[0];
          const text=group ? row ? name(row,group.d) : label(group.d) :
            ["source","issue","status"].includes(k)?label(f[k]!):f[k];
          return <button key={k} className="rv-action" onClick={()=>filter({[k]:undefined})}><span className="truncate">{text}</span> ×</button>
        })}
        {Object.values(f).some(Boolean) && <button className="text-primary" onClick={()=>{setSearch("");update({filters:{}})}}>{t("deck.clear")}</button>}
      </div>}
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
export const ms=(n?:number|null)=>n==null?"—":n>=1000?(n/1000).toLocaleString(undefined,{maximumFractionDigits:2})+" s":num(n)+" ms";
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
