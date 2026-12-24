// README screenshots (light and dark) and the demo animation (GIF), English and German, against the real server
// with a demo library.
//
//   npm run build && (cd rust && cargo build --release) && node scripts/screenshots/shoot.mjs
//
// The library, requests and suggestions are mocked in the browser: public-domain books, their covers made of
// public-domain artwork from Wikimedia Commons (art.mjs, credits in docs/screenshots/CREDITS.md) and own typography. Needs ffmpeg
// for the animation. PW_CHROMIUM: another Chromium binary.
import { spawn, execFileSync } from "node:child_process";
import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "@playwright/test";
import { BOOKS, booksFor } from "./books.mjs";
import { renderCovers } from "./covers.mjs";
import { creditsMarkdown, fetchArt } from "./art.mjs";

const PORT = 8097;
const BASE = `http://127.0.0.1:${PORT}`;
const ROOT = "e2e/.run";
const OWN = { "X-Requested-With": "Hoerwerk" };
const NOW = Math.floor(Date.now() / 1000);
const H = 3600;

execFileSync("node", ["e2e/setup.mjs"], { stdio: "inherit" });
const server = spawn("rust/target/release/hoerwerk", [], {
  stdio: "ignore",
  env: {
    ...process.env, PORT: String(PORT), CONFIG_DIR: `${ROOT}/config`, INBOX_DIR: `${ROOT}/inbox`, LIBRARY_DIR: `${ROOT}/library`,
    MATCH_MODE: "off", METADATA_FALLBACK: "false", LIBRARY_AUTOFIX: "false", AUTH_USER: "admin", AUTH_PASS: "E2E-Admin-Kaffee-1",
  },
});
process.on("exit", () => server.kill());           // also when a picture fails
for (let i = 0; i < 60; i++) {
  try { if ((await fetch(`${BASE}/api/health`)).ok) break; } catch { /* starting */ }
  await new Promise((r) => setTimeout(r, 500));
}

const browser = await chromium.launch(process.env.PW_CHROMIUM ? { executablePath: process.env.PW_CHROMIUM } : {});
const art = await fetchArt(BOOKS);
writeFileSync("docs/screenshots/CREDITS.md", creditsMarkdown(BOOKS, art));
const coverUrl = (b) => `https://covers.invalid/${b.id}.png`;

// -- the demo data, in the language of the screenshots (books are named by their German title, `key`) -------------
const NARRATORS = {
  de: ["Jonas Kellerer", "Mara Eilers", "Tobias Rennert", "Lena Marwitz", "Walter Dreyer", "Ida Brenner"],
  en: ["James Holloway", "Clara Whitfield", "Oliver Penrose", "Grace Ashby", "Henry Calloway", "Ruth Ellison"],
};
const YEARS = { "Der Hund der Baskervilles": 1902, "Dracula": 1897, "Frankenstein": 1818, "Moby Dick": 1851, "Heidi": 1880, "Buddenbrooks": 1901,
  "Effi Briest": 1895, "Die Zeitmaschine": 1895, "Der Krieg der Welten": 1898, "Die Schatzinsel": 1883, "Emma": 1815, "Jane Eyre": 1847,
  "Der Zauberberg": 1924, "Eine Weihnachtsgeschichte": 1843, "Oliver Twist": 1838, "Alice im Wunderland": 1865, "Pinocchio": 1883 };
