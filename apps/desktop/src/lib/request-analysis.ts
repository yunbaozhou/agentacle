import type { RequestLog, TimeRange, RequestScope } from "./v2-api";

export const dimensions = ["agent", "project", "session", "model", "provider", "runtime"] as const;
export type Dimension = typeof dimensions[number];
export type Period = TimeRange | "all" | "custom" | "yesterday";
export type Filters = Partial<Record<Dimension | "source" | "status" | "issue" | "bucket" | "search" | "code" | "rawSession", string>>;
export interface ViewState {
  tab: string;
  period: Period;
  start: string;
  end: string;
  filters: Filters;
  group: Dimension;
  sort: string;
  mode: string;
  metric: string;
  page: number;
  split?: string;
}

export function dateKey(d: Date) {
  return [d.getFullYear(), String(d.getMonth()+1).padStart(2,"0"), String(d.getDate()).padStart(2,"0")].join("-");
}
export function dates(period: Period, start: string, end: string, now = new Date()) {
  if (period === "all") return {};
  if (period === "custom") return {dateStart:start,dateEnd:end};
  const from = new Date(now);
  from.setDate(now.getDate() - ({ today:0, yesterday:1, "7days":6, "30days":29 })[period]);
  return {dateStart:dateKey(from),dateEnd:dateKey(period === "yesterday" ? from : now)};
}
export function scopeFilters(s?: RequestScope): Filters {
  return {agent:s?.agentId, project:s?.projectId, rawSession:s?.sessionId, provider:s?.providerInstanceId, runtime:s?.runtimeId};
}

export function nativeThread(r: RequestLog) {
  return r.correlationId?.match(/^thread:([0-9a-f]{8}-(?:[0-9a-f]{4}-){3}[0-9a-f]{12})$/i)?.[1].toLowerCase();
}

export function sessionReference(r:RequestLog) {
  return nativeThread(r) || (r.sessionId && !/^(cli|gateway)-session-/.test(r.sessionId) ? r.sessionId : r.conversationId);
}

export function identity(r: RequestLog) {
  const thread = nativeThread(r);
  if (thread) return JSON.stringify([r.agentId,r.projectId,thread,null]);
  const realSession = r.sessionId && !r.sessionId.startsWith("gateway-session-") ? r.sessionId : "";
  const explicit = r.trace ? r.trace.identity === "conversation" :
    !!r.conversationId && !/^(conversation-\d+-\d+-\d+|gateway-session-.*)$/.test(r.conversationId);
  if (r.trace && !realSession && !["conversation","session"].includes(r.trace.identity)) return "";
  if (!realSession && !(explicit && r.conversationId)) return "";
  return JSON.stringify([r.agentId,r.projectId,realSession,explicit ? r.conversationId : null]);
}

export function sessionTitleKey(agentId?:string|null, sessionId?:string|null) {
  return agentId && sessionId ? JSON.stringify([agentId,/^[a-f0-9-]{36}$/i.test(sessionId) ? sessionId.toLowerCase() : sessionId]) : "";
}

