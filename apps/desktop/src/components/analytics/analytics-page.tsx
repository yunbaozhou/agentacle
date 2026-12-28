import {useState} from "react";
import {Sheet,SheetContent,SheetTitle,SheetDescription} from "@/components/ui/sheet";
import {comparable,dimensions,groupRows,stats,issues,type Row} from "@/lib/request-analysis";
import type {Destination} from "@/lib/workbench";
import {ProjectUsage} from "./project-usage";
import {UsagePrices} from "./usage-prices";
import {sumCosts} from "./usage-cost";
import {useRequests,Summary,num,pct,type Requests} from "./request-view";

export function AnalyticsPage({target}:{target?:Destination}) {
  const q=useRequests("analytics",target);
  const [prices,show]=useState(false);
  const {label:l,view}=q;
  return <div className="rv">{q.header}
    <div className="rv-price">
      <button className="rv-action" onClick={()=>show(true)}>{l("prices")}</button>
    </div>
    {q.empty || <>
      <Summary q={q} usage/>
      {view.tab==="overview"?<Overview q={q} prices={()=>show(true)}/>:view.tab==="details"?<ProjectUsage q={q}/>:<Context q={q}/>}
    </>}
    <Sheet open={prices} onOpenChange={show}><SheetContent className="max-w-3xl">
      <SheetTitle>{l("prices")}</SheetTitle><SheetDescription>{l("note")}</SheetDescription>
      <UsagePrices/>
    </SheetContent></Sheet>
  </div>
}

function Overview({q,prices}:{q:Requests;prices:()=>void}) {
  const {label:l,rows,view,go,update,name,sessionContext}=q;
  const hourly=rows.every(x=>x.day===rows[0].day);
  const currencies=Object.keys(sumCosts(rows.map(x=>x.r)).amounts);
  const metric=currencies.includes(view.metric)||["count","measured","estimate"].includes(view.metric)?view.metric:"measured";
  const points=groupRows(rows,x=>hourly?x.hour:x.day).reverse().map(({id,items})=>{
    const a=stats(items);
    const value=currencies.includes(metric)?sumCosts(items.map(x=>x.r)).amounts[metric]:
      metric==="count"?a.count:metric==="estimate"?a.estimate:a.reported?a.measured:undefined;
    return {id,value};
  });
  const peak=points.reduce((max,x)=>Math.max(max,x.value??0),0);
  const top=groupRows(rows,x=>x[view.group])
    .map(g=>({...g,...stats(g.items)})).sort((a,b)=>b.measured-a.measured||b.count-a.count).slice(0,6);
  return <>
    <section className="rd-panel">
      <div className="rv-line"><h3>{l("trend")}</h3>
        <div className="rv-switch">{["measured","count","estimate",...currencies].map(k=>
          <button key={k} aria-pressed={k===metric} onClick={()=>update({metric:k})}>{currencies.includes(k)?l("cost")+" "+k:l(k)}</button>)}</div>
      </div>
      <div className="flex gap-1 overflow-x-auto pt-4">
        {points.map(p=><button className="flex min-w-14 flex-1 flex-col items-center justify-end gap-1 rounded hover:bg-muted" key={p.id} onClick={()=>go("logs",{bucket:p.id})}
          title={p.id+" · "+(p.value??"—")}>
          <small>{p.value==null?"—":new Intl.NumberFormat(undefined,{notation:"compact",maximumSignificantDigits:3}).format(p.value)}</small>
          <span className="w-3/5 max-w-16 rounded-t bg-primary/75" style={{height:p.value&&peak?Math.max(3,p.value*102/peak):1}}/>
          <small>{hourly?p.id.slice(-2)+":00":p.id.slice(5)}</small>
        </button>)}
      </div>
    </section>
    <div className="rv-cols">
      <section className="rd-panel">
        <div className="rv-line"><h3>{l("top")}</h3><button className="rv-link" onClick={()=>update({tab:"details",sort:"measured"})}>{l("details")} →</button></div>
        <div className="rv-switch my-2">{dimensions.map(k=>
          <button key={k} aria-pressed={view.group===k} onClick={()=>update({group:k})}>{l(k)}</button>)}</div>
        {!top.length && <p className="rv-note">{l("insufficient")}</p>}
        {top.map(g=><button className="rv-row" key={g.id} onClick={()=>go("logs",{[view.group]:g.id})}>
          <span className="min-w-0 flex-1"><span className="block truncate" title={name(g.items[0],view.group)}>{view.group==="session" && !g.items[0].key && <small className="rv-tag">{l("slot")}</small>}{name(g.items[0],view.group)}</span>
            {view.group==="session" && <small className="block truncate">{sessionContext(g.items[0])}</small>}
            <span className="rv-track mt-1 block"><i style={{width:pct(g.measured||(!top[0].measured?g.count:0),top[0].measured||top[0].count)}}/></span>
          </span><small>{l("count")} {g.count}</small><strong>{g.reported?num(g.measured):"—"}</strong>
        </button>)}
      </section>
      <section className="rd-panel"><h3>{l("attention")}</h3>
        {Object.entries(issues).map(([k,fn])=>{
          const n=rows.filter(fn).length;
          return n>0 && <button className="rv-row" key={k} onClick={()=>go("logs",{issue:k})}>{l(k)}<strong>{n} →</strong></button>
        })}
        {rows.some(issues.unpriced) && <button className="rv-link mt-3" onClick={prices}>{l("prices")} →</button>}
        {!rows.some(x=>Object.values(issues).some(fn=>fn(x))) && <p className="rv-note">{l("clean")}</p>}
      </section>
    </div>
  </>
}

