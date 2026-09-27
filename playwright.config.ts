import { defineConfig } from "@playwright/test"

/**
 * E2E：真实前端产物 + mock IPC 跑在 headless Chromium（不占前台、不弹窗口）。
 * webServer 走 `vite preview` 伺服**构建产物**——dev server 会保留模板注释
 * 节点（组件可能成 fragment，dev/prod 行为有差），基准必须锚在产物上。
 * reducedMotion 映射 prefers-reduced-motion——vt.ts 尊重该媒体查询直接切状态，
 * View Transitions 不参与截图，杜绝形变动画引起的基准抖动。
 * 端口 5179 独占（避开日常 tauri:dev / vite 默认 5173）。
 */
export default defineConfig({
  testDir: "e2e",
  timeout: 30_000,
  outputDir: "e2e/.artifacts",
  fullyParallel: false,
  snapshotPathTemplate: "{testDir}/__screenshots__/{testFileName}/{arg}{ext}",
  use: {
    baseURL: "http://localhost:5179",
    contextOptions: { reducedMotion: "reduce" },
    viewport: { width: 1280, height: 800 },
    colorScheme: "light",
  },
  webServer: {
    command: "pnpm build && pnpm preview --port 5179 --strictPort",
    url: "http://localhost:5179",
    reuseExistingServer: false,
    timeout: 120_000,
  },
  expect: {
    toHaveScreenshot: { maxDiffPixelRatio: 0.005 },
  },
})
