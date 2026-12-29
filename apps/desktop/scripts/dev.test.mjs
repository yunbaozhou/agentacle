import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";

for (const detached of [false, true]) {
  test(`dev supervisor records child exit (detached=${detached})`, async (t) => {
    const dir = mkdtempSync(join(tmpdir(), "agentacle-dev-"));
    // Windows can briefly retain the child process's working directory after exit.
    t.after(() => rm(dir, { recursive: true, force: true, maxRetries: 10 }));
    mkdirSync(join(dir, "scripts"));
    mkdirSync(join(dir, "src-tauri"));
    const script = join(dir, "scripts/dev.mjs");
    copyFileSync(new URL("./dev.mjs", import.meta.url), script);
    const config = join(dir, "src-tauri/tauri.conf.json");
    writeFileSync(config, JSON.stringify({ build: { devUrl: "http://localhost:9876" } }));
    const windows = process.platform === "win32";
    writeFileSync(join(dir, windows ? "npx.cmd" : "npx"),
      windows ? "@echo off\r\necho child-output\r\nexit /b 7\r\n" : "#!/bin/sh\necho child-output\nexit 7\n",
      { mode: 0o755 });
    const env = { ...process.env, APPDATA: dir, CARGO_HOME: dir };
    // Only the fixture can resolve as npx.
    for (const key of Object.keys(env)) if (key.toLowerCase() === "path") delete env[key];
    env.PATH = dir;
    const result = spawnSync(process.execPath, [script, ...(detached ? ["--detach"] : [])],
      { cwd: dir, env, encoding: "utf8", timeout: 10000 });
    assert.equal(result.status, detached ? 0 : 7, result.stderr);
    const log = join(dir, "Agentacle/logs/desktop-dev.log");
    for (let i = 0; i < 100; i++) {
      if (existsSync(log) && readFileSync(log, "utf8").includes("supervisor exit")) break;
      await delay(50);
    }
    const events = readFileSync(log, "utf8");
    assert.match(events, /tauri launcher exit code=7/);
    assert.match(events, /supervisor exit code=7/);
    assert.doesNotMatch(events, /child-output/);
    assert.equal(JSON.parse(readFileSync(config, "utf8")).build.devUrl, "http://localhost:9876");
  });
}
