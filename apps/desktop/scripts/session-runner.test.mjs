import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import postcss from "postcss";
import { sessionGroups, visibleSessions } from "../src/components/dashboard/chat-groups.ts";
import { localReference } from "../src/components/dashboard/chat-reference.ts";
import { followUpRoute, manualCards, startWorkbuddyTask, syncApprovals, waitingForReply } from "../src/components/dashboard/chat-waiting.ts";

const source = path => readFileSync(new URL(`../src/${path}`, import.meta.url), "utf8");

test("session approval drains pending and later commands and edits once, leaving all other decisions visible", () => {
  const command = { id: "cmd", kind: "command", choices: ["accept", "cancel"] };
  const files = { ...command, id: "edit", kind: "files" };
  const manual = [
    { ...command, id: "restricted", choices: ["decline", "cancel"] },
    { ...files, id: "unsupported", choices: ["acceptForSession"] },
    { id: "ask", kind: "question", choices: ["answer", "skip"] },
    { ...command, id: "tool", kind: "tool" },
  ];
  const cards = [command, ...manual, files];
  const chat = { run: "first", progress: { cards } };
  const threads = { chat, other: { run: "other", progress: { cards: [{ ...command, id: "other" }] } } };
  const calls = [];
  let sent = new Set();
  const sync = () => { sent = syncApprovals(threads, sent, (...args) => calls.push(args)); };
  sync();
  assert.deepEqual(calls, []);
  assert.deepEqual(manualCards(chat), cards);
  chat.autoApprove = true;
  sync();
  assert.deepEqual(manualCards(chat), manual);
  chat.progress.cards = [...cards, { ...command, id: "late" }];
  sync();
  sync();
  assert.deepEqual(calls, [["chat", "first", "cmd"], ["chat", "first", "edit"], ["chat", "first", "late"]]);
  chat.run = undefined;
  sync();
  assert.equal(sent.size, 0);
  assert.equal(manualCards(chat), undefined);
  chat.run = "second";
  chat.progress.cards = [{ ...files, id: "next" }];
  sync();
  assert.deepEqual(calls.at(-1), ["chat", "second", "next"]);
  chat.autoApprove = false;
  chat.progress.cards = [command];
  sync();
  assert.equal(calls.length, 4);
  assert.deepEqual(manualCards(chat), [command]);
});

test("chat references decode Windows Markdown paths and preserve encoded filename characters", () => {
  for (const href of ["E:%5Cout%5C图%20%231.png", "E:\\out\\图 %231.png", "file://E:/out/图%20%231.png"]) {
    assert.deepEqual(localReference(href), { path: "E:/out/图 #1.png", line: 0 });
  }
  assert.deepEqual(localReference("file:///E:/out/page.html?view=1#L7"), { path: "/E:/out/page.html", line: 7 });
  assert.deepEqual(localReference("file://localhost/tmp/a.svg"), { path: "/tmp/a.svg", line: 0 });
  assert.deepEqual(localReference("src/app.ts:3:5"), { path: "src/app.ts", line: 3 });
});

test("chat references reject network shares, device paths and non-file schemes", () => {
  for (const href of ["file://server/share/a.png", "//server/share", "%5C%5Cserver%5Cshare", "file:////server/share", "javascript:alert(1)", "data:text/plain,abc", "\\\\?\\C:\\test"]) {
    assert.equal(localReference(href), undefined);
  }
});

test("projects keep sessions across dates in one list in activity order", () => {
  const row = (id, path, day = 1) => ({ id, path, date: new Date(2026, 0, day), s: {} });
  const [recent, ...groups] = sessionGroups([
    row("1", "/a/app"), row("2", "/b/app"), row("3", "/a/app", 0), row("4", "/a/app", -1),
  ], new Set(), item => item.path);
  assert.deepEqual(groups.map(g => g.path), ["/a/app", "/b/app"]);
  assert.deepEqual(recent.rows.map(r => r.id), ["1", "2", "3", "4"]);
  assert.equal(recent.rows[0], groups[0].rows[0]);
  assert.deepEqual(groups[0].rows.map(r => r.id), ["1", "3", "4"]);
});

test("Recent merges ungrouped and project sessions in activity order", () => {
  const groups = sessionGroups([
    { id: "new", s: {} }, { id: "project", s: {}, path: "/app" }, { id: "old", s: {} },
  ], new Set(), item => item.path);
  assert.equal(groups.length, 2);
  const recent = groups.find(group => group.label === "otherSessions");
  assert.deepEqual(recent.rows.map(row => row.id), ["new", "project", "old"]);
});