const BLURBS = {
  de: {
    "Der Hund der Baskervilles": "Ein Fluch, ein Moor und ein Hund, der nachts heult: Sherlock Holmes und Dr. Watson ermitteln auf Baskerville Hall.",
    "Dracula": "Ein junger Anwalt reist nach Transsilvanien – und bringt etwas mit nach England, das nicht sterben will.",
    "Die Schatzinsel": "Eine Karte, ein Schiff voller Piraten und ein Junge, der den Schatz zuerst finden will.",
  },
  en: {
    "Der Hund der Baskervilles": "A curse, a moor and a hound that howls at night: Sherlock Holmes and Dr Watson investigate at Baskerville Hall.",
    "Dracula": "A young lawyer travels to Transylvania – and brings back to England something that will not die.",
    "Die Schatzinsel": "A map, a ship full of pirates and a boy who wants to find the treasure first.",
  },
};
const DISCOVER = {
  de: [["Der Hund der Baskervilles", ["Eine Studie in Scharlachrot", "Das Zeichen der Vier"]], ["Dracula", ["Frankenstein"]],
    ["Die Schatzinsel", ["Moby Dick"]], ["Effi Briest", ["Buddenbrooks"]], ["Die Zeitmaschine", ["Der Krieg der Welten"]],
    ["Heidi", ["Nils Holgersson"]], ["Jane Eyre", ["Emma"]], ["Der Zauberberg", ["Buddenbrooks"]]],
  en: [["Der Hund der Baskervilles", ["Eine Studie in Scharlachrot", "Das Zeichen der Vier"]], ["Dracula", ["Frankenstein"]],
    ["Die Schatzinsel", ["Moby Dick"]], ["Eine Weihnachtsgeschichte", ["Oliver Twist"]], ["Die Zeitmaschine", ["Der Krieg der Welten"]],
    ["Alice im Wunderland", ["Pinocchio"]], ["Jane Eyre", ["Emma"]], ["Der Zauberberg", ["Buddenbrooks"]]],
};
// the wished-for book arrives the way books arrive at home: ripped from CD and put into the inbox
const WISH_NOTE = {
  de: "Wartet auf das Hörbuch – sobald es im Eingang liegt, wird es zugeordnet",
  en: "Waiting for the audiobook – as soon as it is in the inbox, it is matched",
};

function demo(lang) {
  const books = booksFor(lang);
  const byKey = (k) => books.find((b) => b.key === k);
  // the app labels every book that is not German (so nobody requests the wrong edition): no labels on English shots
  const language = lang === "en" ? null : "german";
  const library = books.map((b, i) => ({
    path: `${b.author}/${b.series ? b.series + "/" + b.pos + " - " : ""}${b.title}`, title: b.title, authors: [b.author], series: b.series,
    series_position: b.pos, asin: null, format: "m4b", files: 1, cover: true, mtime: 1_700_000_000 + i, settled: true, id: b.id,
  }));
  const suggestion = ([key, because], i) => {
    const b = byKey(key);
    return {
      asin: `B0DEMO${String(i).padStart(4, "0")}`, title: b.title, authors: [b.author], narrators: [NARRATORS[lang][i % 6]],
      rating: [4.6, 4.7, 4.4, 4.5, 4.8, 4.3][i % 6], ratings: [1280, 2140, 860, 640, 3020, 410][i % 6],
      runtime_min: [372, 938, 368, 1140, 412, 515][i % 6], release_date: `${YEARS[key] || 1890}-01-01`, cover_url: coverUrl(b),
      url: "", because: because.map((k) => byKey(k).title), source: "audible", genres: [b.genre], language,
      description: BLURBS[lang][key] || (lang === "en" ? `${b.title} by ${b.author} – unabridged.` : `${b.title} von ${b.author} – ungekürzt gelesen.`),
    };
  };
  const request = (id, key, status, user, created, extra = {}) => {
    const b = byKey(key);
    return {
      id, status, user, mine: user === "admin", created: NOW - created, updated: NOW - created / 2, history: [],
      book: { title: b.title, authors: [b.author], cover_url: coverUrl(b), genres: [b.genre], language }, ...extra,
    };
  };
  const requests = (progress = 0.62, arrived = false) => {
    const items = [
      request(1, "Die Schatzinsel", "pending", "Mia", 0.3 * H),
      arrived
        ? request(2, "20.000 Meilen unter dem Meer", "available", "Jonas", 1.2 * H, { done: NOW - 30 })
        : request(2, "20.000 Meilen unter dem Meer", "processing", "Jonas", 1.2 * H, {
          live: { kind: "import", state: "converting", progress },
        }),
      request(3, "Der Zauberberg", "processing", "Lena", 2 * H, { live: { kind: "import", state: "converting", progress: 0.34 } }),
      request(4, "Moby Dick", "searching", "Mia", 5 * H, { history: [{ time: NOW - 5 * H, text: WISH_NOTE[lang] }] }),
      ...[["Dracula", "Mia", 3, 0.7], ["Frankenstein", "Jonas", 6, 1.5], ["Heidi", "Lena", 50, 41], ["Effi Briest", "admin", 75, 70],
        ["Emma", "Mia", 98, 92], ["Pinocchio", "Lena", 130, 121], ["Faust", "admin", 170, 165], ["Der Process", "Jonas", 220, 214]]
        .map(([k, u, asked, found], i) => request(10 + i, k, "available", u, asked * H, { done: NOW - found * H })),
    ];
    return { items, quota: { limit: null, used: 0, left: null }, sees_all: true, may_search: false, pending: 1, interval: 30,
      downloads: false };
  };
  return { books, library, discover: DISCOVER[lang].map(suggestion), requests, rip: byKey("Reise um die Erde in 80 Tagen"),
    region: lang === "en" ? "uk" : "de", narrator: NARRATORS[lang][4], covers: null };
}
const DEMO = { en: demo("en"), de: demo("de") };
for (const d of Object.values(DEMO)) d.covers = await renderCovers(browser, d.books, art);

