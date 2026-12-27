// SPDX-License-Identifier: RPL-1.5
// App state (Zustand). One poll every 500 ms (`tick`: live progress, Info queue, toasts, update state).
// The list is never held whole (docs/v2/scale.md): pages of PAGE rows around what is on screen, fetched again when
// the list's revision changes; the sidebar numbers come from one SQL GROUP BY. Rows outside the list (a download
// window's own job, a dialog's job, a queue's file names) are kept in `rowsById`.
import { useEffect } from "react";
import { create } from "zustand";
import { api, errText, type Counts, type GrabSummary, type ImportPreview, type ListQ, type Live, type QueueView, type Row, type Sel, type Settings, type Tick, type Toast } from "./api";
import i18n from "./i18n";

export type Nav = "all" | "unfinished" | "done" | "smart" | `cat:${string}` | `q:${string}`;
/** the one G7 dialog open at a time */
/** a page GDM's own side asks to look up ("private:" in front: for a download of a private window) */
export const videoAsk = (s: string) => {
  const priv = s.startsWith("private:");
  return { k: "video" as const, url: priv ? s.slice(8) : s, auto: true, priv };
};
export type Dlg = { k: "batch" } | { k: "video"; url?: string; auto?: boolean; priv?: boolean } | { k: "import"; pv: ImportPreview } | { k: "refresh"; id: string } | { k: "url"; id: string } | { k: "grab"; project?: string };

export const PAGE = 200;
/** the list on screen: pages by number, each with the list generation it was fetched at */
export interface List { key: string; gen: number; total: number; pages: Record<number, { gen: number; rows: Row[] }> }

interface S {
  settings: Settings | null;
  list: List;
  /** first and last row index on screen */
  view: [number, number];
  counts: Counts | null;
  rowsById: Record<string, Row>;
  live: Record<string, Live>;
  rev: number;
  q: string;
  nav: Nav;
  /** selected rows (Ctrl/Shift+click); with `selAll` (Ctrl+A) every row of the list is selected and `sel` holds the
   *  ones Ctrl+clicked off. cur = the row with keyboard focus and the Shift+click anchor */
  sel: Set<string>;
  selAll: boolean;
  cur: string | null;
  /** a row to scroll into view once (tick nav "job:<id>") */
  reveal: string | null;
  toasts: Toast[];
  tick: Tick | null;
  adding: boolean;
  /** links dropped on the drop target, for the main window to add like a drop on itself */
  dropped: string[];
  infoClosed: string[];
  queues: QueueView[];
  grabProjects: GrabSummary[];
  dlg: Dlg | null;
  /** Settings dialog open, and its section (Tasks > Scheduler opens "queues") */
  settingsOpen: boolean;
  sec: string;
  /** the queue Settings > Queues opens on (a queue's right-click "Edit queue") */
  qEdit: string;
  /** the Smart Folders view opens with its "New smart folder" form (sidebar +) */
  sfNew: boolean;
  setQ: (q: string) => void;
  setNav: (n: Nav) => void;
  setSel: (ids: string[], cur?: string | null) => void;
  setView: (a: number, b: number) => void;
  /** fetch the missing or out-of-date pages around the view */
  fill: () => Promise<void>;
  /** rows by id into rowsById (a download window's job, a dialog's job, queue file names) */
  want: (ids: string[]) => Promise<void>;
  setAdding: (b: boolean) => void;
  dismiss: (n: number) => void;
  saveSettings: (p: Partial<Settings>) => Promise<void>;
  /** the list changed (rev): pages, numbers and rowsById are fetched again */
  refresh: () => Promise<void>;
  refreshQueues: () => Promise<void>;
  refreshGrab: () => Promise<void>;
  setDlg: (d: Dlg | null) => void;
  openSettings: (sec: string, qEdit?: string) => void;
  /** local notices (export saved, ...) use negative numbers so they never collide with backend toasts */
  notify: (kind: string, name: string, id?: string) => void;
  /** an error as a floating toast (never a line that pushes the page) in plain words when the code is known */
  say: (e: unknown, what?: string) => void;
}

let lastToast = 0;
let localToast = 0;
let qTimer: ReturnType<typeof setTimeout> | undefined;

