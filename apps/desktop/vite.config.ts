import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import path from "path";
import fs from "fs";

// Read port written by scripts/dev.mjs, fallback to default
const devPortFile = path.resolve(__dirname, ".devport");
const devPort = (() => {
  try {
    const val = parseInt(fs.readFileSync(devPortFile, "utf8").trim(), 10);
    return Number.isFinite(val) ? val : 1420;
  } catch {
    return 1420;
  }
})();

export default defineConfig({
  plugins: [react()],
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "./src"),
    },
  },
  clearScreen: false,
  server: {
    port: devPort,
    strictPort: true,
  },
  envPrefix: ["VITE_", "TAURI_"],
  build: {
    rollupOptions: {
      // Two pages: the app and the always-on monitor widget.
      input: {
        main: path.resolve(__dirname, "index.html"),
        widget: path.resolve(__dirname, "widget.html"),
      },
      // No manualChunks: a hand-picked vendor chunk also swallows the small
      // modules it shares with everything else, which made both windows load
      // the chart library at startup. Rollup's own splitting keeps each
      // library with the pages that use it.
    },
  },
});
