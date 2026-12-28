import { dimensions, groupRows, stats, type Row } from "@/lib/request-analysis";
import { Cost, sumCosts } from "./usage-cost";
import { num, pct, ms, Pager, type Requests } from "./request-view";

function totals(items:Row[]) {
  return {...stats(items),cost:sumCosts(items.map(x=>x.r))};
}

export function ProjectUsage({q}:{q:Requests}) {
  const {view,rows,label:l,update,go,name,sessionContext}=q;
  const {group,sort}=view;
  const currencies=Object.keys(sumCosts(rows.map(x=>x.r)).amounts);
  const groups=groupRows(rows,x=>x[group]).map(g=>({...g,...totals(g.items)}));
  const value=(g:typeof groups[number])=>currencies.includes(sort)?g.cost.amounts[sort]??-1:
    (g[sort as "count"|"measured"|"estimate"|"avg"|"coverage"|"failure"|"p95"]??-1);
  groups.sort((a,b)=>value(b)-value(a)||a.id.localeCompare(b.id));
  const size=25,start=(Math.min(view.page,Math.ceil(groups.length/size))-1)*size;
  return <section className="rd-panel">
    <div className="rv-line mb-3">
      <div className="rv-switch">{dimensions.map(d=><button key={d} aria-pressed={group===d} onClick={()=>update({group:d})}>{l(d)}</button>)}</div>
      <select className="rd-field" value={sort} aria-label={l("sort")} onChange={e=>update({sort:e.target.value})}>
        {["count","measured","estimate","coverage","avg","p95","failure",...currencies].map(k=>
          <option key={k} value={k}>{currencies.includes(k)?l("cost")+" "+k:l(k)} ↓</option>)}
      </select>
    </div>
    {group==="project" && <small>{l("linked")} {pct(rows.filter(x=>x.linked).length,rows.length)}</small>}
    <div className="overflow-x-auto">
      <table className="rv-table"><thead><tr>
        {[group,"count","measured","estimate","cost","success","avg","p95"].map(k=><th key={k}>{l(k)}</th>)}
      </tr></thead><tbody>
        {groups.slice(start,start+size).map(g=>{
          const x=g.items[0],scope={[group]:g.id};
          return <tr key={g.id}>
            <td className="max-w-60">
              <button className="truncate max-w-full" title={x.r.projectPath||name(x,group)} onClick={()=>go("logs",scope)}>{name(x,group)}</button>
              {group==="session" && <small>{x.key?l("session"):l("slot")} · {sessionContext(x)||x.model}</small>}
              <details><summary className="cursor-pointer text-muted-foreground">{l("breakdown")}</summary>
                <small>{l("input")} {g.reported?num(g.input):"—"} · {l("output")} {g.reported?num(g.output):"—"}</small>
                <small>{l("read")} {num(g.read)} · {l("write")} {num(g.write)}</small>
                <small>{l("priced")} {g.cost.priced} / {g.count}</small>
                {groupRows(g.items,r=>JSON.stringify([r.provider,r.model])).map(part=>
                  <button key={part.id} className="block whitespace-normal break-all py-1" onClick={()=>go("logs",{...scope,model:part.items[0].model,provider:part.items[0].provider})}>
                    {name(part.items[0],"provider")} / {part.items[0].model} · {part.items.length}
                  </button>)}
              </details>
            </td>
            <td><button onClick={()=>go("logs",scope)}>{num(g.count)}</button></td>
            <td>{g.reported?num(g.measured):"—"}<small>{l("coverage")} {pct(g.reported,g.count)}</small></td>
            <td><button onClick={()=>go("logs",{...scope,source:"estimated"})}>{g.cost.estimated?num(g.estimate):"—"}</button></td>
            <td><Cost cost={g.cost}/>
              {group==="runtime" && Object.entries(g.cost.amounts).map(([c,v])=>
                <small key={c}>{l("per100")} {c} {(100*v/g.items.filter(i=>i.r.cost.amounts[c]!=null).length).toFixed(4)}</small>)}</td>
            <td>{pct(g.count-g.failed,g.count)}{g.failed>0 && <small><button onClick={()=>go("logs",{...scope,status:"failed"})}>{l("failed")} {g.failed}</button></small>}</td>
            <td>{ms(g.avg)}</td><td>{ms(g.p95)}</td>
          </tr>
        })}
      </tbody></table>
    </div>
    <Pager total={groups.length} q={q} size={size}/>
    <div className="rv-line mt-4">
      <h3 title={l("compareNote")}>{l("compare")}</h3>
      <input type="datetime-local" className="rd-field" aria-label={l("split")} value={view.split??""} onChange={e=>update({split:e.target.value})}/>
    </div>
    {view.split && <div className="rv-cols mt-2">{["before","after"].map(k=>{
      const part=rows.filter(x=>(Date.parse(x.r.createdAt)<Date.parse(view.split!))===(k==="before"));
      const a=totals(part);
      return <div key={k} className="rounded-md bg-muted/40 p-3">
        <strong>{l(k)} · {a.count} {l("count")}</strong>
        <p>{l("success")} {pct(a.count-a.failed,a.count)} · P95 {ms(a.p95)} · {l("coverage")} {pct(a.reported,a.count)}</p>
        {l("perCall")} {a.reported?num(Math.round(a.measured/a.reported)):"—"} · <Cost cost={a.cost}/>
      </div>
    })}</div>}
  </section>
}
