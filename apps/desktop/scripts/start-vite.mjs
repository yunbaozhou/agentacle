// Tauri `beforeDevCommand`. Launches Vite (long-running) so that `tauri dev`
// works standalone — Tauri keeps this process alive, waits for `devUrl` to
// respond, then builds/launches the app. Vite reads its port from `.devport`
// (written by scripts/dev.mjs, fallback 1420 via vite.config.ts), so the
// dynamic-port flow used by `npm run desktop:dev` keeps working.
import { spawn } from "node:child_process";
import { resolve, dirname } from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const DESKTOP_DIR = resolve(__dirname, "..");
const isWindows = process.platform === "win32";

const vite = spawn(isWindows ? "npx.cmd" : "npx", ["vite"], {
  stdio: "inherit",
  cwd: DESKTOP_DIR,
  shell: isWindows,
});

function killVite() {
  if (!vite || vite.exitCode !== null) return;
  try {
    if (isWindows) {
      spawn("taskkill", ["/pid", String(vite.pid), "/T", "/F"], { stdio: "ignore" });
    } else {
      vite.kill("SIGTERM");
      setTimeout(() => { if (vite.exitCode === null) vite.kill("SIGKILL"); }, 2000);
    }
  } catch { /* already dead */ }
}

for (const sig of ["SIGINT", "SIGTERM"]) {
  process.on(sig, () => { killVite(); process.exit(0); });
}
process.on("exit", killVite);
vite.on("exit", (code) => process.exit(code ?? 0));
