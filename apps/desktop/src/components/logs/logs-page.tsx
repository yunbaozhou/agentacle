import { Fragment, useState } from "react";
import { useTranslation } from "react-i18next";
import { Activity, PlugZap, Rocket, User, Shield, Globe, type LucideIcon } from "lucide-react";
import { EmptyState } from "@/components/common/empty-state";
import { Sheet,SheetContent,SheetTitle,SheetDescription } from "@/components/ui/sheet";
import { useActivityLogsQuery, useActivityLogsCountQuery, ACTIVITY_LOGS_PAGE_SIZE } from "@/lib/query/v2-hooks";
import type {ActivityLog} from "@/lib/v2-api";
import {diagnosticKey,navigate,type Destination} from "@/lib/workbench";
import {groupRows,stats,issues,type Row} from "@/lib/request-analysis";
import {Cost,sumCosts} from "../analytics/usage-cost";
import {useRequests,Summary,Pager,ms,num,pct,type Requests} from "../analytics/request-view";
import { SessionTrace, TraceSessions } from "./session-trace";

export function LogsPage({target}:{target?:Destination}) {
  const q=useRequests("logs",target);
  return <div className="rv">{q.header}
    {q.view.tab==="sessions"?<TraceSessions/>:q.view.tab==="operations"?<Operations q={q}/>:q.empty || <>
      <Summary q={q}/>
      {q.view.tab==="trace"?<Trace q={q}/>:<Anomalies q={q}/>}
    </>}
  </div>
}

function Operations({q}:{q:Requests}) {
  const logs=useActivityLogsQuery({page:q.view.page});
  const count=useActivityLogsCountQuery();
  return <div className="space-y-2 pt-4">
    {logs.isError||count.isError?<button onClick={()=>{void logs.refetch();void count.refetch()}}>{q.label("refresh")}</button>:
      logs.isPending?q.label("loading"):<OperationList logs={logs.data}/>}
    <Pager q={q} size={ACTIVITY_LOGS_PAGE_SIZE} total={count.data??0}/>
  </div>
}

