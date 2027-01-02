import type { Row } from "./request-analysis";
import type { TimeRange } from "./v2-api";

export function dayOffset(now:Date, offset:number) {
  const date=new Date(now);
  date.setDate(now.getDate()+offset);
  return date;
}

export function periodDays(range:TimeRange) {
  return range==="today"?1:range==="7days"?7:30;
}

export function totals(rows:Row[]) {
  let read=0, prompt=0, tokens=0, samples=0;
  for(const row of rows) {
    const r=row.r;
    if(r.usageSource!=="reported") continue;
    tokens+=row.measured;
    samples++;
    if(r.cacheReadInputTokens!=null || r.cacheCreationInputTokens!=null) {
      read+=r.cacheReadInputTokens??0;
      prompt+=(r.inputTokens??0)+(r.cacheCreationInputTokens??0)+(r.cacheReadInputTokens??0);
    }
  }
  return {tokens:samples||!rows.length?tokens:undefined,requests:rows.length,cache:prompt?100*read/prompt:undefined};
}

export function points(rows:Row[],now:Date,range:TimeRange) {
  const days=periodDays(range);
  const hourly=days===1;
  const count=hourly?now.getHours()+1:days;
  const slots=Array.from({length:count},(_,i)=>{
    const date=dayOffset(now,i-count+1);
    return {time:hourly?String(i).padStart(2,"0")+":00":(date.getMonth()+1)+"/"+date.getDate(),
      current:[] as Row[],previous:[] as Row[]};
  });
  const cutoff=dayOffset(now,-days).getTime();
  const calendar=(d:Date)=>Date.UTC(d.getFullYear(),d.getMonth(),d.getDate());
  for(const row of rows) {
    const date=new Date(row.r.createdAt);
    const ago=(calendar(now)-calendar(date))/86400000;
    if(ago<0||ago>=2*days||date>now||(ago>=days&&date.getTime()>cutoff))continue;
    const index=hourly?date.getHours():days-1-ago%days;
    slots[index]?.[ago>=days?"previous":"current"].push(row);
  }
  return slots;
}
