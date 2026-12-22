"use strict";
// ------------------------------------------------------------------------- //
// Werkbank: what is being worked on right now – downloads, unpacking, recognising, converting, tagging – with how far
// it is. In the sidebar on wide screens (the free space under the menu); on the phone a slim bar above the tab bar,
// only while something is on the bench. Admins see every job, family accounts their own requests.
// ------------------------------------------------------------------------- //
interface BenchItem {
  key: string; title: string; step: string; pct: number | null; href: string; request?: number; job?: string;
  /** an admin's decision is missing: nothing runs until then */
  waiting?: boolean;
}

const bench = { timer: undefined as number | undefined, items: [] as BenchItem[], requests: [] as BookRequest[] };

const BENCH_MAX = 4;

/** The bench has little room: the long sentences of the request cards in a word or two. */
const BENCH_STEP: Record<string, () => string> = {
  inbox: () => t("Wartet auf den Eingang"),
  review: () => IS_ADMIN ? t("Wartet auf dich") : t("Wird geprüft"),
};

function benchFromRequests(list: BookRequest[]): BenchItem[] {
  return list.filter((r) => ["downloading", "processing"].includes(r.status)).map((r) => {
    const l = r.live;
    let step = REQ_STATUS[r.status] ? REQ_STATUS[r.status]() : r.status;
    let pct: number | null = null;
    if (l?.kind === "download") {
      step = l.paused && !l.done ? t("SABnzbd ist pausiert") : SAB_STATE[l.state]?.() || l.state;
      if (!l.done && (l.progress > 0 || l.state === "Downloading")) pct = Math.round(Math.min(1, l.progress || 0) * 100);
    } else if (l) {
      step = BENCH_STEP[l.state]?.() || IMPORT_STATE[l.state]?.() || l.state;
      if (l.state === "converting") pct = Math.round(Math.min(1, l.progress || 0) * 100);
    }
    const item: BenchItem = { key: `r${r.id}`, title: r.book.title, step, pct, href: "/requests", request: r.id };
    const job = reviewJob(r);            // an admin's check: straight to it, not to the request
    return job ? { ...item, href: "/books", job, waiting: true } : item;
  });
}

function benchFromJobs(jobs: AudiobookJob[], fromRequests: BenchItem[]): BenchItem[] {
  const titles = new Set(fromRequests.map((b) => b.title.toLowerCase()));
  const linked = new Set(fromRequests.map((b) => b.job));
  const asked = new Set(fromRequests.map((b) => b.request));
  return jobs.filter((j) => ACTIVE_STATES.includes(j.status) || j.status === "review")
    .filter((j) => !linked.has(j.id) && !(j.hints?.request_id && asked.has(j.hints.request_id)))
    .map((j) => ({ key: `j${j.id}`, title: j.match?.title || j.hints?.title || j.name,
      step: j.status === "review" ? BENCH_STEP.review() : BOOK_STATUS[j.status] || j.status,
      pct: j.status === "converting" ? Math.round((j.progress || 0) * 100) : null, href: "/books", job: j.id, waiting: j.status === "review" }))
    .filter((b) => b.waiting || !titles.has(b.title.toLowerCase()));   // a request being imported is shown once, as the request
}

/** To what the entry is about: a book to check or in the works at the job, anything else at the request. */
function benchOpen(b: BenchItem): void {
  if (b.job) showJob(b.job); else if (b.request) showRequest(b.request);
}

function renderBench(): void {
  const fromRequests = benchFromRequests(bench.requests);
  const all = [...fromRequests, ...(IS_ADMIN && books.data ? benchFromJobs(books.data.jobs, fromRequests) : [])];
  // what waits for a decision comes first; with many of those, what runs still gets two places
  const waiting = all.filter((b) => b.waiting), running = all.filter((b) => !b.waiting);
  const items = [...waiting, ...running];
  bench.items = items;
  const box = $("#workbench");
  box.hidden = !items.length && !window.matchMedia("(min-width: 780px)").matches;
  box.classList.toggle("idle", !items.length);
  $("#workbenchCount").textContent = items.length ? String(items.length) : "";
  const head = $<HTMLAnchorElement>("#workbenchHead");
  head.setAttribute("href", items[0]?.href || (IS_ADMIN ? "/books" : "/requests"));
  head.onclick = items[0] ? () => benchOpen(items[0]) : null;      // the heading leads where the first entry does
  if (!items.length) {
    const trouble = IS_ADMIN && books.data ? books.data.jobs.filter(isTrouble).length : 0;
    $("#workbenchList").replaceChildren(el("li", { class: "wb-empty muted small" }, t("Gerade nichts in Arbeit")),
      ...(trouble ? [el("li", { class: "wb-more" }, el("a", { href: "/books", onclick: () => { books.filter = "failed"; store.set("bookFilter", "failed"); } },
        plural(trouble, t("1 Fehler"), t("{n} Fehler", { n: trouble }))))] : []));
    return;
  }
  const first = waiting.slice(0, Math.max(2, BENCH_MAX - running.length));
  const shown = [...first, ...running].slice(0, BENCH_MAX);
  $("#workbenchList").replaceChildren(...shown.map((b, i) => el("li", {},
    el("a", { href: b.href, class: "wb-item" + (b.waiting ? " waiting" : ""), title: `${b.title} – ${b.step}`, onclick: () => benchOpen(b) },
      el("span", { class: "wb-title" }, b.title),
      el("span", { class: "wb-step" }, b.pct !== null ? `${b.step} · ${b.pct} %` : b.step,
        i === 0 && items.length > 1 ? el("span", { class: "wb-plus" }, ` · +${items.length - 1}`) : null),
      b.waiting ? null : el("span", { class: "wb-bar" + (b.pct === null ? " busy" : "") }, el("i", { style: b.pct !== null ? `width:${b.pct}%` : "" }))))),
  ...(items.length > shown.length ? [el("li", { class: "wb-more muted small" }, t("und {n} weitere", { n: items.length - shown.length }))] : []));
}

async function pollBench(): Promise<void> {
  clearTimeout(bench.timer);
  if (typeof ME === "undefined" || !ME) return;
  if (!document.hidden) {
    try {
      bench.requests = (await api<{ items: BookRequest[] }>("GET", "/api/requests", undefined, { key: "workbench" })).items || [];
      if (IS_ADMIN && !books.data) books.data = await api<AudiobooksStatus>("GET", "/api/audiobooks", undefined, { key: "workbench-books" });
    } catch { /* away for a moment: the last state stays */ }
    renderBench();
  }
  // something on the bench: look again soon; otherwise now and then (live updates bring the jobs anyway)
  bench.timer = setTimeout(pollBench, bench.items.length ? 6000 : 45_000);
}

onLive("audiobooks", () => { queueMicrotask(renderBench); });
onLive("progress", () => { queueMicrotask(renderBench); });
document.addEventListener("visibilitychange", () => { if (!document.hidden) void pollBench(); });
window.matchMedia("(min-width: 780px)").addEventListener("change", renderBench);
void pollBench();