function Anomalies({q}:{q:Requests}) {
  const {label:l,rows,name,go}=q;
  const {t}=useTranslation();
  const spikes=groupRows(rows.filter(x=>x.key),x=>x.key).flatMap(g=>{
    const turns=groupRows(g.items,x=>x.r.turnId||x.r.id).map(t=>stats(t.items)).filter(t=>t.reported);
    if(turns.length<3) return [];
    const average=turns.slice(1).reduce((s,t)=>s+(t.input+t.read+t.write)/t.reported,0)/(turns.length-1);
    const current=(turns[0].input+turns[0].read+turns[0].write)/turns[0].reported;
    return average>0 && current>=average*2 ? [{...g,ratio:current/average}]:[];
  });
  const costs=groupRows(rows.filter(x=>x.key),x=>x.key).map(g=>({...g,cost:sumCosts(g.items.map(x=>x.r))}));
  const currencies=sumCosts(rows.filter(x=>x.key).map(x=>x.r)).amounts;
  const failures=groupRows(rows.filter(issues.failed),x=>JSON.stringify([x.provider,x.model,x.r.statusCode]));
  return <div className="rv-cols">
    <section className="rd-panel"><h3>{l("failed")}</h3>
      {!failures.length && <p className="rv-note py-3">{l("clean")}</p>}
      {failures.map(({id,items})=>{
        const x=items[0],code=String(x.r.statusCode??0);
        return <button key={id} className="rv-row" onClick={()=>go("logs",{code,model:x.model,provider:x.provider})}>
          <span>{code} · {x.model}<small className="block">{name(x,"provider")} · {t(diagnosticKey(x.r.statusCode))}</small></span>
          <strong>{items.length} →</strong>
        </button>
      })}
      <h3 className="mt-4">{l("slow")}</h3>
      {groupRows(rows.filter(issues.slow),x=>x.model).map(g=><button key={g.id} className="rv-row" onClick={()=>go("logs",{issue:"slow",model:g.id})}>
        {g.id} · P95 {ms(stats(g.items).p95)}<strong>{g.items.length} →</strong>
      </button>)}
      {!rows.some(issues.slow)&&<p className="rv-note py-3">{l("clean")}</p>}
      <h3 className="mt-4" title={l("growthRule")}>{l("growth")}</h3>
      {spikes.map(g=><button className="rv-row" key={g.id} onClick={()=>go("logs",{session:g.id})}>{name(g.items[0],"session")}<strong>× {g.ratio.toFixed(1)}</strong></button>)}
      {!spikes.length && <p className="rv-note py-2">{rows.some(x=>x.key)?l("clean"):l("insufficient")}</p>}
      <h3 className="mt-4">{l("highCost")}</h3>
      {!Object.keys(currencies).length && <p className="rv-note py-2">{l("noCosts")}</p>}
      {Object.entries(currencies).map(([code,total])=>costs.filter(g=>g.cost.amounts[code]>0).sort((a,b)=>b.cost.amounts[code]-a.cost.amounts[code]).slice(0,3).map(g=>
        <button key={code+g.id} className="rv-row" onClick={()=>go("logs",{session:g.id})}>{name(g.items[0],"session")}<strong>{code} {num(g.cost.amounts[code])} · {pct(g.cost.amounts[code],total)}</strong></button>
      ))}
    </section>
    <section className="rd-panel"><h3>{l("attention")}</h3>
      {Object.entries(issues).slice(2).map(([k,fn])=>{
        const n=rows.filter(fn).length;
        return <button key={k} className="rv-row" disabled={!n} onClick={()=>go("logs",{issue:k})}>
          <span title={l(k+"Hint")}>{l(k)}</span><strong>{n}</strong>
        </button>
      })}
      {groupRows(rows.filter(x=>x.r.usageSource!=="reported"),x=>JSON.stringify([x.model,x.provider])).map(g=>
        <button key={g.id} className="rv-row" onClick={()=>go("logs",{provider:g.items[0].provider,model:g.items[0].model})}>
          {name(g.items[0],"provider")} / {g.items[0].model}<strong>{l("noReport")} {g.items.length} →</strong>
        </button>)}
    </section>
  </div>
}

