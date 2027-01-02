import test from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { addAssignment, connectionBlock } from "../src/components/providers/connection-assignment.ts";
import { launchSelection, singleChatModel, recommendModels } from "../src/components/runtimes/model-selection.ts";

const provider = {
  id: "shared", agentId: "claude", agentIds: ["claude", "gemini"], name: "Shared",
  protocolType: "openai-compatible", authType: "api-key", authHeader: "Authorization",
  baseUrl: "https://example.invalid", remark: "team", enabled: true, updatedAt: "1",
  responsesApi: "native",
};
const model = { id: "one", providerInstanceId: provider.id, enabled: true, modelName: "chat" };

test("reuse appends a single agent and only submits non-secret connection metadata", () => {
  const patch = addAssignment(provider, provider, "codex");
  assert.deepEqual(patch, {
    id: "shared", agentIds: ["claude", "gemini", "codex"], name: "Shared",
    protocolType: "openai-compatible", authType: "api-key", authHeader: "Authorization",
    baseUrl: "https://example.invalid", remark: "team",
  });
  assert.deepEqual(provider.agentIds, ["claude", "gemini"]);
  assert.equal(addAssignment(provider, provider, "claude"), undefined);
});

test("a disabled, deleted or changed connection cannot be assigned from a stale selection", () => {
  for (const current of [undefined, { ...provider, enabled: false }, { ...provider, updatedAt: "2" },
    { ...provider, id: "other" }]) {
    assert.equal(addAssignment(provider, current, "codex"), undefined);
  }
});

test("reuse respects WorkBuddy protocol and local model-list requirements", () => {
  assert.equal(connectionBlock({ ...provider, protocolType: "anthropic" }, "workbuddy", [model]), "providerLibrary.workbuddyProtocol");
  for (const id of ["workbuddy", "deepseek-harness"]) {
    assert.ok(connectionBlock(provider, id, []));
    assert.ok(connectionBlock(provider, id, [{ ...model, enabled: false }]));
    assert.ok(connectionBlock(provider, id, [model, model]));
    assert.ok(addAssignment(provider, provider, id, [model]));
  }
});

test("quick setup only prefills one enabled chat model, including Claude roles", () => {
  assert.equal(singleChatModel([]), "");
  assert.equal(singleChatModel([model, { ...model, modelName: "other" }]), "");
  assert.equal(singleChatModel([{ ...model, modelName: "text-embedding" }]), "");
  assert.equal(singleChatModel([model, { ...model, enabled: false }]), "chat");
  assert.deepEqual(recommendModels([model], ["sonnet", "haiku"]), { sonnet: "chat", haiku: "chat" });
});

const plan = { agentId: "claude", id: "primary", providerInstanceId: "shared", enabled: true, isDefault: true };
const other = { ...plan, id: "secondary", isDefault: false };
test("project selection takes priority, then default, then first eligible plan in CLI order", () => {
  const select = (plans, pin) => launchSelection("claude", plans, [provider], undefined, pin).selected;
  assert.equal(select([other, plan]), plan);
  assert.equal(select([other, plan], other.id), other);
  assert.equal(select([{ ...plan, enabled: false }, other]), other);
  assert.equal(select([plan, other], "removed"), undefined);
  assert.equal(select([plan, { ...other, agentId: "codex" }], other.id), undefined);
  assert.equal(select([plan, { ...other, enabled: false }], other.id), undefined);
});

test("unavailable provider or legacy model cannot silently redirect a pinned project", () => {
  const legacy = { ...other, modelId: model.id };
  const select = (instance, models) => launchSelection("claude", [plan, legacy], [instance],
    new Map([[instance.id, models]]), legacy.id).selected;
  assert.equal(select(provider, [model]), legacy);
  assert.equal(select({ ...provider, enabled: false }, [model]), undefined);
  assert.equal(select({ ...provider, agentIds: ["gemini"] }, [model]), undefined);
  assert.equal(select(provider, [{ ...model, enabled: false }]), undefined);
  assert.equal(select(provider, []), undefined);
});

test("setup pages have localized navigation and action labels", () => {
  for (const lang of ["zh", "en", "ja"]) {
    const messages = JSON.parse(readFileSync(new URL(`../src/i18n/${lang}.json`, import.meta.url)));
    for (const key of ["agents", "providers", "runtimes", "deck.connectionsGroup", "connections.manage",
      "connections.reuse", "connections.apply", "plans.quick", "plans.project", "wb.follow", "wb.connect"]) {
      assert.ok(key.split(".").reduce((obj, name) => obj?.[name], messages), lang + " " + key);
    }
  }
});
