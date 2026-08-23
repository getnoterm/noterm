import { fileURLToPath, URL } from "node:url"
import vue from "@vitejs/plugin-vue"
import { defineConfig } from "vitest/config"

// 前端冒烟测试：纯逻辑（form/utils/i18n）、Pinia store（mock Tauri command）、
// 组件挂载（happy-dom）。独立于 vite.config.ts，避免加载 Tauri 开发定制项。
export default defineConfig({
  plugins: [vue()],
  resolve: {
    alias: {
      "@": fileURLToPath(new URL("./src", import.meta.url)),
    },
  },
  test: {
    environment: "happy-dom",
    include: ["src/**/*.spec.ts"],
  },
})
