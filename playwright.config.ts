import { defineConfig } from "@playwright/test"

// webServer 就绪探测只打 localhost，显式加入 no_proxy 豁免：带凭据的
// http_proxy（如本机 stargate）会把探测请求劫持成 407，永远等不到 200
// （2026-10-11 实录：407 循环到 120s 超时，服务本身毫秒级应答）。playwright
// 只认小写 no_proxy 且先于一切网络逻辑读环境——必须在 defineConfig 前生效
process.env.no_proxy = [
  ...new Set(["localhost", "127.0.0.1", "::1", ...(process.env.no_proxy?.split(",") ?? [])]),
]
  .map((s) => s.trim())
  .filter(Boolean)
  .join(",")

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
    // dist 在场直接复用（CI 的 build 步骤刚产出；本地增量跑免重编译），
    // 缺了才现场构建
    command: "sh -c '[ -d dist ] || pnpm build' && pnpm preview --port 5179 --strictPort",
    url: "http://localhost:5179",
    reuseExistingServer: false,
    timeout: 120_000,
  },
  expect: {
    toHaveScreenshot: {
      // 两级阈值（2026-09-29）：基准由开发机生成、本机比对用紧阈值
      // （逐像素 0.1 + 0.2% 比例）——三次陈旧基准漏检（侧栏条目替换/
      // 详情布局换形被旧 0.2/0.5% 吸收）后收紧，生成端当场抓。
      // CI 用松阈值：runner 与开发机的字体栅格化/AA 有固有差异，紧阈值下
      // 文本密集截图噪声实测 ~1%（gallery-card/project-detail 翻车实录），
      // 0.2/2% 容忍跨机噪声、仍抓真实回归（真实改动像素差 2-10%）
      maxDiffPixelRatio: process.env.CI ? 0.02 : 0.002,
      threshold: process.env.CI ? 0.2 : 0.1,
    },
  },
})
