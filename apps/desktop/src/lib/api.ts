import { invoke } from "@tauri-apps/api/core";
import type { DetectedAgent } from "@/types";

/** Check if Tauri bridge is available */
function isTauriReady(): boolean {
  return typeof window !== "undefined" && !!(window as any).__TAURI_INTERNALS__;
}

/** Wait for Tauri bridge to be ready (with timeout) */
async function waitForTauri(timeoutMs = 3000): Promise<void> {
  if (isTauriReady()) return;
  return new Promise((resolve, reject) => {
    const start = Date.now();
    const check = () => {
      if (isTauriReady()) {
        resolve();
      } else if (Date.now() - start > timeoutMs) {
        reject(new Error("Tauri bridge not ready"));
      } else {
        setTimeout(check, 100);
      }
    };
    setTimeout(check, 100);
  });
}

/** Safe invoke wrapper that waits for Tauri bridge */
async function safeInvoke<T>(cmd: string, args?: Record<string, any>): Promise<T> {
  await waitForTauri();
  return invoke<T>(cmd, args);
}

export const api = {
  scanAgents: () => safeInvoke<DetectedAgent[]>("scan_agents"),

  exportData: () => safeInvoke<string>("export_data"),

  snapshots: () => safeInvoke<string[]>("snapshots"),
  importData: (name: string) => safeInvoke<void>("import_data", { name }),

  revealInFolder: (path: string) => safeInvoke<void>("reveal_in_folder", { path }),
};