test("long lists expand in batches and keep a distant selection visible once", () => {
  const rows = Array.from({ length: 20 }, (_, i) => ({ id: String(i) }));
  assert.deepEqual(visibleSessions(rows.slice(0, 5), "", 0), { visible: rows.slice(0, 5), remaining: 0 });
  assert.equal(visibleSessions(rows, "", 0).remaining, 15);
  assert.deepEqual(visibleSessions(rows, "12", 1), { visible: rows.slice(0, 15), remaining: 5 });
  assert.deepEqual(visibleSessions(rows, "12", 2), { visible: rows, remaining: 0 });
  assert.deepEqual(visibleSessions(rows, "12", 0), { visible: [...rows.slice(0, 5), rows[12]], remaining: 14 });
});

test("Pinned is first and lists sessions from different projects directly in activity order", () => {
  const date = new Date();
  const row = { date, s: { pinned: true } };
  const groups = sessionGroups([
    { ...row, id: "hidden" }, { ...row, id: "pin-b" }, { ...row, id: "ask", prompt: true }, { ...row, id: "pin-a" },
    { id: "custom", date, s: {} }, { id: "temporary", date, s: {} },
  ], new Set(["hidden"]), item => item.id === "temporary" ? undefined : item.id === "pin-b" ? "/b" : "custom:work");
  assert.deepEqual(groups.map(g => g.label ?? g.path), ["pinned", "otherSessions", "decisions", "custom:work", "removed"]);
  assert.deepEqual(groups[0], { id: "pinned", label: "pinned", path: undefined,
    rows: [{ ...row, id: "pin-b" }, { ...row, id: "pin-a" }] });
  assert.deepEqual(groups[1].rows.map(r => r.id), ["custom", "temporary"]);
  assert.equal(groups[1].rows[0], groups[3].rows[0]);
});

test("Recent includes active and finished work across agents and leaves drafts accessible elsewhere", () => {
  const rows = [
    { id: "blank", unsent: true, s: {} },
    { id: "draft", unsent: true, path: "/app", s: {} },
    { id: "running", path: "/app", s: { agentId: "claude" } },
    { id: "failed", path: "/app", s: { agentId: "codex" } },
    { id: "completed", s: { agentId: "workbuddy" } },
  ];
  const groups = sessionGroups(rows, new Set(), item => item.path);
  assert.deepEqual(groups[0].rows, rows.slice(2));
  assert.deepEqual(groups.find(g => g.label === "new").rows, [rows[0]]);
  assert.deepEqual(groups.find(g => g.path === "/app").rows, rows.slice(1, 4));
});

test("follow-ups show thinking immediately and keep it across the user echo", () => {
  const previous = { health: "green", lastActivityAt: new Date(900).toISOString() };
  const view = { messages: [{ role: "assistant", at: 900 }], completedAt: previous.lastActivityAt };
  for (const delivery of [{ sending: true }, { submittingQueue: true }]) {
    assert.equal(waitingForReply(delivery, view, previous, false), true);
  }
  const sent = { awaitingSince: 1000 };
  assert.equal(waitingForReply(sent, view, previous, false), true);
  view.messages.push({ role: "user", at: 1010 });
  assert.equal(waitingForReply(sent, view, undefined, false), true);
  const running = { health: "blue", phase: "running", lastActivityAt: new Date(1020).toISOString() };
  assert.equal(waitingForReply(sent, view, running, false), true);
  assert.equal(waitingForReply(sent, view, { ...running, phase: "running_tool" }, false), false);
  view.messages.push({ role: "assistant", at: 1030 });
  assert.equal(waitingForReply(sent, view, running, false), false);
});

test("unsent, interrupted and finished turns do not keep optimistic thinking", () => {
  const sent = { awaitingSince: 1000 };
  const completedAt = new Date(1100).toISOString();
  assert.equal(waitingForReply({ deferred: {} }, undefined, undefined, false), false);
  assert.equal(waitingForReply({ submittingQueue: true, outcome: "failed" }, undefined, undefined, false), false);
  assert.equal(waitingForReply(sent, { messages: [], completedAt }, undefined, false), false);
  assert.equal(waitingForReply(sent, { messages: [], failure: "failed" }, undefined, false), false);
  assert.equal(waitingForReply(sent, undefined, undefined, true), false);
  assert.equal(waitingForReply(sent, undefined, { health: "gray", lastActivityAt: completedAt }, false), false);
});

test("WorkBuddy opens only after copying the exact draft and receives no message arguments", async () => {
  const calls = [];
  const copy = async text => { await Promise.resolve(); calls.push(text); };
  const open = async (...args) => { calls.push(args); return 123; };
  const fail = async () => { throw new Error("unavailable"); };
  assert.equal(await startWorkbuddyTask("  ", copy, open), "copyFailed");
  assert.equal(await startWorkbuddyTask("first", fail, open), "copyFailed");
  assert.deepEqual(calls, []);
  assert.equal(await startWorkbuddyTask("first", copy, fail), "workbuddyNewFailed");
  assert.equal(await startWorkbuddyTask("  task\n内容 ", copy, open), 123);
  assert.deepEqual(calls, ["first", "  task\n内容 ", []]);
});

