import test from "node:test";
import assert from "node:assert/strict";
import { enrich, matches, sessionTitleKey, stats } from "../src/lib/request-analysis.ts";
import { points, totals } from "../src/lib/overview.ts";

const id="a0000000-0000-0000-0000-000000000000";
const log={agentId:"codex",sessionId:"cli-session-12-33",projectId:"one",conversationName:"Agent conversation",usageSource:"reported",inputTokens:12,outputTokens:5};
const titles=new Map([[sessionTitleKey("codex",id),{title:"Release notes"}]]);
test("native title follows the thread across launchers, never siblings or other agents",()=>{
  const row=enrich({...log,correlationId:"thread:"+id},{},titles);
  assert.equal(row.title,"Release notes");
  assert.equal(row.key,enrich({...log,sessionId:"cli-session-22-4",correlationId:"thread:"+id},{}).key);
  assert.ok(matches(row,{rawSession:id}));
  assert.equal(enrich({...log,conversationId:id},{},titles).title,row.title);
  assert.equal(enrich({...log,conversationId:id,agentId:"claude"},{},titles).title,"");
  const sibling=enrich({...log,conversationId:id,correlationId:"thread:"+id.replace("a","b")},{},titles);
  assert.notEqual(sibling.key,row.key);
  assert.equal(sibling.title,"");
});
test("reported token totals agree with analytics and cache ratios exclude unreported prompts",()=>{
  const rows=[log,{...log,cacheReadInputTokens:6,cacheCreationInputTokens:2},{...log,usageSource:"estimated"}].map(r=>enrich(r,{}));
  assert.deepEqual(totals(rows),{tokens:42,requests:3,cache:30});
  assert.equal(stats(rows).measured,totals(rows).tokens);
  assert.equal(totals(rows.slice(-1)).tokens,undefined);
});
test("local period boundaries exclude later hours of the prior period across New Year",()=>{
  const now=new Date(2027,0,1,10,15);
  const rows=[[-1,10,16],[-1,10,14],[0,0,0],[0,10,14],[-7,10,14],[-7,11,0]].map(([d,h,m])=>
    enrich({...log,createdAt:new Date(2027,0,d+1,h,m).toISOString()},{}));
  const today=points(rows,now,"today");
  assert.equal(today.length,11);
  assert.equal(today[10].previous.length,1);
  assert.equal(today[0].current.length,1);
  const week=points(rows,now,"7days");
  assert.equal(week[6].previous.length,1);
  assert.equal(week[6].current.length,2);
  assert.equal(week[5].current.length,2);
});
