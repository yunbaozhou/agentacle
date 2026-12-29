import { createServer } from "node:net";
import { spawn } from "node:child_process";
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const DESKTOP_DIR = resolve(__dirname, "..");
const TAURI_CONF = resolve(DESKTOP_DIR, "src-tauri/tauri.conf.json");
const DEVPORT_FILE = resolve(DESKTOP_DIR, ".devport");
const DEFAULT_PORT = 1420;

// Persist lifecycle metadata only. Child output may contain sensitive data.
const logDir = process.env.APPDATA
  ? resolve(process.env.APPDATA, "Agentacle", "logs")
  : resolve(DESKTOP_DIR, "../../target");
const launcherLog = resolve(logDir, "desktop-dev.log");
function record(event) {
  try {
    mkdirSync(logDir, { recursive: true });
    appendFileSync(launcherLog, `${new Date().toISOString()} pid=${process.pid} ${event}\n`);
  } catch {
    console.warn("[dev] Unable to write launcher log");
  }
}

// Detach the entire supervisor, keeping Tauri and Vite under its cleanup handler.
if (process.argv.includes("--detach")) {
  const supervisor = spawn(process.execPath, [fileURLToPath(import.meta.url)], {
    cwd: DESKTOP_DIR,
    detached: true,
    windowsHide: true,
    stdio: "ignore",
  });
  await new Promise((resolve, reject) => {
    supervisor.once("spawn", resolve);
    supervisor.once("error", reject);
  });
  supervisor.unref();
  console.log(`[dev] Started supervisor pid=${supervisor.pid}. Log: ${launcherLog}`);
  process.exit(0);
}

// ── ANSI colours ────────────────────────────────────────────────────────────
const c = {
  reset: "\x1b[0m",
  bold: "\x1b[1m",
  red: "\x1b[31m",
  green: "\x1b[32m",
  yellow: "\x1b[33m",
  blue: "\x1b[34m",
  magenta: "\x1b[35m",
  cyan: "\x1b[36m",
  dim: "\x1b[2m",
};

const log = {
  info: (msg) => console.log(`${c.cyan}[dev]${c.reset} ${msg}`),
  ok: (msg) => console.log(`${c.green}[dev]${c.reset} ${msg}`),
  warn: (msg) => console.log(`${c.yellow}[dev]${c.reset} ${msg}`),
  err: (msg) => console.error(`${c.red}[dev]${c.reset} ${msg}`),
};

// ── Port helpers ────────────────────────────────────────────────────────────
async function isPortFree(port) {
  // On Windows, 127.0.0.1 and ::1 are separate sockets — a stale process
  // listening on [::1]:port won't be detected by probing 127.0.0.1 alone.
  // Check both so we don't falsely report a port as free.
  for (const host of ["127.0.0.1", "::1"]) {
    const free = await new Promise((resolve) => {
      const srv = createServer();
      srv.once("error", () => resolve(false));
      srv.once("listening", () => srv.close(() => resolve(true)));
      srv.listen(port, host);
    });
    if (!free) return false;
  }
  return true;
}

async function findFreePort(start = DEFAULT_PORT, maxTries = 30) {
  for (let i = 0; i < maxTries; i++) {
    const port = start + i;
    if (await isPortFree(port)) return port;
    log.warn(`Port ${c.bold}${port}${c.reset}${c.yellow} is in use, trying next…`);
  }
  throw new Error(`No free port found in range ${start}–${start + maxTries - 1}`);
}

// ── .devport file ───────────────────────────────────────────────────────────
function writeDevPort(port) {
  writeFileSync(DEVPORT_FILE, String(port), "utf8");
}

// ── Tauri config sync ───────────────────────────────────────────────────────
function readTauriConf() {
  return JSON.parse(readFileSync(TAURI_CONF, "utf8"));
}

function writeTauriConf(conf) {
  writeFileSync(TAURI_CONF, JSON.stringify(conf, null, 2) + "\n", "utf8");
}

function syncDevUrl(port) {
  const conf = readTauriConf();
  const want = `http://localhost:${port}`;
  if (conf.build?.devUrl === want) {
    log.info(`tauri.conf.json already has correct devUrl (${want})`);
    return { changed: false, original: conf.build.devUrl };
  }
  const original = conf.build.devUrl;
  conf.build.devUrl = want;
  writeTauriConf(conf);
  log.ok(`tauri.conf.json devUrl → ${c.bold}${want}${c.reset}`);
  return { changed: true, original };
}

function restoreDevUrl(original) {
  try {
    const conf = readTauriConf();
    if (conf.build.devUrl !== original) {
      conf.build.devUrl = original;
      writeTauriConf(conf);
      log.info(`Restored tauri.conf.json devUrl → ${original}`);
    }
  } catch (e) {
    log.err(`Failed to restore tauri.conf.json: ${e.message}`);
  }
}