export const useStore = create<S>((set, get) => ({
  settings: null,
  list: { key: "", gen: 0, total: -1, pages: {} },
  view: [0, 50],
  counts: null,
  rowsById: {},
  live: {},
  rev: -1,
  q: "",
  nav: "all",
  sel: new Set(),
  selAll: false,
  cur: null,
  reveal: null,
  toasts: [],
  tick: null,
  adding: false,
  dropped: [],
  infoClosed: [],
  queues: [],
  grabProjects: [],
  dlg: null,
  settingsOpen: false,
  sec: "general",
  qEdit: "main",
  sfNew: false,
  // a selection belongs to the view it was made in (Explorer, IDM): another category, queue or search starts with
  // none, so Delete/Resume never act on rows that are not on screen
  setQ: (q) => {
    set({ q, ...(q.trim() !== get().q.trim() ? { sel: new Set<string>(), selAll: false, cur: null } : {}) });
    // typing: one search when the keys stop (a common word on a million rows takes a few hundred ms)
    clearTimeout(qTimer);
    qTimer = setTimeout(requestFill, 150);
  },
  setNav: (nav) => {
    set({ nav, ...(nav !== get().nav ? { sel: new Set<string>(), selAll: false, cur: null } : {}) });
    requestFill();
  },
  setSel: (ids, cur) => set({ sel: new Set(ids), selAll: false, cur: cur === undefined ? (ids[ids.length - 1] ?? null) : cur }),
  setView: (a, b) => {
    const [x, y] = get().view;
    if (x === a && y === b) return;
    set({ view: [a, b] });
    requestFill();
  },
  fill: async () => {
    const st = get();
    if (!st.settings) return;
    const lq = listQ(st);
    const key = JSON.stringify(lq);
    let list = st.list;
    // another view, search or sort: start again (a query selection belongs to the view it was made in)
    if (list.key !== key) {
      list = { key, gen: list.gen, total: -1, pages: {} };
      set({ list, view: [0, 50], ...(st.selAll ? { selAll: false, sel: new Set<string>() } : {}) });
    }
    const [first, last] = pageRange(get().view);
    const need = [];
    for (let p = first; p <= last; p++) if ((list.pages[p]?.gen ?? -1) < list.gen && !inflight.has(`${key}#${list.gen}#${p}`)) need.push(p);
    await Promise.all(
      need.map(async (p, i) => {
        const tag = `${key}#${list.gen}#${p}`;
        inflight.add(tag);
        try {
          const r = await api.listPage(lq, p * PAGE, PAGE, i === 0 && (list.total < 0 || (list.pages[p]?.gen ?? -1) < list.gen));
          const cur = get().list;
          if (cur.key !== key || cur.gen !== list.gen) return;
          const pages = { ...cur.pages, [p]: { gen: list.gen, rows: r.rows } };
          // A slow response after a scrollbar jump must not evict the pages
          // on screen now. The scroll event that requested them has passed.
          const [lo, hi] = pageRange(get().view);
          for (const k of Object.keys(pages).map(Number)) if (k < lo - 4 || k > hi + 4) delete pages[k];
          set({ list: { ...cur, pages, total: r.total ?? cur.total } });
        } finally {
          inflight.delete(tag);
        }
      }),
    );
  },
  want: async (ids) => {
    const miss = ids.filter((id) => id && !(id in get().rowsById)).slice(0, 1000);
    if (!miss.length) return;
    const got = await api.rowsGet(miss);
    const rowsById = { ...get().rowsById };
    for (const id of miss) delete rowsById[id];
    for (const r of got) rowsById[r.id] = r;
    // a gone id is remembered as gone (no row), so it is not asked for again every render
    for (const id of miss) if (!rowsById[id]) rowsById[id] = null as unknown as Row;
    set({ rowsById });
  },
  setAdding: (adding) => set({ adding }),
  dismiss: (n) => set({ toasts: get().toasts.filter((t) => t.n !== n) }),
  saveSettings: async (p) => {
    // a refused setting (autostart, a folder) says why instead of the switch silently springing back (U5)
    const s = await api.settingsSet(p).catch((e) => {
      get().say(e);
      throw e;
    });
    set({ settings: s });
    applyLook(s);
  },
  refresh: async () => {
    const st = get();
    set({ list: { ...st.list, gen: st.list.gen + 1 } });
    // the selected ids are asked too: a removed row leaves the selection (Delete stayed enabled on a gone row)
    const known = [...new Set([...Object.keys(st.rowsById), ...(st.selAll ? [] : st.sel)])];
    if (known.length) {
      set({ rowsById: {} });
      await get().want(known);
      const s = get();
      const gone = [...s.sel].filter((id) => s.rowsById[id] === null);
      if (!s.selAll && gone.length) set({ sel: new Set([...s.sel].filter((id) => s.rowsById[id] !== null)), ...(gone.includes(s.cur ?? "") ? { cur: null } : {}) });
    }
    await get().fill();
  },
  refreshQueues: async () => set({ queues: await api.queueList() }),
  refreshGrab: async () => set({ grabProjects: await api.grabProjects().catch(() => []) }),
  setDlg: (dlg) => set({ dlg }),
  openSettings: (sec, qEdit = "main") => set({ settingsOpen: true, sec, qEdit }),
  notify: (kind, name, id = "") => set({ toasts: [...get().toasts, { n: --localToast, kind, id, name, dangerous: false }].slice(-4) }),
  say: (e, what = "") => {
    const msg = errSay(e);
    get().notify("error", what ? `${what} · ${msg}` : msg);
  },
}));

