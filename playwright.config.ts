import { defineConfig, devices } from "@playwright/test";

// Click-through tests against the real server (rust/target/release/hoerwerk + ffmpeg) with throwaway folders.
// Run: npm run build && npx playwright test   (CI installs Chromium and WebKit via `npx playwright install`; PW_WEBKIT=1 adds the phone flows in WebKit)
const PORT = Number(process.env.E2E_PORT || 8099);
// E2E_URL: test an already running server (e.g. the Docker image, folders prepared with e2e/setup.mjs)
const EXTERNAL = process.env.E2E_URL;
const ROOT = process.env.E2E_ROOT || "e2e/.run";
// E2E_SERVER: another build of the server, e.g. rust/target/debug/hoerwerk (built in a fraction of the time)
const SERVER = process.env.E2E_SERVER || "rust/target/release/hoerwerk";

export default defineConfig({
  testDir: "e2e",
  timeout: 60_000,
  expect: { timeout: 20_000 },
  workers: 1,                       // one server, shared folders: tests run one after another
  fullyParallel: false,
  retries: 0,
  reporter: process.env.CI ? [["list"], ["html", { open: "never" }]] : "list",
  use: {
    baseURL: EXTERNAL || `http://127.0.0.1:${PORT}`,
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
    launchOptions: process.env.PW_CHROMIUM ? { executablePath: process.env.PW_CHROMIUM } : {},
  },
  projects: [
    { name: "chromium" },
    // real WebKit (Safari's engine) for the phone flows and its "back" – CI sets PW_WEBKIT=1 and installs it
    ...(process.env.PW_WEBKIT ? [{ name: "webkit-iphone", testMatch: /(mobile|back)\.spec/, use: { ...devices["iPhone 13"] } }] : []),
  ],
  webServer: EXTERNAL ? undefined : {
    command: `node e2e/setup.mjs && ${SERVER}`,
    url: `http://127.0.0.1:${PORT}/api/health`,
    reuseExistingServer: false,
    timeout: 60_000,
    env: {
      PORT: String(PORT),
      CONFIG_DIR: `${ROOT}/config`, INBOX_DIR: `${ROOT}/inbox`, LIBRARY_DIR: `${ROOT}/library`,
      // offline and deterministic: files are filed with their own tags, no shop lookups
      MATCH_MODE: "off", METADATA_FALLBACK: "false", LIBRARY_AUTOFIX: "false", SETTLE_SECONDS: "0", SCAN_INTERVAL: "2",
      DUPLICATES: "ask", AUDIOBOOK_WATCH: "true", LIBRARY_RESCAN_HOURS: "6",
      // the admin account of the tests (older-style variables become the first admin)
      AUTH_USER: "admin", AUTH_PASS: "E2E-Admin-Kaffee-1",
      // no way out: catalogs and feeds answer "connection refused" (as on a server without internet), the tests'
      // own stand-in services on this machine stay reachable
      HTTPS_PROXY: "http://127.0.0.1:9", HTTP_PROXY: "http://127.0.0.1:9", ALL_PROXY: "http://127.0.0.1:9",
      https_proxy: "http://127.0.0.1:9", http_proxy: "http://127.0.0.1:9", all_proxy: "http://127.0.0.1:9",
      NO_PROXY: "127.0.0.1,localhost,::1", no_proxy: "127.0.0.1,localhost,::1",
    },
  },
});
