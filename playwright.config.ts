import { defineConfig } from "@playwright/test"

// The webServer readiness probe only hits localhost, so exempt loopback hosts
// explicitly via no_proxy: an authenticating http_proxy intercepts the probe
// with 407 until the timeout expires. Playwright reads lowercase `no_proxy`
// before any network logic, so this must run ahead of defineConfig.
process.env.no_proxy = [
  ...new Set(["localhost", "127.0.0.1", "::1", ...(process.env.no_proxy?.split(",") ?? [])]),
]
  .map((s) => s.trim())
  .filter(Boolean)
  .join(",")

/**
 * E2E suite: real production frontend bundle + mocked IPC in headless Chromium
 * (no foreground window).
 * webServer serves the built bundle via `vite preview` — the dev server keeps
 * template comment nodes (turning components into fragments and diverging from
 * prod), so baselines must be anchored to production builds.
 * reducedMotion maps to prefers-reduced-motion — vt.ts respects it and cuts
 * directly between states so View Transitions never cause screenshot jitter.
 * Port 5179 is reserved to avoid colliding with tauri:dev / vite's default 5173.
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
    // Reuse an existing dist directory when present (e.g., right after CI's
    // build step or during local iteration); build on demand if missing.
    command: "sh -c '[ -d dist ] || pnpm build' && pnpm preview --port 5179 --strictPort",
    url: "http://localhost:5179",
    reuseExistingServer: false,
    timeout: 120_000,
  },
  expect: {
    toHaveScreenshot: {
      // Two-tier thresholds: baselines are captured locally so local runs use
      // tight bounds (0.1 per-pixel, 0.2% ratio) to catch subtle layout or
      // sidebar regressions immediately. CI runners differ slightly in font
      // rasterization/AA (~1% noise on text-dense screens), so CI uses looser
      // bounds (0.2 / 2%) that absorb cross-host noise while still catching
      // real regressions (typically 2-10% pixel diff).
      maxDiffPixelRatio: process.env.CI ? 0.02 : 0.002,
      threshold: process.env.CI ? 0.2 : 0.1,
    },
  },
})