/** an error in the user's words: a code the app knows is translated, anything else is shown as it came */
export function errSay(e: unknown): string {
  const code = errText(e);
  return i18n.t(`errs.${code.split(":")[0].trim()}`, { defaultValue: code });
}

export function applyLook(s: Settings) {
  const dark = s.theme === "dark" || (s.theme === "system" && !matchMedia("(prefers-color-scheme: light)").matches);
  document.documentElement.dataset.theme = dark ? "dark" : "light";
  document.documentElement.lang = s.lang;
  if (i18n.language !== s.lang) void i18n.changeLanguage(s.lang);
}

/** settings, language and theme only: what the drop target needs (it runs no tick) */
export async function bootLook() {
  const s = await api.settingsGet();
  useStore.setState({ settings: s });
  applyLook(s);
  return s;
}

export async function boot() {
  await bootLook();
  matchMedia("(prefers-color-scheme: light)").addEventListener("change", () => {
    const cur = useStore.getState().settings;
    if (cur) applyLook(cur);
  });
  const main = new URLSearchParams(location.search).get("w") !== "dl";
  if (main) await useStore.getState().refreshQueues();
  if (main) await useStore.getState().refreshGrab();
  let n = 0;
  let countsAt = 0;
  let countsRev = -1;
  const loop = async () => {
    try {
      const t = await api.tick(lastToast);
      const st = useStore.getState();
      const live: Record<string, Live> = {};
      for (const l of t.live) live[l.id] = l;
      if (t.toasts.length) lastToast = Math.max(...t.toasts.map((x) => x.n));
      // the array changes only when a toast arrives: a new array every tick restarted the 8 s dismiss timer, so
      // toasts never went away. A newer toast for the same download replaces its older one (an "error" for a
      // file that then finished stayed next to its "downloaded" one; Windows Sandbox QA 2026-11-14)
      // within one tick too: the newest toast per download wins. A countdown is a banner with [Cancel]
      // (tick.countdown), never a toast that times out
      const fresh = t.toasts.filter((x, i, all) => x.kind !== "countdown" && (!x.id || !all.slice(i + 1).some((y) => y.id === x.id && y.kind !== "countdown")));
      const ids = new Set(fresh.map((x) => x.id).filter(Boolean));
      if (t.dropped?.length) set({ dropped: [...st.dropped, ...t.dropped] });
      if (t.nav === "add") set({ adding: true });
      else if (t.nav === "settings") set({ settingsOpen: true });
      else if (t.nav?.startsWith("video:")) {
        // "Download video" pressed in the browser: the quality list at once; a dialog the user is in (any modal:
        // Download Info, Settings, Add, another video) is never covered, the same ask waits in a toast instead
        const d = videoAsk(t.nav.slice(6));
        if (!st.dlg && !document.querySelector(".scrim")) set({ dlg: d });
        else st.notify("video-link", d.url, d.priv ? "auto-private" : "auto"); // sent by the page, not confirmed: its look-up stays auto
      }
      else if (t.nav?.startsWith("job:")) {
        const id = t.nav.slice(4);
        set({ nav: "all", q: "", sel: new Set([id]), selAll: false, cur: id, reveal: id });
        requestFill();
      }
      // the toasts as they are now, not the snapshot: a toast notify() added in this tick (a video ask) must stay
      set({ tick: t, live, ...(fresh.length ? { toasts: [...useStore.getState().toasts.filter((x) => !ids.has(x.id)), ...fresh].slice(-4) } : {}) });
      if (t.rev !== st.rev) {
        // settings first: changed in another window or the tray, they bump rev too. A failed list refresh below
        // must not keep a window on old settings (a download window wrote its old categories back over new ones)
        const s = await api.settingsGet();
        set({ settings: s });
        applyLook(s);
        if (st.rev !== -1) {
          if (main) await st.refresh();
          else {
            // a download window has no list (list_page is not granted to it): only the row of the job it shows now,
            // replaced in place so its view never blanks for a frame. The window is reused: asking for an earlier
            // job too is refused as a whole (own() in lib.rs), and the new job stayed at "0% downloading" for ever
            // after it had finished (Windows Sandbox QA 2026-12-15)
            const got = t.job ? await api.rowsGet([t.job]) : [];
            set({ rowsById: t.job ? { [t.job]: got[0] ?? (null as unknown as Row) } : {} });
          }
        }
        // last: a refresh that failed is tried again at the next tick, not lost until something else changes
        set({ rev: t.rev });
      }
      if (main && retryFill) requestFill();
      // the sidebar numbers: one GROUP BY, at most once a second
      if (main && t.rev !== countsRev && Date.now() - countsAt > 1000) {
        countsAt = Date.now();
        countsRev = t.rev;
        set({ counts: await api.listCounts() });
      }
      // queue membership changes bump rev; running/stopped and countdowns do not: every 2 s is enough
      if (main && (t.rev !== st.rev || t.toasts.length || n % 4 === 0)) await st.refreshQueues();
      n++;
    } catch {
      /* backend restarting: try again next tick */
    }
    setTimeout(loop, 500);
  };
  void loop();
}

