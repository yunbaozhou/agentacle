import { useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ArrowUpRight } from "lucide-react";
import { CartesianGrid, Line, LineChart, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";
import { dateKey, enrich, projectLinks, groupRows, type Dimension, type Row } from "@/lib/request-analysis";
import { dayOffset, periodDays, points, totals } from "@/lib/overview";
import { v2Api, type TimeRange } from "@/lib/v2-api";
import { navigate } from "@/lib/workbench";
import { Cost, sumCosts } from "../analytics/usage-cost";

function useDays(dateStart:string,dateEnd:string,history=false) {
  const tzOffset=new Date().getTimezoneOffset();
  return useQuery({
    queryKey:["request-analysis",{dateStart,dateEnd},tzOffset],
    queryFn:()=>v2Api.listRequestLogs({dateStart,dateEnd,tzOffset,limit:-1}),
    staleTime:history?600000:60000,refetchInterval:history?false:60000,
    gcTime:300000,retry:false,refetchIntervalInBackground:false,
  });
}

function summarize(rows:Row[]) {
  return {...totals(rows),cost:sumCosts(rows.map(x=>x.r))};
}

function drill(group:Dimension,id:string,day:string) {
  navigate({page:"analytics",analysis:{tab:"details",period:"today",start:day,end:day,filters:{[group]:id},
    group,sort:"measured",metric:"measured",mode:"auto",page:1}});
}

export function Resources() {
  const {t}=useTranslation();
  const day=dateKey(new Date());
  const query=useDays(day,day);
  const [links]=useState(projectLinks);
  const rows=useMemo(()=>query.data?.map(r=>enrich(r,links))??[],[query.data,links]);
  if(query.isError||!rows.length)return <div className="rd-panel rd-empty">{t(query.isError?"todayUsage.error":query.isPending?"loading":"todayUsage.empty")}</div>;
  const total=totals(rows).tokens;
  return <div className="rd-resource-grid">
    {(["agent","model","provider","project"] as const).map(group=>{
      const ranked=groupRows(rows,x=>x[group]).map(g=>({...g,...totals(g.items)}))
        .sort((a,b)=>(b.tokens??0)-(a.tokens??0)||b.requests-a.requests);
      return <section className="rd-panel" key={group}>
        <header className="rd-hourly-heading"><h3>{t("analysis."+group)}</h3><small>{t("analysis.today")} · {t("analysis.measured")}</small></header>
        {ranked.slice(0,5).map(({id,items,tokens,requests})=>{
          const x=items[0];
          const name=group==="agent"?x.r.agentName||id:group==="model"?id:group==="provider"?x.r.providerName||id:x.r.projectName||x.linked||t("analysis.unlinked");
          const share=total&&tokens!=null?100*tokens/total:0;
          return <button className="rd-rank" key={id} title={name+" · "+id} onClick={()=>drill(group,id,day)}>
            <span className="truncate">{name}</span><small>{t("analysis.count")} {requests}</small><strong>{tokens?.toLocaleString()??"—"}</strong>
            <span className="rd-rank-line"><i style={{width:share+"%"}}/></span><small>{total&&tokens!=null?share.toFixed(1)+"%":"—"}</small>
          </button>
        })}
      </section>
    })}
  </div>;
}

export function TodayUsage({children}:{children:React.ReactNode}) {
  const {t,i18n}=useTranslation();
  const [range,setRange]=useState<TimeRange>("today");
  const [choice,setChoice]=useState("tokens");
  const now=new Date();
  const day=dateKey(now),days=periodDays(range);
  const today=useDays(day,day);
  const history=useDays(dateKey(dayOffset(now,1-2*days)),dateKey(dayOffset(now,-1)),true);
  const minute=Math.floor(now.getTime()/60000);
  const {current,previous,series}=useMemo(()=>{
    const slots=points([...(today.data??[]),...(history.data??[])].map(r=>enrich(r,{})),new Date(),range);
    return {current:summarize(slots.flatMap(p=>p.current)),previous:summarize(slots.flatMap(p=>p.previous)),
      series:slots.map(p=>({time:p.time,current:summarize(p.current),previous:summarize(p.previous)}))};
  },[today.data,history.data,range,day,minute]);
  const currencies=Object.keys(current.cost.amounts);
  const labels:Record<string,string>={tokens:t("analysis.measured"),requests:t("analysis.count"),
    ...Object.fromEntries(currencies.map(c=>[c,t("analysis.cost")+" · "+c]))};
  const metric=Object.keys(labels).includes(choice)?choice:"tokens";
  function value(s:typeof current,key:string) {
    return key==="tokens"?s.tokens:key==="requests"?s.requests:key==="cache"?s.cache:s.cost.amounts[key]??(s.requests?undefined:0);
  }
  const compact=new Intl.NumberFormat(i18n.language,{notation:"compact",maximumSignificantDigits:3});
  const compare=range==="today"?t("overview.yesterday"):t("overview.previous");
  function delta(key:string) {
    const a=value(current,key),b=value(previous,key);
    if(a==null||!b||!history.data||history.isError||(!["tokens","requests","cache"].includes(key)&&
      (current.cost.priced!==current.requests||previous.cost.priced!==previous.requests)))return null;
    const change=100*(a-b)/b;
    return <small>{compare} {change>0?"+":""}{change.toFixed(1)}%</small>;
  }
  const plot=series.map(p=>({time:p.time,current:value(p.current,metric),previous:value(p.previous,metric)}));
  const peak=plot.reduce((a,b)=>(b.current??0)>(a.current??0)?b:a);
  const ready=today.data&&(days===1||history.data);
  return <section className="rd-panel rd-usage-overview">
    <header className="rd-overview-heading">
      <div className="rd-hourly-switch">{(["today","7days","30days"] as const).map(key=>
        <button key={key} aria-pressed={range===key} onClick={()=>setRange(key)}>{t("analysis."+key)}</button>)}</div>
      <button className="rd-overview-action" onClick={()=>navigate({page:"analytics",range})}>{t("analytics")}<ArrowUpRight size={14}/></button>
    </header>
    {(today.isError||history.isError)&&<p role="alert" className="rd-overview-error">{t("todayUsage.error")}</p>}
    {!ready?<>{!today.isError&&!history.isError&&<div className="rd-empty">{t("todayUsage.loading")}</div>}{children}</>:<>
      <dl className="rd-usage-metrics">
        <div><dt>{labels.tokens}</dt><dd>{current.tokens?.toLocaleString()??"—"}</dd>{delta("tokens")}</div>
        <div><dt>{labels.requests}</dt><dd>{current.requests.toLocaleString()}</dd>{delta("requests")}</div>
        <div><dt>{t("analysis.cost")}</dt><dd>{!current.cost.priced&&current.requests>0&&<span>— </span>}<Cost cost={current.cost}/></dd>{currencies.length===1&&delta(currencies[0])}</div>
        <div><dt>{t("analyticsKpiCacheHitRate")}</dt><dd>{current.cache==null?"—":current.cache.toFixed(1)+"%"}</dd>
          {history.data&&current.cache!=null&&previous.cache!=null&&<small>{compare} {t("overview.pp",{value:(current.cache>previous.cache?"+":"")+(current.cache-previous.cache).toFixed(1)})}</small>}</div>
      </dl>
      {children}
      <div className="rd-hourly">
        <div className="rd-hourly-heading">
          <h3>{t(days===1?"overview.hourly":"analysis.trend")}</h3>
          <div className="rd-hourly-switch">{Object.keys(labels).map(key=>
            <button key={key} aria-pressed={metric===key} onClick={()=>setChoice(key)}>{labels[key]}</button>)}</div>
        </div>
        {!current.requests?<div className="rd-hourly-empty">{t("analysis.noData")}</div>:<>
          <div className="rd-hourly-chart">
            <ResponsiveContainer width="100%" height="100%">
              <LineChart data={plot} margin={{top:14,right:14,left:0,bottom:0}}>
                <CartesianGrid vertical={false} stroke="hsl(var(--border))"/>
                <XAxis dataKey="time" tickLine={false} axisLine={false} tickMargin={8} minTickGap={24} tick={{fill:"hsl(var(--muted-foreground))",fontSize:11}}/>
                <YAxis width={54} tickLine={false} axisLine={false} allowDecimals={currencies.includes(metric)} tickFormatter={n=>compact.format(n)} tick={{fill:"hsl(var(--muted-foreground))",fontSize:11}}/>
                <Tooltip formatter={n=>Number(n).toLocaleString(i18n.language,{maximumFractionDigits:6})}
                  contentStyle={{background:"hsl(var(--card))",borderColor:"hsl(var(--border))",borderRadius:8}}/>
                {previous.requests>0&&<Line name={compare} dataKey="previous" stroke="hsl(var(--muted-foreground))" strokeDasharray="4 5" dot={false} isAnimationActive={false}/>}
                <Line name={t("analysis."+range)} dataKey="current" stroke="hsl(var(--primary))" strokeWidth={2} dot={plot.length===1} isAnimationActive={false}/>
              </LineChart>
            </ResponsiveContainer>
          </div>
          <div className="rd-chart-note"><span>━ {t("analysis."+range)}</span>{previous.requests>0&&<span>┄ {compare}</span>}
            {peak.current!=null&&peak.current>0&&<span>{t("overview.peak")} · {peak.time} · {compact.format(peak.current)}</span>}</div>
        </>}
      </div>
    </>}
  </section>;
}
