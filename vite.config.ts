import { fileURLToPath, URL } from "node:url"
import tailwindcss from "@tailwindcss/vite"
import vue from "@vitejs/plugin-vue"
import { defineConfig } from "vite"

// @ts-expect-error process is a nodejs global
const host = process.env.TAURI_DEV_HOST

// https://vite.dev/config/
export default defineConfig(async () => ({
  plugins: [vue(), tailwindcss()],

  // 多页入口：主窗口 index.html + 设置独立窗口 settings.html（tauri.conf
  // 的 settings 窗口 url 指向它；e2e/浏览器直开走 /settings.html）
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

  // 以下为 Tauri 开发定制项（tauri dev / tauri build 时生效）
  // 1. 避免 Vite 清屏遮挡 rust 报错
  clearScreen: false,
  // 2. tauri 要求固定端口，被占用时直接失败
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
      // 3. 忽略 src-tauri 目录
      ignored: ["**/src-tauri/**"],
    },
  },
}))
