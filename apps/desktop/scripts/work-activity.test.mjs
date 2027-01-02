import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import postcss from "postcss";
import { taskPriority, recentCompletions, activityDay, currentTaskTitles, targetKey } from "../src/components/dashboard/work-activity.ts";

test("current tasks match titles by agent, trace project and session, keeping project names separate", () => {
  const task = {agentId:"codex",projectId:"repo",traceProjectId:"hash",sessionId:"one"};
  const other = {...task,sessionId:"two"};
  const trace = {...task,projectId:"hash",projectName:"repo",title:"修复会话列表"};
  const titles = currentTaskTitles([task,other], [
    trace, {...trace,agentId:"workbuddy",title:"another agent"},
    {...trace,projectId:"other",title:"another project"}, {...trace,sessionId:"two",title:"repo"},
  ]);
  assert.equal(titles.get(targetKey(task)), "修复会话列表");
  assert.equal(titles.get(targetKey(other)), null);
});

test("approvals and input come before errors and active sessions", () => {
  const statuses = [
    {health:"blue",phase:"running"}, {health:"red",phase:"failed"},
    {health:"amber",phase:"waiting_for_input"}, {health:"amber",phase:"waiting_for_permission"},
  ];
  assert.deepEqual(statuses.map(taskPriority),[3,2,1,0]);
});

test("recent work requires a completion, excludes reopened sessions and deduplicates by project", () => {
  const row={agentId:"codex",projectId:"p1",sessionId:"1",completed:true,lastActivityAt:"2027-01-01T08:15:00Z"};
  const latest={...row,lastActivityAt:"2027-01-01T09:15:00Z"};
  const active={...row,sessionId:"2"};
  const other={...row,projectId:"p2"};
  assert.deepEqual(recentCompletions([row,active,other,latest,{...row,sessionId:"3",completed:false},
    {...row,sessionId:"4",lastActivityAt:"invalid"}],[active]),[latest,other]);
});

test("timeline uses local calendar days across the year boundary", () => {
  const now=new Date(2027,0,1,0,5);
  assert.equal(activityDay(now,now),"analysis.today");
  assert.equal(activityDay(new Date(2026,11,31,23,59),now),"analysis.yesterday");
  assert.equal(activityDay(new Date(2026,11,30,23,59),now),"overview.earlier");
});

test("request table sticks to the page without a second vertical scroll container", () => {
  const source=path=>readFileSync(new URL("../src/components/"+path,import.meta.url),"utf8");
  const css=postcss.parse(source("analytics/request-view.css"));
  assert.doesNotMatch(source("logs/logs-page.tsx"),/className="rv-scroll"/);
  assert.ok(css.nodes.some(r=>r.selector===".rv-requests th"&&r.nodes.some(d=>d.prop==="position"&&d.value==="sticky")));
});
