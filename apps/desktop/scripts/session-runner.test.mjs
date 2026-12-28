import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import postcss from "postcss";
import { followUpRoute, waitingForReply } from "../src/components/dashboard/chat-waiting.ts";

const source = path => readFileSync(new URL(`../src/${path}`, import.meta.url), "utf8");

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

test("busy status is refreshed before routing and idle sessions send directly", () => {
  const completed = { reason: null, live: false };
  const stale = { reason: "busy", live: false };
  assert.equal(followUpRoute(completed, false, false, false, false), "send");
  assert.equal(followUpRoute(stale, false, false, false, false), "defer");
  assert.equal(followUpRoute({ reason: "codexLocked" }, false, false, true, false), "queue");
  assert.equal(followUpRoute(completed, false, false, false, true), "live");
  assert.equal(followUpRoute(completed, false, true, false, false), "defer");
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
