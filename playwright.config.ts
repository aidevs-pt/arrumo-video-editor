import { defineConfig, devices } from "@playwright/test";

const PORT = 1431;

/** The interface tests: the static export in a real browser, with the desktop layer scripted. */
export default defineConfig({
  testDir: "tests/interface",
  outputDir: "tests/interface/.results",
  fullyParallel: true,
  forbidOnly: Boolean(process.env.CI),
  reporter: process.env.CI ? [["github"], ["list"]] : "list",
  // Pictures may differ by a little between machines: text edges, not layout.
  expect: { timeout: 10_000, toHaveScreenshot: { maxDiffPixelRatio: 0.01 } },
  use: {
    baseURL: `http://127.0.0.1:${PORT}`,
    ...devices["Desktop Chrome"],
    viewport: { width: 1280, height: 800 },
    reducedMotion: "reduce",
    timezoneId: "UTC",
    locale: "en-US",
    colorScheme: "light",
    trace: "retain-on-failure",
  },
  webServer: {
    command: `node tests/interface/serve.mjs out ${PORT}`,
    url: `http://127.0.0.1:${PORT}/arrumo-icon.svg`,
    reuseExistingServer: !process.env.CI,
  },
});