// a CD rip in the inbox becomes one M4B: found → converting → tagging → filed
const RIP_FILES = ["CD1", "CD2", "CD3", "CD4"].flatMap((cd) => [1, 2, 3, 4, 5, 6].map((t) => `${cd}/Track ${String(t).padStart(2, "0")}.mp3`));
const JOB_TEXT = {
  en: { converting: "Converting to M4B", tagging: "Writing tags and chapters", done: "Filed in the library" },
  de: { converting: "Konvertiere zu M4B", tagging: "Schreibt Tags und Kapitel", done: "In der Bibliothek abgelegt" },
};
function audiobooks(lang, job) {
  const { rip: RIP, region, narrator } = DEMO[lang];
  const folder = `${RIP.author} - ${RIP.title} (CD1-CD4)`;
  const jobs = job ? [{
    id: "rip1", source: `/inbox/${folder}`, rel: folder,
    name: folder, origin: "inbox", status: job.status, stage: job.status === "done" ? "done" : "convert",
    message: JOB_TEXT[lang][job.status], progress: job.progress, files: RIP_FILES, duration: 7 * H + 41 * 60, hints: {}, candidates: [],
    match: { id: "m1", asin: "B0DEMO0099", title: RIP.title, authors: [RIP.author], narrators: [narrator], region, source: "audible",
      cover_url: coverUrl(RIP), runtime_min: 461, release_date: "1873-01-01", match: { score: 0.97 } },
    region, dest: job.status === "done" ? `/library/${RIP.author}/${RIP.title}/${RIP.title}.m4b` : null, error: null,
    converted_info: job.status === "done" ? { bitrate: "64 kbit/s", chapters: 37 } : {}, duplicate: null,
  }] : [];
  return { enabled: true, inbox: "/inbox", library: "/library", inbox_ok: true, library_ok: true, last_scan: NOW - 20, scan_note: "",
    waiting: [], jobs, review: 0, queues: { encode: { workers: 2, running: job && job.status !== "done" ? 1 : 0, waiting: 0 }, io: { workers: 2, running: 0, waiting: 0 } } };
}
// the tidy-up tiles of the library: what the check found (the demo library is in good shape)
const N = BOOKS.length;
const CHECK = { running: false, done: N, total: N, checked: N, books: N,
  tiles: [{ key: "chapters", count: 3 }, { key: "details", count: 1 }, { key: "match", count: 2 }, { key: "folders", count: 2 }, { key: "lowrated", count: 0 }, { key: "duplicates", count: 0 }],
  autofix: { running: false, done: 0, total: 0, settled: 0 } };

