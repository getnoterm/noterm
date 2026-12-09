import { fileURLToPath, URL } from "node:url"
import tailwindcss from "@tailwindcss/vite"
import vue from "@vitejs/plugin-vue"
import { defineConfig } from "vite"

// @ts-expect-error process is a nodejs global
const host = process.env.TAURI_DEV_HOST

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [vue(), tailwindcss()],

  // Multi-page entry points: main window (index.html) + standalone settings
  // window (settings.html, referenced by tauri.conf and reachable directly at
  // /settings.html in E2E or a browser).
  build: {
    rollupOptions: {
      input: {
        main: fileURLToPath(new URL("./index.html", import.meta.url)),
        settings: fileURLToPath(new URL("./settings.html", import.meta.url)),
      },
    },
  },

  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./src", import.meta.url)),
    },
  },

  // Tauri dev/build customizations:
  // 1. Keep terminal output visible so Rust compiler errors are not cleared.
  clearScreen: false,
  // 2. Tauri expects a fixed dev server port and must fail if it is occupied.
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
      // 3. Do not watch Rust sources under src-tauri.
      ignored: ["**/src-tauri/**"],
    },
  },
}))
