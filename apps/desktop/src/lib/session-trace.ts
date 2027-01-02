import type { RequestLog } from "./v2-api";

export interface TraceSession {
  completed?: boolean;
  agentId: string;
  projectId: string;
  projectName?: string;
  title?: string | null;
  sessionId: string;
  lastActivityAt: string;
}
export interface Trace { turns: Turn[]; partial: boolean }
export interface Turn {
  start: number;
  end: number;
  preview?: string;
  steps: Step[];
  window?: number | null;
  context?: number | null;
}
export interface Step {
  at: number;
  end?: number | null;
  kind: "model" | "tool" | "wait" | "finish" | "summary" | "result";
  actions?: string[];
  name?: string | null;
  issue?: string | null;
  usage?: {input: number; output: number; read?: number | null; write?: number | null} | null;
  purpose?: string | null;
  exit?: number | null;
  request?: RequestLog;
}

export function gatewayTurns(requests: RequestLog[]): Turn[] {
  const turns = new Map<string, Turn>();
  for (const r of requests) {
    // createdAt is the insert time. For streams this precedes final usage.
    const at = Date.parse(r.createdAt) - (r.durationMs ?? 0);
    const end = r.trace?.completedMs != null ? at + r.trace.completedMs : undefined;
    const key = JSON.stringify([r.conversationId, r.turnId || r.id]);
    const turn: Turn = turns.get(key) ?? {start:at, end:at, steps:[]};
    turn.start = Math.min(turn.start, at);
    turn.end = Math.max(turn.end, end ?? Date.parse(r.createdAt));
    const read = r.cacheReadInputTokens, write = r.cacheCreationInputTokens;
    const usage = r.usageSource === "reported" && r.inputTokens != null && r.outputTokens != null
      ? {input:r.inputTokens + (read ?? 0) + (write ?? 0), output:r.outputTokens, read, write} : undefined;
    turn.steps.push({at, end, kind:"model", name:r.modelName, request:r, usage,
      issue: !r.statusCode || r.statusCode < 200 || r.statusCode >= 400 ? "modelFailed" : null});
    turns.set(key, turn);
  }
  return Array.from(turns.values()).sort((a,b)=>a.start-b.start).map(turn => ({
    ...turn, steps:turn.steps.sort((a,b)=>a.at-b.at),
  }));
}

export function elapsed(steps: Step[], kind: Step["kind"]) {
  const spans = steps.filter(s=>s.kind===kind && s.end!=null).sort((a,b)=>a.at-b.at);
  if (!spans.length) return null;
  let end = -Infinity, total = 0;
  for (const s of spans) {
    total += Math.max(0, s.end! - Math.max(end, s.at));
    end = Math.max(end, s.end!);
  }
  return total;
}

export function modelSummary(steps: Step[]) {
  const models = steps.filter(s => s.kind === "model");
  return {
    count: models.length,
    names: [...new Set(models.flatMap(s => s.name ? [s.name] : []))],
    // A partial sum would understate the time taken by the whole turn.
    duration: models.every(s => s.end != null) ? elapsed(models, "model") : null,
  };
}

export function usageTotals(steps: Step[]) {
  const samples = steps.flatMap(s=>s.usage ? [s.usage] : []);
  function sum(key:"input"|"output"|"read"|"write") {
    return samples.length && samples.every(u=>u[key]!=null)
      ? samples.reduce((n,u)=>n+u[key]!,0) : null;
  }
  const input=sum("input"), output=sum("output");
  return {input,output,read:sum("read"),write:sum("write"),total:(input??0)+(output??0),count:samples.length};
}

export function findings(turn: Turn) {
  const issues: {index:number; code:string}[] = [];
  let previous: number | undefined;
  turn.steps.forEach((s,index)=>{
    const add = (code:string)=>issues.push({index,code});
    if (s.issue) add(s.issue);
    if (s.request?.trace?.fallbackStatus) add("fallback");
    if (s.request?.trace?.optionRetry) add("retry");
    if (s.kind==="model" && s.end!=null && s.end-s.at>10000) add("slow");
    if (s.kind==="wait" && s.end!=null && s.end-s.at>60000) add("longWait");
    if (s.kind==="model" && s.usage) {
      if (previous && s.usage.input >= previous*2) add("growth");
      previous=s.usage.input;
    }
  });
  if(turn.window && turn.context && turn.context>=turn.window*0.9 && turn.steps.length)
    issues.push({index:turn.steps.length-1,code:"full"});
  return issues;
}