function Context({q}:{q:Requests}) {
  const {rows,label:l}=q;
  const cache=rows.filter(x=>x.r.cacheReadInputTokens!=null||x.r.cacheCreationInputTokens!=null);
  const a=stats(cache);
  const valid=comparable(rows);
  const sum=(list:Row[],fn:(x:Row)=>number|null|undefined)=>list.reduce((v,x)=>v+(fn(x)??0),0);
  const eligible=sum(valid,x=>x.r.contextReuseEligibleTokens);
  const repeated=sum(valid,x=>x.r.contextReuseRepeatedTokens);
  const parts=["messageInputTokens","toolDefinitionInputTokens","toolResultInputTokens","otherInputTokens"] as const;
  const values=parts.map(k=>sum(rows,x=>x.r[k]));
  const total=values.reduce((a,b)=>a+b,0);
  return <div className="space-y-3">
    <div className="rv-cols">
      <section className="rd-panel"><h3>{l("cache")}</h3>
        <p className="my-3 text-2xl">{pct(a.read,a.input+a.read+a.write)}</p>
        <p>{l("read")} {cache.some(x=>x.r.cacheReadInputTokens!=null)?num(a.read):"—"} · {l("write")} {cache.some(x=>x.r.cacheCreationInputTokens!=null)?num(a.write):"—"}</p>
        <p className="rv-note">{l("samples")} {a.count} / {rows.length} · {l("hits")} {cache.filter(x=>x.r.cacheReadInputTokens).length}</p>
      </section>
      <section className="rd-panel"><h3>{l("reuse")}</h3>
        {eligible?<><p className="my-3 text-2xl">{pct(repeated,eligible)}</p>
          <p>{num(repeated)} / {num(eligible)} Token</p><p className="rv-note">{l("samples")} {valid.length} / {rows.length}</p></>:
          <p className="rv-note mt-3">{l("insufficient")}</p>}
      </section>
    </div>
    <section className="rd-panel"><h3>{l("structure")}</h3>
      {parts.map((k,i)=><div className="rv-row" key={k}><span className="w-32">{l(k)}</span>
        <span className="rv-track"><i style={{width:total?pct(values[i],total):0}}/></span>
        <span>{total?num(values[i]):"—"}</span><span className="w-16 text-right">{pct(values[i],total)}</span></div>)}
      <p className="rv-note mt-3" title={l("structureNote")}>{total>0 && values[1]/total>.25 && l("toolsAdvice")}</p>
    </section>
  </div>
}