// Labels can be inferred from input by the gateway. Never display control blocks
// or use text as an identity. A missing client ID stays unlinked.
function displayTitle(value?:string|null) {
  const title=value?.trim().replace(/^Agent conversation - /i,"").replace(/\s+/g," ");
  if (!title || /[<>]|^(?:[\[{]|(?:agent|claude code|codex|workbuddy) conversation$|user request$|system:)|(?:bearer\s|sk-|api[_ -]?key|password|token\s*[:=])/i.test(title)) return "";
  return title;
}

export type Links = Record<string,string>;
export const linkKey = "agt.project-links.v1";
export function projectLinks():Links {
  try {return JSON.parse(localStorage.getItem(linkKey) || "{}") || {}} catch {return {}}
}
export function enrich(
  r: RequestLog,
  links: Links,
  sessionDescriptions: ReadonlyMap<string,{title?:string|null;projectName?:string}> = new Map(),
) {
  const key = identity(r);
  const agent = r.agentId || r.agentName || "—";
  // Local titles come from explicit Workbench metadata, never prompt contents.
  const thread = nativeThread(r);
  const local = thread ? sessionDescriptions.get(sessionTitleKey(r.agentId,thread)) :
    sessionDescriptions.get(sessionTitleKey(r.agentId,r.conversationId)) ??
    sessionDescriptions.get(sessionTitleKey(r.agentId,r.sessionId));
  const project = r.projectId || (key && links[key]) || "";
  const day = new Date(r.createdAt);
  const hour=dateKey(day)+" "+String(day.getHours()).padStart(2,"0");
  const slot=hour+(day.getMinutes()<30?":00":":30");
  const title=displayTitle(local?.title) || displayTitle(r.conversationName);
  return {
    r, key, title, slot, agent, linked: project,
    sessionProjectName: r.projectName || local?.projectName || "",
    project:project || JSON.stringify(["unlinked",agent]),
    session:key || JSON.stringify(["period",agent,project,r.modelName,slot]),
    model:r.modelName || "—", provider:r.providerInstanceId || r.providerName || "—",
    runtime:r.runtimeId || r.runtimeName || "—",
    day:dateKey(day), hour,
    ms:r.trace?.completedMs ?? r.durationMs,
    ok:(r.statusCode ?? 0)>=200 && (r.statusCode ?? 0)<400,
    measured:r.usageSource === "reported" ? (r.inputTokens??0)+(r.outputTokens??0)+(r.cacheReadInputTokens??0)+(r.cacheCreationInputTokens??0) : 0,
    estimate:r.usageSource === "estimated" ? (r.estimatedInputTokens??0)+(r.estimatedOutputTokens??0) : 0,
  };
}
export type Row = ReturnType<typeof enrich>;
export const issues = {
  failed:(x:Row)=>!x.ok,
  slow:(x:Row)=>(x.ms??0)>10000,
  estimated:(x:Row)=>x.r.usageSource==="estimated",
  incomplete:(x:Row)=>!["estimated","reported"].includes(x.r.usageSource),
  unpriced:(x:Row)=>!!x.r.cost.unpriced,
  fallback:(x:Row)=>!!x.r.trace?.fallbackStatus,
  retry:(x:Row)=>!!x.r.trace?.optionRetry,
  unlinked:(x:Row)=>!x.linked,
  independent:(x:Row)=>!x.key,
};
export function matches(x: Row, f: Filters) {
  return dimensions.every(d=>!f[d] || x[d]===f[d]) &&
    (!f.rawSession || x.r.sessionId===f.rawSession || (nativeThread(x.r)??x.r.conversationId)===f.rawSession) &&
    (!f.bucket || f.bucket===x.day || f.bucket===x.hour) &&
    (!f.code || String(x.r.statusCode??0)===f.code) &&
    (!f.source || x.r.usageSource===f.source) &&
    (!f.status || (f.status==="success")===x.ok) &&
    (!f.issue || issues[f.issue as keyof typeof issues](x)) &&
    (!f.search || [x.agent,x.r.agentName,x.linked,x.r.projectName,x.model,x.r.runtimeName,x.r.providerName,x.provider,nativeThread(x.r),x.r.id,x.r.sessionId,x.r.conversationId,x.r.requestPath,x.title,x.slot,x.r.projectPath].join(" ").toLowerCase().includes(f.search.toLowerCase()));
}
export function groupRows(rows:Row[], key:(x:Row)=>string) {
  const map = new Map<string,Row[]>();
  for (const row of rows) {
    const k = key(row);
    const existing = map.get(k);
    if (existing) existing.push(row);
    else map.set(k,[row]);
  }
  return Array.from(map,([id,items])=>({id,items}));
}

export function stats(rows:Row[]) {
  const sum = (get:(x:Row)=>number|null|undefined)=>rows.reduce((s,x)=>s+(get(x)??0),0);
  const times = rows.flatMap(x=>x.ms==null?[]:[x.ms]).sort((a,b)=>a-b);
  const count = rows.length;
  const failed = sum(x=>Number(!x.ok));
  return {
    count, failed, failure:count ? failed/count : 0,
    reported:sum(x=>Number(x.r.usageSource==="reported")),
    coverage:count ? sum(x=>Number(x.r.usageSource==="reported"))/count : 0,
    measured:sum(x=>x.measured), estimate:sum(x=>x.estimate),
    input:sum(x=>x.r.inputTokens),output:sum(x=>x.r.outputTokens),
    read:sum(x=>x.r.cacheReadInputTokens),write:sum(x=>x.r.cacheCreationInputTokens),
    avg:times.length ? Math.round(sum(x=>x.ms)/times.length) : null,
    p95:times[Math.ceil(times.length*.95)-1] ?? null,
    slow:sum(x=>Number(issues.slow(x))),
  };
}
export function comparable(rows:Row[]) {
  return groupRows(rows.filter(x=>x.key && x.r.contextReuseEligibleTokens!=null &&
      (!x.r.trace || ["session","conversation"].includes(x.r.trace.identity))),
    x=>JSON.stringify([x.key,x.provider,x.model])).filter(g=>g.items.length>1).flatMap(g=>g.items);
}