function Trace({q}:{q:Requests}) {
  const {rows,label:l,view,update,name}=q;
  const [selected,select]=useState("");
  const [traceKey,setTraceKey]=useState("");
  const traceRows=traceKey?q.all.filter(x=>x.key===traceKey || (!x.key && x.r.id===traceKey)):[];
  const current=rows.find(x=>x.r.id===selected);
  const [expanded,setExpanded]=useState<Set<string>>(new Set());
  const [showTurns,setShowTurns]=useState(false);
  const sessions=groupRows(rows,x=>x.session);
  const grouped=view.mode==="session" || (view.mode==="auto" && sessions.some(g=>g.items[0].key && g.items.length>1));
  const groups=grouped?sessions:rows.map(x=>({id:x.r.id,items:[x]}));
  const size=30,start=(Math.min(view.page,Math.ceil(groups.length/size))-1)*size;
  function request(x:Row) {
    const {r}=x;
    const description=grouped ? "" : ((x.key||q.aliases[x.session])?name(x,"session"):"");
    const context=description?(q.sessionContext(x)||name(x,"project")):
      (x.key||q.aliases[x.session]?name(x,"session"):name(x,"agent")+" · "+(x.linked?name(x,"project"):l("unlinked")));
    return <tr key={r.id} className="cursor-pointer" onClick={()=>select(r.id)}>
      <td><button>{new Date(r.createdAt).toLocaleString()}</button>
        {description && <small className="block truncate" title={description}>{description}</small>}
        {!grouped && <small className="block truncate" title={context}>{context}</small>}</td>
      <td title={x.model}>{x.model}</td>
      <td title={name(x,"provider")+" · "+x.provider}>{name(x,"provider")}</td>
      <td className={x.ok?"":"text-destructive"}>{r.statusCode??"—"}{r.trace?.fallbackStatus && <small>{l("fallback")}</small>}</td>
      <td>{ms(x.ms)}<small>{l(r.trace?.completedMs!=null?"completed":"recorded")}</small></td>
      <td>{x.measured?num(x.measured):r.usageSource==="estimated"?num(x.estimate):r.usageSource==="reported"?"0":"—"}<small>{l(r.usageSource)}</small></td>
      <td><Cost cost={r.cost}/></td>
    </tr>
  }
  function session(g:typeof groups[number]) {
    if(!grouped)return request(g.items[0]);
    const open=expanded.has(g.id);
    const a=stats(g.items);
    const turns=open && showTurns ? groupRows(g.items,x=>x.r.turnId||"calls") : [];
    return <Fragment key={g.id}>
      <tr><td colSpan={7}>
        <div className="rv-group">
          <button aria-expanded={open} onClick={()=>setExpanded(old=>{
            const next=new Set(old);
            if(open)next.delete(g.id);else next.add(g.id);
            return next;
          })}>
            <span className="block truncate">{!g.items[0].key && <small className="rv-tag">{l("slot")}</small>}{name(g.items[0],"session")}</span>
            <small>{q.sessionContext(g.items[0])} · {l("count")} {a.count} · {l("success")} {pct(a.count-a.failed,a.count)}</small>
          </button>
          {g.items[0].key && <button className="rv-action" onClick={()=>setTraceKey(g.id)}>{l("sessions")}</button>}
          <strong>{a.reported?num(a.measured):"—"} {l("measured")}{a.estimate>0 && " · "+num(a.estimate)+" "+l("estimate")}</strong>
        </div>
      </td></tr>
      {open && (turns.length>1 ? turns.map(turn=><Fragment key={turn.id}>
        <tr><td colSpan={7} className="bg-muted/50">{l("turn")} {turn.items[0].r.turnIndex??"—"} · {turn.items.length} {l("count")} · {num(stats(turn.items).measured)} {l("measured")}</td></tr>
        {turn.items.map(request)}
      </Fragment>) : g.items.map(request))}
    </Fragment>
  }
  return <section className="rd-panel">
    <div className="rv-line">
      <div className="rv-switch">{["request","session"].map(k=>
        <button key={k} aria-pressed={grouped===(k==="session")} onClick={()=>update({mode:k})}>{l(k)}</button>)}</div>
      {grouped && <label className="rv-note flex items-center gap-2"><input type="checkbox" checked={showTurns} onChange={e=>setShowTurns(e.target.checked)}/>{l("turn")}</label>}
      <span className="rv-note" title={l("timingNote")}>{grouped && <>{l("session")} {sessions.filter(g=>g.items[0].key).length} · {l("slot")} {sessions.filter(g=>!g.items[0].key).length} · </>}{l("count")} {rows.length}</span>
    </div>
    <table className="rv-table rv-requests"><thead><tr>
      {["time","model","provider","status","duration","tokens","cost"].map(k=><th key={k}>{l(k)}</th>)}
    </tr></thead><tbody>{groups.slice(start,start+size).map(session)}</tbody></table>
    <Pager total={groups.length} size={size} q={q}/>
    {current && <Detail q={q} x={current} close={()=>select("")} trace={()=>{select("");setTraceKey(current.key||current.r.id)}}/>}
    {traceRows.length>0 && <SessionTrace requests={traceRows.map(x=>x.r)} title={traceRows[0].key?name(traceRows[0],"session"):l("request")} close={()=>setTraceKey("")}/>}
  </section>
}

