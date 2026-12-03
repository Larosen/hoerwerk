// Public-domain artwork for the demo covers, from Wikimedia Commons (cached in scripts/screenshots/.art).
// Only files that Commons marks as public domain are used; artist, licence and source go to CREDITS.md.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const DIR = new URL(".art/", import.meta.url).pathname;
const API = "https://commons.wikimedia.org/w/api.php";
const UA = { "User-Agent": "hoerwerk-readme-screenshots/1.0 (demo covers)" };

const strip = (html = "") => html.replace(/<[^>]+>/g, "").replace(/\s+/g, " ").trim();

/** Ask Commons, patiently: it answers "too many requests" when asked too often. */
async function commons(params) {
  const u = new URL(API);
  Object.entries({ action: "query", format: "json", prop: "imageinfo", iiprop: "url|extmetadata|size", iiurlwidth: "900", ...params })
    .forEach(([k, v]) => u.searchParams.set(k, v));
  for (let wait = 5000; ; wait *= 2) {
    const res = await fetch(u, { headers: UA });
    if (res.ok && (res.headers.get("content-type") || "").includes("json")) {
      return Object.values((await res.json()).query?.pages || {}).sort((a, b) => (a.index ?? 0) - (b.index ?? 0));
    }
    if (wait > 80000) throw new Error(`Commons: ${res.status}`);
    await new Promise((r) => setTimeout(r, wait));
  }
}

/** The first public-domain picture of these pages (at least 400 px wide). */
function firstPublicDomain(pages) {
  for (const p of pages) {
    const ii = p.imageinfo?.[0];
    const m = ii?.extmetadata || {};
    const licence = strip(m.LicenseShortName?.value);
    if (!ii || !/public domain|^pd/i.test(licence) || ii.width < 400) continue;
    return { file: p.title, thumb: ii.thumburl, page: ii.descriptionurl, artist: strip(m.Artist?.value) || "?", licence, date: strip(m.DateTimeOriginal?.value) };
  }
  return null;
}

/** The picture of a book: the file CREDITS.md already names for it (so the screenshots stay the same), else the
 *  first public-domain hit of its search words. */
async function find(query, pinned) {
  if (pinned) {
    const hit = firstPublicDomain(await commons({ titles: `File:${pinned}` }));
    if (hit) return hit;
  }
  return firstPublicDomain(await commons({ generator: "search", gsrsearch: `${query} filetype:bitmap`, gsrnamespace: "6", gsrlimit: "8" }));
}

/** The picture itself – only when an image comes back (not an error page), with patience. */
async function download(url) {
  for (let wait = 5000; ; wait *= 2) {
    const res = await fetch(url, { headers: UA });
    if (res.ok && (res.headers.get("content-type") || "").startsWith("image/")) return Buffer.from(await res.arrayBuffer());
    if (wait > 80000) throw new Error(`Commons: ${res.status} for ${url}`);
    await new Promise((r) => setTimeout(r, wait));
  }
}

/** Book title → file name, from the CREDITS.md the screenshots were made with. */
function pins() {
  const credits = new URL("../../docs/screenshots/CREDITS.md", import.meta.url).pathname;
  if (!existsSync(credits)) return {};
  return Object.fromEntries(readFileSync(credits, "utf8").split("\n")
    .map((l) => l.match(/^\| (.+?) \|.*\| \[(.+?)\]\(https:\/\/commons/))
    .filter(Boolean).map((m) => [m[1], m[2]]));
}

/** id → { path, credit } for every book with a query; downloads only what is not cached (or not a picture). */
export async function fetchArt(books) {
  mkdirSync(DIR, { recursive: true });
  const index = join(DIR, "index.json");
  const known = existsSync(index) ? JSON.parse(readFileSync(index, "utf8")) : {};
  const pinned = pins();
  const isPicture = (path) => existsSync(path) && !/^\s*</.test(readFileSync(path).subarray(0, 64).toString("latin1"));
  for (const b of books) {
    const path = join(DIR, `${b.id}.jpg`);
    if (!b.art || (known[b.id]?.query === b.art && isPicture(path))) continue;
    const hit = await find(b.art, pinned[b.title]);
    await new Promise((r) => setTimeout(r, 1500));
    if (!hit) { console.warn(`no public-domain picture for ${b.title}: ${b.art}`); delete known[b.id]; continue; }
    writeFileSync(path, await download(hit.thumb));
    known[b.id] = { ...hit, query: b.art };
    await new Promise((r) => setTimeout(r, 1500));         // polite to Commons
  }
  writeFileSync(index, JSON.stringify(known, null, 1));
  return Object.fromEntries(Object.entries(known).map(([id, c]) => [id, { path: join(DIR, `${id}.jpg`), credit: c }]));
}

export function creditsMarkdown(books, art) {
  const rows = books.filter((b) => art[b.id]).map((b) => {
    const c = art[b.id].credit;
    return `| ${b.title} | ${c.artist.replace(/\|/g, "/")}${c.date ? ` (${c.date.replace(/date QS.*$/, "").trim().slice(0, 40)})` : ""} | ${c.licence} | [${c.file.replace(/^File:/, "")}](${c.page}) |`;
  });
  return `# Pictures in the screenshots

The covers of the demo library combine public-domain artwork from Wikimedia Commons with Hörwerk's own typography.
The books are public-domain works. \`scripts/screenshots/shoot.mjs\` makes the screenshots.

| Book | Artist | Licence | Source |
|---|---|---|---|
${rows.join("\n")}
`;
}