// -- one browser page with all mocks -----------------------------------------
let state = { progress: 0.62, arrived: false, job: null };
async function openPage(lang, viewport, scale, theme = "light") {
  const ctx = await browser.newContext({ viewport, deviceScaleFactor: scale, locale: lang === "de" ? "de-DE" : "en-GB" });
  await ctx.addInitScript(([seen, theme]) => {
    localStorage.setItem("br:theme", JSON.stringify(theme));
    localStorage.setItem("br:requestsSeen", String(seen));
    localStorage.setItem("br:requestFilter", JSON.stringify("all"));
    localStorage.setItem("br:bookFilter", JSON.stringify("library"));
    localStorage.setItem("br:libraryView", JSON.stringify("regal"));
  }, [NOW - 2 * H, theme]);
  const page = await ctx.newPage();
  const res = await page.request.post(`${BASE}/api/auth/login`, { headers: OWN, data: { name: "admin", password: "E2E-Admin-Kaffee-1", remember: false } });
  if (!res.ok()) throw new Error("login");
  await page.request.put(`${BASE}/api/settings`, { headers: OWN, data: { language: lang } });
  await page.request.put(`${BASE}/api/auth/prefs`, { headers: OWN, data: { setup_hidden: true } });      // suggestions, not the first steps
  await page.request.post(`${BASE}/api/audiobooks/scan`, { headers: OWN });          // status texts in the new language
  // the shelf with its tidy-up tiles, but without the selection boxes on every cover
  await page.addInitScript(() => addEventListener("DOMContentLoaded", () => {
    const s = document.createElement("style");
    s.textContent = "#libBar, .lib-check { display: none !important }";
    document.head.append(s);
  }));
  await page.route("**/api/events*", (r) => r.abort());                  // no live updates over the mocked lists
  await page.route(/\/api\/audiobooks(\?.*)?$/, (r) => r.fulfill({ json: audiobooks(lang, state.job) }));
  await page.route("**/api/library/check", (r) => r.fulfill({ json: CHECK }));
  await page.route("**/api/library", async (r) => {                      // the number on the tab: the demo library, all of it M4B
    const res = await r.fetch();
    await r.fulfill({ response: res, json: { ...await res.json(), books: DEMO[lang].library.length, other: 0 } });
  });
  await page.route("**/api/library/unconverted", (r) => r.fulfill({ json: { books: [] } }));
  await page.route("**/api/library/ratings", (r) => r.fulfill({ json: { running: false, done: 0, total: 0, with_asin: 0, rated: 0 } }));
  const d = DEMO[lang];
  const png = (r, id) => r.fulfill({ contentType: "image/png", body: d.covers.get(id) });
  await page.route("**/api/cover?*", (r) => png(r, new URL(r.request().url()).searchParams.get("u").match(/(b\d\d)\.png/)[1]));
  await page.route("**/api/library/cover?*", (r) => {
    const path = new URL(r.request().url()).searchParams.get("path");
    png(r, d.library.find((b) => b.path === path).id);
  });
  await page.route("**/api/library/books?*", (r) => r.fulfill({ json: { total: d.library.length, books: d.library } }));
  await page.route("**/api/requests", (r) => r.request().method() === "GET" ? r.fulfill({ json: d.requests(state.progress, state.arrived) }) : r.continue());
  await page.route("**/api/discover?*", (r) => r.fulfill({ json: { items: d.discover, updated: NOW - 3600, error: null, running: false, personal: true, linked: true } }));
  await page.route("**/api/book/detail?*", (r) => {
    const s = d.discover.find((x) => x.asin === new URL(r.request().url()).searchParams.get("asin")) || d.discover[0];
    r.fulfill({ json: { book: s, similar: d.discover.filter((x) => x !== s).slice(0, 6), region: d.region } });
  });
  return page;
}

const settle = (page, ms = 900) => page.waitForTimeout(ms);
async function covered(page) {        // every cover in view has loaded (lazy ones further down load later)
  await page.waitForFunction(() => [...document.querySelectorAll("img")].every((i) => {
    const r = i.getBoundingClientRect();
    return i.complete || r.bottom < 0 || r.top > innerHeight || r.width === 0;
  }), null, { timeout: 15000 });
  await settle(page, 400);
}

// stills: 1440×900 at 1.4× (about 2000 px wide), each in the light and the dark scheme
async function stills(lang, dir, theme) {
  const tag = theme === "light" ? "" : `-${theme}`;
  const page = await openPage(lang, { width: 1440, height: 900 }, 1.4, theme);
  await page.goto(`${BASE}/books`);
  await page.waitForSelector("#libTiles .tile", { timeout: 15000 });
  await covered(page);
  await page.screenshot({ path: `${dir}/library${tag}.png` });
  await page.goto(`${BASE}/requests`);
  await page.waitForSelector("#requestList li.request");
  await covered(page);
  await page.screenshot({ path: `${dir}/requests${tag}.png` });
  await page.goto(`${BASE}/discover`);
  await page.waitForSelector(".suggestion, li.suggestion");
  await covered(page);
  await page.screenshot({ path: `${dir}/discover${tag}.png` });
  await page.context().close();
}

async function phone(lang, dir, route, name, theme, ready) {
  const page = await openPage(lang, { width: 390, height: 844 }, 3, theme);
  await page.goto(`${BASE}/${route}`);
  await page.waitForSelector(ready);
  await covered(page);
  await page.screenshot({ path: `${dir}/${name}.png` });
  await page.context().close();
}