function Detail({q,x,close,trace:openTrace}:{q:Requests;x:Row;close:()=>void;trace:()=>void}) {
  const {r}=x,{label:l,name,go}=q,{trace}=r;
  const {t}=useTranslation();
  const pairs=(list: [string,React.ReactNode][]) => <dl>{list.map(([k,v])=><Fragment key={k}><dt>{l(k)}</dt><dd>{v??"—"}</dd></Fragment>)}</dl>;
  return <Sheet open onOpenChange={v=>{if(!v)close()}}><SheetContent className="rv-drawer">
    <SheetTitle>{l("request")} · {r.statusCode??"—"}</SheetTitle>
    <SheetDescription>{new Date(r.createdAt).toLocaleString()} · {r.requestPath}</SheetDescription>
    <button className="rv-action" onClick={openTrace}>{l("sessions")}</button>
    {!x.ok && <p className="text-sm text-destructive">{t(diagnosticKey(r.statusCode))} · {r.errorMessage}</p>}
    {pairs([["agent",name(x,"agent")],["project",r.projectPath||name(x,"project")],[x.key?"session":"slot",name(x,"session")],["identity",trace?l(trace.identity):"—"],["id",r.id],["session",r.sessionId]])}
    <form className="rv-switch" onSubmit={e=>{
      e.preventDefault();
      q.rename(x.session,String(new FormData(e.currentTarget).get("alias")??""));
    }}>
      <input className="rd-field" name="alias" maxLength={64} defaultValue={q.aliases[x.session]||""} placeholder={l("alias")} aria-label={l("alias")}/>
      <button>{l("rename")}</button>
    </form>
    {x.key && !r.projectId && <form className="rv-switch" onSubmit={e=>{
      e.preventDefault();q.link(x.key,String(new FormData(e.currentTarget).get("project")??""));close()
    }}>
      <input className="rd-field" name="project" list="project-names" maxLength={4096} defaultValue={x.linked} placeholder={l("projectHint")}/>
      <datalist id="project-names">{Array.from(new Set(q.all.map(y=>y.linked).filter(Boolean))).map(p=><option key={p} value={p}/>)}</datalist>
      <button>{l("link")}</button>
      {x.linked && <button type="button" onClick={()=>{q.link(x.key,"");close()}}>{l("unlink")}</button>}
    </form>}
    <h3>{l("route")}</h3>
    {pairs([["runtime",name(x,"runtime")],["provider",[name(x,"provider"),r.providerInstanceId].filter(Boolean).join(" · ")],["requested",trace?.requestedModel],["initial",trace?.initialModel],["model",x.model],
      ["fallback",trace?trace.fallbackStatus??l("no"):"—"],["retry",trace?l(trace.optionRetry?"yes":"no"):"—"],
      ["recorded",ms(r.durationMs)],["first",ms(trace?.firstChunkMs)],["completed",ms(trace?.completedMs)]])}
    <h3>{l("tokens")}</h3>
    {pairs([["source",l(r.usageSource)],["reason",trace?.reason?l(trace.reason):"—"],["input",num(r.inputTokens)],["output",num(r.outputTokens)],
      ["read",num(r.cacheReadInputTokens)],["write",num(r.cacheCreationInputTokens)],["estimate",num(r.estimatedInputTokens)],["cost",<Cost cost={r.cost}/>]])}
    <h3>{l("structure")}</h3>
    {pairs([["messageInputTokens",num(r.messageInputTokens)],["toolDefinitionInputTokens",num(r.toolDefinitionInputTokens)],["toolResultInputTokens",num(r.toolResultInputTokens)],["otherInputTokens",num(r.otherInputTokens)]])}
    <div className="rv-switch">
      <button onClick={()=>{go("logs",{model:x.model});close()}}>{l("same")}</button>
      <button onClick={()=>go("analytics",{model:x.model},"model")}>{t("analytics")}</button>
      <button onClick={()=>navigate({page:"runtimes",scope:{agentId:r.agentId??undefined,runtimeId:r.runtimeId??undefined}})}>{l("runtime")}</button>
    </div>
  </SheetContent></Sheet>
}

