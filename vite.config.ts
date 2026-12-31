import { defineConfig, type Plugin } from "vite";
import vue from "@vitejs/plugin-vue";
import { localPlayerSource } from "./scripts/drive-player.mjs";
// @ts-expect-error type error without @types/node package
import process from "node:process";
const host = process.env.TAURI_DEV_HOST;

function drivePlayer(): Plugin {
  return {
    name: "drive-player-ranges",
    enforce: "pre",
    transform(source, id) {
      if (id.split("?")[0].endsWith("/@aimessoft/liberika-web/source.js")) {
        return localPlayerSource(source);
      }
    },
  };
}

// https://vite.dev/config/
export default defineConfig(() => ({
  plugins: [vue(), drivePlayer()],
  // Some Android TV vendors update WebView separately from the system.
  build: { target: ["chrome80", "safari14", "firefox78"] },
  worker: { format: "es" as const, plugins: () => [drivePlayer()] },
  optimizeDeps: { exclude: ["@aimessoft/liberika-web"] },
  define: { "import.meta.env.VITE_BUILD_NUMBER": JSON.stringify(process.env.GITHUB_RUN_NUMBER || "") },

  // Vite options tailored for Tauri development and only applied in `tauri dev` or `tauri build`
  //
  // 1. prevent Vite from obscuring rust errors
  clearScreen: false,
  // 2. tauri expects a fixed port, fail if that port is not available
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // 3. tell Vite to ignore watching `src-tauri`
      ignored: ["**/src-tauri/**"],
    },
  },
}));