const set = (p: Partial<S>) => useStore.setState(p);
const inflight = new Set<string>();

function pageRange([a, b]: [number, number]) {
  return [Math.max(0, Math.floor((a - PAGE / 2) / PAGE)), Math.floor((b + PAGE / 2) / PAGE)];
}

// A scroll or search can be the last input for a while. Retry a transient
// failure on the next successful tick, using the then-current viewport.
let retryFill = false;
export function requestFill() {
  retryFill = false;
  void useStore.getState().fill().catch(() => { retryFill = true; });
}

/** the sort rides in settings.columns as one "sort:<col>:<asc|desc>" entry */
export function sortModel(list: string[]) {
  const s = list.find((c) => c.startsWith("sort:"))?.split(":") ?? [];
  const by = s[1] === "status" ? "progress" : s[1];
  return { sortBy: ["name", "size", "progress", "speed", "eta", "added"].includes(by) ? by : null, desc: s[2] === "desc" };
}

export function listQ(st: { nav: Nav; q: string; settings: Settings | null }): ListQ {
  const { sortBy, desc } = sortModel(st.settings?.columns ?? []);
  return { view: st.nav === "smart" ? "all" : st.nav, q: st.q.trim() || null, sort: sortBy, desc };
}

/** a loaded row at a list index (undefined = its page is not here yet) */
export const rowAt = (l: List, i: number): Row | undefined => l.pages[Math.floor(i / PAGE)]?.rows[i % PAGE];

/** a row anywhere the window has it: the list's pages, then rowsById */
export function findRow(id: string): Row | undefined {
  const s = useStore.getState();
  for (const p of Object.values(s.list.pages)) {
    const r = p.rows.find((x) => x.id === id);
    if (r) return r;
  }
  return s.rowsById[id] ?? s.tick?.pending.find((x) => x.id === id) ?? undefined;
}

/** the index of a loaded row, -1 when its page is not here */
export function indexOf(l: List, id: string | null): number {
  if (!id) return -1;
  for (const [p, v] of Object.entries(l.pages)) {
    const i = v.rows.findIndex((x) => x.id === id);
    if (i >= 0) return Number(p) * PAGE + i;
  }
  return -1;
}

export const isSel = (s: { sel: Set<string>; selAll: boolean }, id: string) => (s.selAll ? !s.sel.has(id) : s.sel.has(id));

/** what a bulk action applies to: the ids picked, or the whole view but the ones Ctrl+clicked off */
export function selection(): Sel | null {
  const s = useStore.getState();
  if (s.selAll) return { k: "all", lq: listQ(s), except: [...s.sel] };
  return s.sel.size ? { k: "ids", ids: [...s.sel] } : null;
}

export function selCount(): number {
  const s = useStore.getState();
  return s.selAll ? Math.max(0, s.list.total - s.sel.size) : s.sel.size;
}

/** a job's row wherever it is (list pages, rowsById, the Info queue), fetched by id when missing.
 *  undefined = not known yet, null = gone */
export function useRow(id: string | null | undefined): Row | null | undefined {
  const r = useStore((s) => {
    if (!id) return undefined;
    if (s.rowsById[id]) return s.rowsById[id];
    for (const p of Object.values(s.list.pages)) {
      const x = p.rows.find((y) => y.id === id);
      if (x) return x;
    }
    return s.tick?.pending.find((x) => x.id === id) ?? (id in s.rowsById ? null : undefined);
  });
  useEffect(() => {
    if (id && r === undefined) void useStore.getState().want([id]);
  }, [id, r]);
  return r;
}