test("busy status is refreshed before routing and idle sessions send directly", () => {
  const completed = { reason: null, live: false };
  const stale = { reason: "busy", live: false };
  assert.equal(followUpRoute(completed, false, false, false, false), "send");
  assert.equal(followUpRoute(stale, false, false, false, false), "defer");
  assert.equal(followUpRoute({ reason: "codexLocked" }, false, false, true, false), "queue");
  assert.equal(followUpRoute(completed, false, false, false, true), "live");
  assert.equal(followUpRoute(completed, false, true, false, false), "defer");
});

test("request attachment cards can grow beyond the message action button size", () => {
  const css = postcss.parse(source("components/dashboard/session-chat.css"));
  const card = css.nodes.find(node => node.selector === ".sc-request-files button");
  const image = css.nodes.find(node => node.selector === ".sc-request-files img");
  assert.match(card.toString(), /height:\s*auto/);
  assert.match(card.toString(), /width:\s*auto/);
  assert.match(image.toString(), /object-fit:\s*contain/);
});

test("the file reader shares workspace width with the conversation and composer", () => {
  const chat = source("components/dashboard/session-chat.tsx");
  const reader = source("components/dashboard/chat-text.tsx");
  assert.match(chat, /<ChatWorkspace\b[\s\S]*?<footer>[\s\S]*?<\/ChatWorkspace>/);
  assert.match(reader, /<main>[\s\S]*?<\/main>[\s\S]*?role="separator"[\s\S]*?className="sc-reader"/);
  assert.doesNotMatch(reader, /<Sheet\b|<Dialog\b|createPortal\(/);
  const css = postcss.parse(source("components/dashboard/session-chat.css"));
  const panel = css.nodes.find(rule => rule.selector === ".sc-reader");
  assert.ok(panel);
  assert.doesNotMatch(panel.toString(), /position:\s*(fixed|absolute)/);
});

test("the active chat status uses only the looping octopus", () => {
  const chat = source("components/dashboard/session-chat.tsx");
  const status = chat.match(/<div\s+className=["']sc-status["'][\s\S]*?<\/div>/)?.[0];
  assert.ok(status, "Missing chat status");
  const runner = chat.match(/import\s+(\w+)\s+from\s+["']@\/(.*?\/octopus-v6-running\.svg)["']/);
  assert.ok(runner, "Missing running SVG import");
  const [, icon, asset] = runner;
  const images = status.match(/<img\b[^>]*>/g) ?? [];
  assert.equal(images.length, 1, "Do not add a static fallback to the running status");
  assert.ok(images[0].includes(`src={${icon}}`));
  assert.match(source(asset), /<animateTransform\b[^>]*repeatCount="indefinite"/);
});

test("the composer pet follows the current session and turns at the ends of the input", () => {
  const chat = source("components/dashboard/session-chat.tsx");
  assert.match(chat, /<ComposerPet running=\{!!status\} \/>\s*<div className="sc-compose"/);
  const pet = source("components/composer-pet.tsx");
  assert.match(pet, /data-running=\{running\}/);
  assert.match(pet, /src=\{running \? runningIcon : appIcon\}/);
  const css = postcss.parse(source("components/composer-pet.css"));
  const motion = css.nodes.find(node => node.selector === ".sc-pet[data-running=true] img");
  assert.match(motion?.toString() ?? "", /sc-pet-run[^,]*infinite alternate,\s*sc-pet-turn[^;]*infinite/);
});

test("the passive overlay shares the session pet and follows only its activity flag", () => {
  const widget = source("widget.tsx");
  assert.match(widget, /<ComposerPet running=\{running\}/);
  assert.match(widget, /location.hash === "#running"/);
  assert.match(widget, /addEventListener\("hashchange", sync\)/);
  assert.match(widget, /removeEventListener\("hashchange", sync\)/);
  const css = source("components/composer-pet.css");
  assert.match(css, /sc-pet-run 5s linear infinite alternate,sc-pet-turn 10s step-end infinite/);
  assert.match(css, /translate:calc\(100% - 100cqw\)/);
});

test("reduced motion does not hide or replace the running indicator", () => {
  const css = postcss.parse(source("components/dashboard/session-chat.css") + source("components/composer-pet.css"));
  css.walkAtRules("media", media => {
    if (!/prefers-reduced-motion\s*:\s*reduce\b/.test(media.params)) return;
    media.walkRules(/\.sc-(status|runner|pet)\b/, rule => {
      rule.walkDecls(/^(display|visibility|content|opacity|animation)$/, decl => {
        assert.doesNotMatch(decl.value, /^(?:none$|hidden$|0$|url\()/, rule.toString());
      });
    });
  });
});