// the animation: a CD rip becomes one M4B → the library with its tidy-up tiles → a wished-for book arrives → discover
const FPS = 8;
async function animation(lang, dir) {
  const frames = join(tmpdir(), `hw-anim-${lang}`);
  rmSync(frames, { recursive: true, force: true });
  mkdirSync(frames);
  // each picture once, with how long it stays: a pause is one long frame, not many equal ones
  const list = [];
  const shot = async (p, seconds = 0) => {
    const f = join(frames, `${String(list.length).padStart(4, "0")}.png`);
    writeFileSync(f, await p.screenshot());
    list.push(`file '${f}'\nduration ${Math.max(1, Math.round(seconds * FPS)) / FPS}`);
  };
  const refresh = (p) => p.evaluate(() => Promise.all([pollBooks(true), pollBench()]));
  state = { progress: 0.62, arrived: false, job: { status: "converting", progress: 0.08 } };
  const page = await openPage(lang, { width: 1280, height: 800 }, 1);
  await page.goto(`${BASE}/books`);
  await page.locator("#bookFilter button").filter({ hasText: /Running|Laufend/ }).click();
  await page.waitForSelector("#bookList .book");
  await covered(page);
  await shot(page, 1.6);
  for (const p of [0.2, 0.34, 0.48, 0.62, 0.76, 0.9, 1]) {
    state.job = { status: "converting", progress: p };
    await refresh(page);
    await settle(page, 150);
    await shot(page, 0.25);
  }
  state.job = { status: "tagging", progress: 0.5 };
  await refresh(page);
  await settle(page, 200);
  await shot(page, 1);
  state.job = { status: "done", progress: 1 };
  await page.locator("#bookFilter button").filter({ hasText: /Jobs|Aufträge/ }).click();
  await refresh(page);
  await covered(page);
  await shot(page, 2.2);
  state.job = null;
  await page.locator("#bookFilter button").filter({ hasText: /Library|Bibliothek/ }).click();
  await page.waitForSelector("#libTiles .tile");
  await covered(page);
  await shot(page, 2);
  for (let y = 0; y < 12; y++) { await page.mouse.wheel(0, 45); await settle(page, 60); await shot(page); }
  await covered(page);
  await shot(page, 1);
  await page.goto(`${BASE}/requests`);
  await page.waitForSelector("#requestList li.request");
  await covered(page);
  await shot(page, 1.4);
  for (const p of [0.66, 0.7, 0.74, 0.78, 0.82, 0.86, 0.9, 0.94, 0.97, 0.99]) {
    state.progress = p;
    await page.evaluate(() => Promise.all([loadRequests(), pollBench()]));   // the workbench in the sidebar too
    await settle(page, 120);
    await shot(page, 0.2);
  }
  state.arrived = true;
  await page.evaluate(() => Promise.all([loadRequests(), pollBench()]));
  await covered(page);
  await shot(page, 2.4);
  await page.goto(`${BASE}/discover`);
  await page.waitForSelector("li.suggestion");
  await covered(page);
  await shot(page, 1.6);
  await page.locator("li.suggestion").nth(1).click();
  await settle(page, 700);
  await covered(page);
  await shot(page, 3);
  await page.context().close();
  // a GIF, not an animated WebP: the GitHub app on the iPhone shows no WebP – and no GIF that is too big to decode, so
  // each pause is one frame shown longer, 1024 px wide. One palette for the whole tour, only
  // the changed area of each frame is written, dithering only where colours blend (covers) – sharp UI text
  // the concat list needs the last picture once more, or its duration is lost
  writeFileSync(join(frames, "list.txt"), [...list, list.at(-1).split("\n")[0]].join("\n") + "\n");
  execFileSync("ffmpeg", ["-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i", join(frames, "list.txt"),
    "-filter_complex", "[0]scale=1024:-1:flags=lanczos,split[a][b];" +
      "[a]palettegen=max_colors=256:stats_mode=full[p];[b][p]paletteuse=dither=sierra2_4a:diff_mode=rectangle",
    "-fps_mode", "vfr", "-loop", "0", `${dir}/tour.gif`]);
  rmSync(frames, { recursive: true, force: true });
}

for (const lang of ["en", "de"]) {
  const dir = `docs/screenshots/${lang}`;
  mkdirSync(dir, { recursive: true });
  state = { progress: 0.62, arrived: false, job: null };
  await stills(lang, dir, "light");
  await stills(lang, dir, "dark");
  await phone(lang, dir, "requests", "phone-requests", "light", "#requestList li.request");
  await phone(lang, dir, "discover", "phone-discover", "oled", "li.suggestion");
  await animation(lang, dir);
  // earlier names: a new name, so that apps and caches holding the old picture fetch the new one
  for (const old of ["demo.webp", "demo.gif"]) rmSync(`${dir}/${old}`, { force: true });
}

await browser.close();
server.kill();