// ── Process management ──────────────────────────────────────────────────────
const children = new Set();
const isWindows = process.platform === "win32";

// Ensure `cargo`/`rustc` are reachable even if the launcher (IDE/terminal) was
// opened before Rust was installed and therefore inherited a stale PATH with no
// `.cargo/bin`. Tauri's CLI shells out to `cargo metadata` and fails with
// "program not found" otherwise. We resolve CARGO_HOME (default ~/.cargo) and
// prepend its `bin` dir so spawned Vite/Tauri processes always find the toolchain.
function buildEnv() {
  const env = { ...process.env };
  const cargoHome = env.CARGO_HOME || (env.USERPROFILE || env.HOME || "").replace(/\\/g, "/") + "/.cargo";
  const cargoBin = cargoHome + "/bin";
  const pathSep = isWindows ? ";" : ":";
  // Read via the case-insensitive proxy — the env block spells it "Path" on
  // native Windows but "PATH" under Git Bash/POSIX.
  const curPath = process.env.PATH || "";
  const pathParts = curPath.split(pathSep).filter(Boolean);
  if (!pathParts.some((p) => p.replace(/\\/g, "/").toLowerCase() === cargoBin.toLowerCase())) {
    const newPath = cargoBin + pathSep + curPath;
    // Mutate the SAME key that already exists. Setting a differently-cased key
    // (e.g. "PATH" alongside an existing "Path") creates a duplicate on Windows,
    // and the child may resolve to the shorter one — losing nodejs → `npx`/`npm`
    // go missing.
    const pathKey = Object.keys(env).find((k) => k.toLowerCase() === "path") || "PATH";
    env[pathKey] = newPath;
  }
  return env;
}

function spawnProc(cmd, args, opts = {}) {
  const child = spawn(cmd, args, {
    stdio: "inherit",
    cwd: DESKTOP_DIR,
    shell: isWindows,
    env: buildEnv(),
    ...opts,
  });
  children.add(child);
  child.on("exit", () => children.delete(child));
  return child;
}

function killProc(child) {
  if (!child || child.exitCode !== null || child.killed) return;
  try {
    if (isWindows) {
      spawn("taskkill", ["/pid", String(child.pid), "/T", "/F"], { stdio: "ignore" });
    } else {
      child.kill("SIGTERM");
      setTimeout(() => { if (child.exitCode === null) child.kill("SIGKILL"); }, 3000);
    }
  } catch { /* already dead */ }
}

function killAll() {
  for (const child of [...children]) killProc(child);
}

// ── Main ────────────────────────────────────────────────────────────────────
async function main() {
  record("starting");
  // 1. Find a free port
  const freePort = await findFreePort(DEFAULT_PORT);
  log.ok(`Using port ${c.bold}${c.green}${freePort}${c.reset}`);

  // 2. Write .devport for vite.config.ts
  writeDevPort(freePort);
  log.info(`Wrote ${c.dim}.devport${c.reset}`);

  // 3. Sync tauri.conf.json devUrl so Tauri waits on the same port Vite serves on
  const { changed, original } = syncDevUrl(freePort);

  // 4. Start Tauri dev. Tauri runs `beforeDevCommand` (scripts/start-vite.mjs),
  //    which launches Vite on the port from .devport, then Tauri itself waits
  //    for devUrl to respond before building/launching the app.
  log.info("Starting Tauri dev…");
  const tauriProc = spawnProc("npx", ["tauri", "dev"]);
  record(`tauri launcher pid=${tauriProc.pid} port=${freePort}`);

  // Forward child exit codes
  tauriProc.on("exit", (code, signal) => {
    record(`tauri launcher exit code=${code} signal=${signal}`);
    process.exitCode = code ?? 1;
    if (code !== null && code !== 0) log.warn(`Tauri exited with code ${code}`);
  });
}

// ── Cleanup & signal handling ───────────────────────────────────────────────
let restored = false;
let originalDevUrl = null;

function cleanup() {
  killAll();
  if (!restored && originalDevUrl !== null) {
    restored = true;
    restoreDevUrl(originalDevUrl);
  }
}

// Capture original before main() mutates the config
const _preConf = readTauriConf();
originalDevUrl = _preConf.build?.devUrl ?? `http://localhost:${DEFAULT_PORT}`;

for (const sig of ["SIGINT", "SIGTERM"]) {
  process.on(sig, () => {
    record(`received ${sig}, stopping child processes`);
    log.info(`Received ${sig}, shutting down…`);
    cleanup();
    process.exit(0);
  });
}

process.on("exit", (code) => {
  cleanup();
  record(`supervisor exit code=${code}`);
});

process.on("uncaughtException", (err) => {
  record("uncaught exception");
  log.err(`Uncaught: ${err.message}`);
  cleanup();
  process.exit(1);
});

main().catch((err) => {
  record("startup failed");
  log.err(err.message);
  cleanup();
  process.exit(1);
});