function formatSmartTime(
  iso: string,
  t: (key: string) => string
): string {
  try {
    const date = new Date(iso);
    const now = new Date();
    const isToday =
      date.getFullYear() === now.getFullYear() &&
      date.getMonth() === now.getMonth() &&
      date.getDate() === now.getDate();

    const yesterday = new Date(now);
    yesterday.setDate(yesterday.getDate() - 1);
    const isYesterday =
      date.getFullYear() === yesterday.getFullYear() &&
      date.getMonth() === yesterday.getMonth() &&
      date.getDate() === yesterday.getDate();

    const timeStr = date.toLocaleTimeString(undefined, {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });

    if (isToday) return `${t("logsToday")} ${timeStr}`;
    if (isYesterday) return `${t("logsYesterday")} ${timeStr}`;

    return date.toLocaleString(undefined, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return iso;
  }
}

// ── Activity log helpers ────────────────────────────────────────────────

/** Map action key → i18n key for the label. */
function actionI18nKey(action: string): string {
  const map: Record<string, string> = {
    "provider.created": "logActivityProviderCreated",
    "provider.updated": "logActivityProviderUpdated",
    "provider.deleted": "logActivityProviderDeleted",
    "provider.toggled": "logActivityProviderToggled",
    "runtime.created": "logActivityRuntimeCreated",
    "runtime.updated": "logActivityRuntimeUpdated",
    "runtime.deleted": "logActivityRuntimeDeleted",
    "runtime.activated": "logActivityRuntimeActivated",
    "account.created": "logActivityCreated",
    "account.updated": "logActivityUpdated",
    "account.deleted": "logActivityDeleted",
    "account.switched": "logActivitySwitched",
    "account.disabled": "logActivityDisabled",
    "takeover.enabled": "logActivityTakeoverEnabled",
    "takeover.disabled": "logActivityTakeoverDisabled",
    "gateway.restarted": "logActivityGatewayRestarted",
    "claude_plugin_compat.enabled": "logActivityClaudePluginEnabled",
    "claude_plugin_compat.disabled": "logActivityClaudePluginDisabled",
    "codex_plugin_compat.enabled": "logActivityCodexPluginEnabled",
    "codex_plugin_compat.disabled": "logActivityCodexPluginDisabled",
    "gemini_plugin_compat.enabled": "logActivityGeminiPluginEnabled",
    "gemini_plugin_compat.disabled": "logActivityGeminiPluginDisabled",
    "gemini_plugin_compat.auto_disabled": "logActivityGeminiPluginAutoDisabled",
    "data.imported": "logActivityDataImported",
  };
  return map[action] ?? action;
}

/** Icon for each target type. */
function targetIcon(targetType: string): LucideIcon {
  switch (targetType) {
    case "provider":
      return PlugZap;
    case "runtime":
      return Rocket;
    case "account":
      return User;
    case "takeover":
      return Shield;
    case "gateway":
      return Globe;
    case "integration":
      return PlugZap;
    default:
      return Activity;
  }
}

// ── Main Component ──────────────────────────────────────────────────────

function OperationList({ logs }: { logs: ActivityLog[] }) {
  const { t } = useTranslation();

  if (logs.length === 0) {
    return (
      <EmptyState
        icon={Activity}
        title={t("logActivityEmpty")}
        description={t("logActivityEmptyDesc")}
      />
    );
  }

  return (
    <>
      {logs.map((log, index) => (
        <ActivityRow key={log.id} log={log} index={index} />
      ))}
    </>
  );
}

// ── Activity Row ────────────────────────────────────────────────────────

function ActivityRow({
  log,
  index,
}: {
  log: ActivityLog;
  index: number;
}) {
  const { t } = useTranslation();
  const Icon = targetIcon(log.targetType);

  return (
    <div
      className="group flex items-center gap-3 rounded-xl border bg-card px-4 py-3 transition-all hover:bg-primary/10 hover:shadow-sm animate-card-enter"
      style={{ animationDelay: `${Math.min(index * 30, 300)}ms` }}
    >
      {/* Target type icon */}
      <div className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-muted/60">
        <Icon className="h-4 w-4 text-muted-foreground" />
      </div>

      {/* Info */}
      <div className="flex-1 min-w-0">
        <div className="flex items-center gap-2">
          <span className="text-sm font-medium">
            {t(actionI18nKey(log.action))}
          </span>
          {log.targetName && (
            <span className="text-xs text-muted-foreground truncate">
              {log.targetName}
            </span>
          )}
        </div>
        {log.detail && (
          <p className="mt-0.5 text-xs text-muted-foreground/70 truncate">
            {log.detail}
          </p>
        )}
      </div>

      {/* Timestamp */}
      <div className="shrink-0 text-right w-[130px]">
        <p className="text-xs text-muted-foreground tabular-nums">
          {formatSmartTime(log.createdAt, t)}
        </p>
      </div>
    </div>
  );
}
