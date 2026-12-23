import { defineConfig } from "vite";
import { fileURLToPath, URL } from "node:url";

// @ts-expect-error process is a nodejs global
const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(async () => ({

  // Multi-page build: the pill overlay (src-tauri/src/overlay.rs) loads
  // `pill.html`, the notices beside it `notice.html`; the tray/onboarding open `settings.html` / `onboarding.html`.
  // There is no default/index window — Keebye is tray-only at launch, so we do
  // not build a scaffold entry page.
  build: {
    // Vite's own list without Firefox and es2020. For those the build rewrites
    // `||=` in xterm.js and loses a variable, and the terminal draws nothing
    // after the first question Codex asks it.
    target: ["chrome87", "edge88", "safari14"],
    rollupOptions: {
      input: {
        pill: fileURLToPath(new URL("./pill.html", import.meta.url)),
        notice: fileURLToPath(new URL("./notice.html", import.meta.url)),
        settings: fileURLToPath(new URL("./settings.html", import.meta.url)),
        onboarding: fileURLToPath(new URL("./onboarding.html", import.meta.url)),
        history: fileURLToPath(new URL("./history.html", import.meta.url)),
        terminals: fileURLToPath(new URL("./terminals.html", import.meta.url)),
        login: fileURLToPath(new URL("./login.html", import.meta.url)),
      },
    },
  },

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
