import { fileURLToPath, URL } from "node:url"
import vue from "@vitejs/plugin-vue"
import { defineConfig } from "vitest/config"

// Frontend unit/smoke tests: pure logic (form/utils/i18n), Pinia stores
// (mocked Tauri commands), and component mounts (happy-dom). Kept separate
// from vite.config.ts to avoid loading Tauri dev customizations.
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
