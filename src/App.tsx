// SPDX-License-Identifier: RPL-1.5
// Main window (v2, design/mockups/v2/d.png): sidebar + toolbar + one dense list (TanStack Virtual) + status bar.
// Per-file controls live in the download window (Popup.tsx); double-click opens it. Download Info stays here as the
// fallback when every download window is busy, and for batches.
// All text is rendered as React text nodes (X-01); actions call commands with job ids only (X-02).
import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState, type DragEvent, type RefObject, type KeyboardEvent as RKE, type MouseEvent as RME } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { api, droppedLinks, errText, fileName, type GrabSummary, type QueueView, type Row, type Sel } from "./api";
import { errSay, findRow, indexOf, isSel, listQ, PAGE, requestFill, rowAt, selCount, selection, sortModel, useStore, videoAsk } from "./store";
import { bytes, eta, isActive, isDone, speed, view, type Action, type View } from "./status";
import type { Live } from "./api";
import { catIcon, ErrLine, ftClass, ftIcon, Icon, Menu, Modal, TitleBar, useSubmission, type MenuGroup, type MenuItem } from "./ui";
import { Onboarding, SettingsView, useBrowsers } from "./Settings";
import { Countdown, G7Dialogs, qName, QueueSelect, rememberDir } from "./Dialogs";
import { SmartFolders } from "./SmartFolders";
import { newQueue } from "./Queues";
import i18n from "./i18n";
import { version as VERSION } from "../package.json";

const NONE: Row[] = []; // a stable empty list: a new [] in a selector re-renders forever (React #185)
const LINK = /^(https?|ftps?):\/\/\S+$/i;

/** a smart folder's name; `general` is always "Other" (files no smart folder takes) */
export const catName = (lang: string, c: { id?: string; name_km: string; name_en: string }) => (c.id === "general" ? i18n.t("sf.other", { lng: lang }) : lang === "en" ? c.name_en : c.name_km);
/** a video page (not a file): it goes to "Add video" (quality list) instead of being downloaded as an HTML page */
const videoPage = (u: string) => /^https?:\/\/((www|m|music)\.)?(youtube\.com\/(watch|shorts\/|live\/)|youtu\.be\/)/i.test(u.trim());
/** a link typed, pasted or added: video pages open the quality list, everything else is a download */
export function addLink(u: string) {
  if (videoPage(u)) return void useStore.getState().setDlg({ k: "video", url: u.trim() });
  return api.addUrl(u.trim()).then((id) => {
    // the same unfinished link is already in the list: no new job and no Info dialog, its own window shows
    if (indexOf(useStore.getState().list, id) >= 0) useStore.setState({ sel: new Set([id]), selAll: false, cur: id, reveal: id });
    return id;
  });
}
/** Open / Open folder; a file moved or deleted outside GDM says so and offers Remove from list */
export const openJob = (id: string, folder = false) =>
  (folder ? api.folder(id) : api.open(id)).then(
    () => true,
    (e) => {
      const s = useStore.getState();
      if (errText(e) === "missing") s.notify("missing", findRow(id)?.name ?? "", id);
      else s.notify("error", errSay(e));
      return false;
    },
  );
/** a dialog is open: window-wide shortcuts (Ctrl+N, Ctrl+F, paste a link) must not act behind it */
const dialogOpen = () => !!document.querySelector(".scrim, .menu");
const typing = () => {
  const el = document.activeElement;
  return !!el && (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT");
};
/** the address as people read it (Khmer, spaces) instead of %E1%9E...; display only, the stored URL is never changed */
export const readable = (u: string) => {
  try {
    return decodeURI(u);
  } catch {
    return u;
  }
};

function useWide() {
  const [w, setW] = useState(window.innerWidth);
  useEffect(() => {
    const f = () => setW(window.innerWidth);
    window.addEventListener("resize", f);
    return () => window.removeEventListener("resize", f);
  }, []);
  return w;
}

export default function App() {
  const settings = useStore((s) => s.settings);
  if (!settings) return null;
  return (
    <>
      <TitleBar ver={VERSION} />
      {settings.onboarded ? (
        <Shell />
      ) : (
        <>
          <Onboarding />
          {/* downloads from the browser work before the first run is done: [Cancel] must be here too */}
          <div className="toasts" role="status" aria-live="polite">
            <Countdown />
          </div>
        </>
      )}
    </>
  );
}

function Shell() {
  const { t, i18n } = useTranslation();
  const nav = useStore((s) => s.nav);
  const setNav = useStore((s) => s.setNav);
  const settings = useStore((s) => s.settings);
  const queues = useStore((s) => s.queues);
  const grabProjects = useStore((s) => s.grabProjects);
  const c = useStore((s) => s.counts);
  const setOpen = useStore((s) => s.settingsOpen);
  const [why, setWhy] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; label: string; groups: MenuGroup[] } | null>(null);
  const adding = useStore((s) => s.adding);
  const lang = i18n.language;
  // one SQL GROUP BY (list_counts), never a pass over the rows
  const counts: Record<string, number> = { all: c?.all ?? 0, unfinished: c?.unfinished ?? 0, done: c?.done ?? 0 };
  for (const [k, n] of Object.entries(c?.cats ?? {})) counts["cat:" + k] = n;
  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      if (e.ctrlKey && e.key.toLowerCase() === "n" && !dialogOpen()) {
        e.preventDefault();
        useStore.getState().setAdding(true);
      }
    };
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  }, []);
  const after = () => void useStore.getState().refreshQueues();
  const putRows = (qid: string) => {
    const s = selection();
    if (s) void (s.k === "ids" ? api.queuePut(s.ids, qid) : api.bulk(s, "queue", qid)).then(after, (e) => useStore.getState().say(e));
  };
  const qMenu = (q: QueueView, x: number, y: number) =>
    setMenu({
      x,
      y,
      label: qName(t, q.def),
      groups: [
        { items: [q.state.active ? { label: t("q.stop"), onClick: () => void api.queueStop(q.def.id).then(after) } : { label: t("q.start"), onClick: () => void api.queueStart(q.def.id).then(after) }] },
        // IDM queue menu "Edit queue": its schedule, files, delete and "New queue" live in Settings > Queues
        { items: [{ label: t("q.edit"), onClick: () => useStore.getState().openSettings("queues", q.def.id) }] },
      ],
    });
  const gMenu = (p: GrabSummary, x: number, y: number) =>
    setMenu({
      x,
      y,
      label: p.name,
      groups: [
        {
          items: [
            { label: t("grab.open"), onClick: () => useStore.getState().setDlg({ k: "grab", project: p.id }) },
            { label: t("grab.schedule"), onClick: () => void scheduleProject(p).catch((e) => useStore.getState().say(e)) },
          ],
        },
        // the project's settings and list go; its downloads and files stay
        { items: [{ label: t("grab.del"), onClick: () => void api.grabProjectDelete(p.id).then(() => useStore.getState().refreshGrab(), (e) => useStore.getState().say(e)) }] },
      ],
    });
  return (
    <>
      <div id="shell" className="win">
        <div className="body">
          <nav className="rail" aria-label={t("nav.cats")}>
            <NavBtn ic="list-bullets" label={t("nav.all")} n={counts.all} sel={nav === "all"} onClick={() => setNav("all")} />
            <NavBtn ic="download-simple" label={t("nav.unfinished")} n={counts.unfinished} sel={nav === "unfinished"} sub onClick={() => setNav("unfinished")} />
            <NavBtn ic="check-circle" label={t("nav.done")} n={counts.done} sel={nav === "done"} sub onClick={() => setNav("done")} />
            <div className="grp sfgrp">
              <span>{t("sf.title")}</span>
              <button type="button" className="fx sfg" aria-label={t("sf.manage")} data-tip={t("sf.manage")} onClick={() => useStore.setState({ nav: "smart", sfNew: false })}>
                <Icon n="gear-six" />
              </button>
              <button type="button" className="fx sfg" aria-label={t("sf.new")} data-tip={t("sf.new")} onClick={() => useStore.setState({ nav: "smart", sfNew: true })}>
                <Icon n="plus" />
              </button>
            </div>
            <NavBtn ic="folder" label={t("sf.manage")} sel={nav === "smart"} onClick={() => useStore.setState({ nav: "smart", sfNew: false })} />
            {settings!.categories
              .filter((c) => counts["cat:" + c.id] || nav === `cat:${c.id}`)
              .map((c) => (
                <NavBtn key={c.id} ic={catIcon(c)} label={catName(lang, c)} n={counts["cat:" + c.id] ?? 0} sel={nav === `cat:${c.id}`} onClick={() => setNav(`cat:${c.id}`)} />
              ))}
            <div className="grp">{t("nav.queues")}</div>
            {queues.map((q) => (
              <div key={q.def.id} className="qnav">
                <NavBtn ic={q.def.sync ? "arrow-clockwise" : "queue"} label={qName(t, q.def)} n={q.n} sel={nav === `q:${q.def.id}`} onClick={() => setNav(`q:${q.def.id}`)} onMenu={(x, y) => qMenu(q, x, y)} onRows={() => putRows(q.def.id)} />
                <button
                  type="button"
                  className={"fx qgo" + (q.state.active ? " on" : "")}
                  tabIndex={-1}
                  aria-label={(q.state.active ? t("q.stop") : t("q.start")) + ": " + qName(t, q.def)}
                  data-tip={q.state.active ? t("q.stop") : t("q.start")}
                  onClick={() => void (q.state.active ? api.queueStop(q.def.id) : api.queueStart(q.def.id)).then(after)}
                >
                  <Icon n={q.state.active ? "pause" : "play"} />
                </button>
              </div>
            ))}
            {grabProjects.length > 0 && <div className="grp">{t("nav.grab")}</div>}
            {grabProjects.map((p) => (
              <NavBtn key={p.id} ic="globe" label={p.name} n={p.on} sel={false} onClick={() => useStore.getState().setDlg({ k: "grab", project: p.id })} onMenu={(x, y) => gMenu(p, x, y)} />
            ))}
            <div className="sp" />
            <NavBtn ic="gear-six" label={t("nav.settings")} sel={setOpen} onClick={() => useStore.setState({ settingsOpen: true })} />
          </nav>
          {nav === "smart" ? <SmartFolders /> : <Main onWhy={setWhy} />}
        </div>
      </div>
      {menu && <Menu {...menu} onClose={() => setMenu(null)} />}
      {setOpen && <SettingsView />}
      <InfoDialog />
      {adding && <AddDialog />}
      {why && <WhyDialog k={why} onClose={() => setWhy(null)} />}
      <G7Dialogs />
      <Toasts />
    </>
  );
}

/** IDM "Schedule" on a grabber project: its own queue (two tries per file, as IDM's grabber), edited where every
 * queue is (start, stop, days, synchronise every N minutes, when done) */
async function scheduleProject(p: GrabSummary) {
  const st = useStore.getState();
  const qs = st.settings!.queues;
  let qid = p.queue && qs.some((q) => q.id === p.queue) ? p.queue : null;
  if (!qid) {
    const q = newQueue(qs, p.name, false, 1);
    await st.saveSettings({ queues: [...qs, q] });
    await api.grabProjectSet(p.id, q.id, null);
    await Promise.all([st.refreshGrab(), st.refreshQueues()]);
    qid = q.id;
  }
  st.openSettings("queues", qid);
}

function NavBtn({ ic, label, n, sel, sub, onClick, onMenu, onRows }: { ic: string; label: string; n?: number; sel: boolean; sub?: boolean; onClick: () => void; onMenu?: (x: number, y: number) => void; onRows?: () => void }) {
  // In the full rail the visible label supplies the name. Only the icons need an override.
  const showLabel = useWide() >= 760;
  const [over, setOver] = useState(false);
  const rows = (e: DragEvent) => !!onRows && (e.dataTransfer.types.includes(ROWS_DRAG) || !!outRow);
  return (
    <button
      type="button"
      className={"fx nav" + (sub ? " sub" : "") + (sel ? " is-selected" : "") + (over ? " is-drop" : "")}
      aria-current={sel ? "page" : undefined}
      aria-label={showLabel ? undefined : label}
      data-tip={label}
      data-tip-overflow
      data-tip-side="right"
      onClick={onClick}
      onContextMenu={onMenu && ((e) => (e.preventDefault(), onMenu(e.clientX, e.clientY)))}
      onDragOver={(e) => rows(e) && (e.preventDefault(), (e.dataTransfer.dropEffect = outRow ? "copy" : "move"), setOver(true))}
      onDragLeave={() => setOver(false)}
      onDrop={(e) => {
        setOver(false);
        if (!rows(e)) return;
        e.preventDefault();
        e.stopPropagation();
        onRows!();
      }}
    >
      <Icon n={ic} fill={sel} />
      <span className="lbl" data-tip-measure>
        {label}
      </span>
      {n != null && (
        <span className="n" aria-hidden="true">
          {n}
        </span>
      )}
    </button>
  );
}

/** list row height, fixed (CSS .row): the virtual list places rows by it, so they never overlap */
const ROW_H = 34;
/** Chromium stops growing an element near 33.5M px (a million rows is 34M): past MAX_H the scroll bar is scaled,
 *  its position picks the row, and the rows on screen are drawn at the scroll position */
const MAX_H = 8_000_000;
const OVERSCAN = 8;

/** fixed-height rows over `total`: what is on screen and how to scroll a row into view */
function useRows(el: RefObject<HTMLDivElement | null>, total: number, listKey: string) {
  const [{ top, h, w, header }, setPos] = useState({ top: 0, h: 600, w: 1e4, header: 0 });
  useLayoutEffect(() => {
    const e = el.current;
    if (!e) return;
    const cols = e.querySelector(".cols");
    e.scrollTop = 0;
    const on = () => setPos({ top: e.scrollTop, h: e.clientHeight, w: e.clientWidth, header: cols?.clientHeight ?? 0 });
    on();
    e.addEventListener("scroll", on, { passive: true });
    const ro = new ResizeObserver(on);
    ro.observe(e);
    return () => (e.removeEventListener("scroll", on), ro.disconnect());
  }, [el, listKey]);
  const full = total * ROW_H;
  const height = Math.min(full, MAX_H);
  // The header occupies space above the rows even when it sticks to the top.
  const visible = Math.max(ROW_H, h - header);
  const fit = Math.max(0, total - visible / ROW_H);
  // the first row on screen, fractional: exact below MAX_H, proportional to the scroll bar above it
  const span = Math.max(1, height - visible);
  const first = full <= MAX_H ? top / ROW_H : Math.min(fit, (top / span) * fit);
  const items: { index: number; start: number }[] = [];
  for (let i = Math.max(0, Math.floor(first) - OVERSCAN); i < Math.min(total, Math.ceil(first + h / ROW_H) + OVERSCAN); i++) items.push({ index: i, start: top + (i - first) * ROW_H });
  const scrollToIndex = (i: number, center = false) => {
    const e = el.current;
    if (!e) return;
    if (full > MAX_H) {
      const rows = visible / ROW_H;
      if (!center && i >= first && i + 1 <= first + rows) return;
      const t = center ? i - (rows - 1) / 2 : i < first ? i : i + 1 - rows;
      e.scrollTop = (Math.min(fit, Math.max(0, t)) / Math.max(1, fit)) * span;
    } else if (center) e.scrollTop = i * ROW_H - (visible - ROW_H) / 2;
    else if (i * ROW_H < e.scrollTop) e.scrollTop = i * ROW_H;
    else if ((i + 1) * ROW_H > e.scrollTop + visible) e.scrollTop = (i + 1) * ROW_H - visible;
  };
  return { items, height, scrollToIndex, w };
}

export type Col = "name" | "size" | "progress" | "speed" | "eta" | "added" | "tried" | "queue" | "desc";
const COLS: Col[] = ["name", "size", "progress", "speed", "eta", "added", "tried", "queue", "desc"];
/** each column's floor in px: name, progress, speed and description share what is left above their floors, so
 *  turning on a column never squeezes the name to nothing (the speed column held 210 px of empty space) */
const MIN: Record<Col, number> = { name: 140, size: 84, progress: 110, speed: 110, eta: 76, added: 108, tried: 108, queue: 120, desc: 80 };
const WIDTH: Record<Col, string> = { name: "minmax(140px,2fr)", size: "84px", progress: "minmax(110px,170px)", speed: "minmax(110px,1fr)", eta: "76px", added: "108px", tried: "108px", queue: "120px", desc: "minmax(80px,1fr)" };
/** the columns that fit `w` px at their floors: the last optional ones are left out first */
const fitCols = (cols: Col[], w: number) => {
  const out = [...cols];
  while (out.reduce((a, c) => a + MIN[c], 0) > w) {
    const last = [...out].reverse().find((c) => OPTIONAL.includes(c));
    if (!last) break;
    out.splice(out.indexOf(last), 1);
  }
  return out;
};
const OPTIONAL: Col[] = ["size", "eta", "added", "tried", "queue", "desc"];
/** IDM: downloads dragged from the list onto a queue in the sidebar join it */
const ROWS_DRAG = "application/x-gdm-rows";
/** the finished row being dragged out as a file: Windows runs that drag, so the page sees files, not ROWS_DRAG */
let outRow: string | null = null;
const WIN = navigator.userAgent.includes("Windows");
const DEFAULT_ON = ["size", "eta", "added"];
const GRID_NARROW = "minmax(0,1fr) 150px";
/** IDM: the toolbar's buttons are the user's choice (right-click the toolbar); Add link and Tasks always stay */
const TB_ALL = ["resume", "pause", "delete", "queue", "grab", "video", "batch", "scheduler", "removeDone"] as const;
type Tb = (typeof TB_ALL)[number];
const TB_DEFAULT: Tb[] = ["resume", "pause", "delete", "queue", "grab"];
/** the buttons the user shows ("tb:resume,pause"); none saved = the default five */
const shownTb = (columns: string[]): Tb[] => {
  const e = columns.find((c) => c.startsWith("tb:"));
  return e ? e.slice(3).split(",").filter((b, i, a): b is Tb => TB_ALL.includes(b as Tb) && a.indexOf(b) === i) : TB_DEFAULT;
};
const TB_DRAG = "application/x-gdm-tb";
/** these act on the selected rows: a line stands between them and the others */
const TB_ROWS: Tb[] = ["resume", "pause", "delete", "removeDone"];
/** `from` takes the place of `to` (moved right: after it, moved left: before it) */
const moved = <T,>(all: T[], from: T, to: T): T[] => {
  const rest = all.filter((x) => x !== from);
  rest.splice(rest.indexOf(to) + (all.indexOf(from) < all.indexOf(to) ? 1 : 0), 0, from);
  return rest;
};
/** the optional columns the user shows ("cols:size,desc"); none saved = the default three */
const shownCols = (columns: string[]) => {
  const e = columns.find((c) => c.startsWith("cols:"));
  return e ? e.slice(5).split(",").filter(Boolean) : DEFAULT_ON;
};
/** the user's column order ("ord:size,name", IDM Columns dialog); a column it does not name keeps its usual place */
const colOrder = (columns: string[]): Col[] => {
  const o = (columns.find((c) => c.startsWith("ord:"))?.slice(4).split(",") ?? []).filter((c, i, a): c is Col => COLS.includes(c as Col) && a.indexOf(c) === i);
  if (!o.length) return COLS;
  const out = [...o];
  COLS.forEach((c, i) => out.includes(c) || out.splice(i, 0, c));
  return out;
};
const COL_DRAG = "application/x-gdm-col";
export const act = (r: Row, a: Action | undefined, onWhy: (k: string) => void, why?: string) => run(r, a, onWhy, why).catch((e) => useStore.getState().say(e, r.name));
async function run(r: Row, a: Action | undefined, onWhy: (k: string) => void, why?: string) {
  switch (a) {
    case "open":
      return openJob(r.id);
    case "openFolder":
      return openJob(r.id, true);
    case "why":
      return onWhy(why ?? "blocked");
    case "restart":
    case "fresh":
      return api.start(r.id, "restart");
    case "continueRisk":
      return api.start(r.id, "continue");
    case "resume":
    case "retry":
      return api.start(r.id);
    case "allow":
      return api.allowPrivate(r.id);
    case "useWindows":
      return api.windowsLoginAllow(r.id);
    case "openBrowser":
      return api.page(r.id);
    case "pause":
      return api.pause(r.id);
    case "findVideo":
      return useStore.getState().setDlg({ k: "video", url: r.url });
    case "newName": {
      const id = await api.addUrl(r.url, true);
      return id;
    }
  }
}

/** dropped links (on the window or the drop target): a video page opens Add video (the first one; one dialog at
 * a time), every other link is a download */
async function takeLinks(urls: string[]) {
  let video = false;
  for (const u of urls) {
    if (videoPage(u)) {
      if (!video) void addLink(u);
      video = true;
    } else await addLink(u)?.catch((e) => useStore.getState().notify("error", `${fileName(u)} · ${errSay(e)}`));
  }
}

/** double-click / Enter: a finished file opens (a program opens its folder instead), anything else opens its window */
const openRow = (r: Row, onWhy: (k: string) => void) =>
  isDone(r) ? void act(r, view(r).action, onWhy) : void api.popupOpen(r.id).catch((e) => errText(e) === "busy" && useStore.getState().notify("busy", r.name));

/** "Added": Today 14:02, Yesterday, 12 Dec */
function added(t: TFunction, lang: string, sec: number) {
  const d = new Date(sec * 1000);
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime();
  const diff = Math.round((day(new Date()) - day(d)) / 86_400_000);
  const loc = lang === "km" ? "km-KH" : "en-GB";
  if (diff === 0) return t("list.today", { t: d.toLocaleTimeString(loc, { hour: "2-digit", minute: "2-digit", hour12: false }) });
  if (diff === 1) return t("list.yesterday");
  const year = d.getFullYear() !== new Date().getFullYear() ? ` ${d.getFullYear()}` : ""; // "8 Dec" alone is ambiguous a year on
  // WebView2's ICU has no Khmer data: km-KH came out as "Sep 21" in the Khmer UI (names below = full ICU, Node)
  if (lang === "km") return `${d.getDate()} ${KM_MONTHS[d.getMonth()]}${year}`;
  return d.toLocaleDateString(loc, { day: "numeric", month: "short" }) + year;
}
const KM_MONTHS = ["មករា", "កុម្ភៈ", "មីនា", "មេសា", "ឧសភា", "មិថុនា", "កក្កដា", "សីហា", "កញ្ញា", "តុលា", "វិច្ឆិកា", "ធ្នូ"];

/** the Progress cell: bar + percent, or the word for a finished or failed download */
function progress(t: TFunction, r: Row, st: View, l?: Live): { pct: number; label: string; tone: string } {
  const total = l?.total || r.size || 0;
  const pct = total ? Math.min(100, Math.floor(((l?.done ?? r.done) / total) * 100)) : 0;
  if (isDone(r)) return { pct: 100, label: t("list.done"), tone: "done" };
  if (r.state === "finalizing") return { pct: 100, label: "100%", tone: "info" };
  if (st.tone === "err") return { pct: 0, label: t("list.error"), tone: "err" };
  return { pct, label: total ? `${pct}%` : "·", tone: st.barTone ?? (st.tone === "warn" ? "warn" : "") };
}

function Main({ onWhy }: { onWhy: (k: string) => void }) {
  const { t, i18n } = useTranslation();
  const { list, nav, q, setQ, sel, selAll, cur, setSel, live, tick, settings, queues } = useStore();
  const { sortBy, desc } = sortModel(settings!.columns);
  // the search box has its own pause (store.setQ): only the view and the sort fetch at once
  const key = JSON.stringify(listQ({ nav, q: "", settings }));
  useEffect(requestFill, [key]);
  const total = Math.max(0, list.total);
  // speed/eta: the backend puts the downloading rows first; they are ordered here by live speed
  const head = useMemo(() => {
    const p0 = list.pages[0]?.rows;
    if (!p0 || (sortBy !== "speed" && sortBy !== "eta") || nav.startsWith("q:")) return null;
    const k = p0.findIndex((r) => r.state !== "downloading");
    const n = k < 0 ? p0.length : k;
    const left = (j: Row) => (live[j.id] ? (live[j.id].total - live[j.id].done) / (live[j.id].speed || 1) : Infinity);
    const val = (j: Row) => (sortBy === "speed" ? (live[j.id]?.speed ?? 0) : left(j));
    return [...p0.slice(0, n).sort((a, b) => (val(a) - val(b)) * (desc ? -1 : 1)), ...p0.slice(n)];
    // live speed changes every tick: sorting by speed/eta re-sorts then, by design
  }, [list, live, sortBy, desc, nav]);
  const rowIx = (i: number) => (head && i < PAGE ? head[i] : rowAt(list, i));
  const [menu, setMenu] = useState<{ x: number; y: number; label: string; groups: MenuGroup[] } | null>(null);
  const w = useWide();
  // toolbar words need ~860 px beside the 196 px sidebar; below that the buttons are icons with their name as a tooltip
  const tb = shownTb(settings!.columns);
  const words = w >= 1100 + Math.max(0, tb.length - TB_DEFAULT.length) * 150;
  const narrow = w < 760;
  const shown = shownCols(settings!.columns);
  const order = colOrder(settings!.columns);
  const want: Col[] = narrow ? ["name", "progress"] : order.filter((c) => !OPTIONAL.includes(c) || shown.includes(c));
  const keep = (prefix: string) => settings!.columns.filter((c) => !c.startsWith(prefix));
  const sortClick = (c: Col) => {
    const next: [Col, boolean] | null = sortBy !== c ? [c, false] : !desc ? [c, true] : null;
    void useStore.getState().saveSettings({ columns: [...keep("sort:"), ...(next ? [`sort:${next[0]}:${next[1] ? "desc" : "asc"}`] : [])] });
  };
  // a header dropped on another takes its place (dragged right: after it, left: before it)
  const colDrop = (from: Col, to: Col) => {
    if (from === to || !COLS.includes(from)) return;
    void useStore.getState().saveSettings({ columns: [...keep("ord:"), `ord:${moved(order, from, to).join(",")}`] });
  };
  const colMenu = (x: number, y: number) =>
    setMenu({
      x,
      y,
      label: t("cols.choose"),
      groups: [
        {
          label: t("cols.choose"),
          items: OPTIONAL.map((c) => ({
            label: t(`cols.${c}`),
            checked: shown.includes(c),
            onClick: () => void useStore.getState().saveSettings({ columns: [...keep("cols:"), `cols:${OPTIONAL.filter((o) => (o === c ? !shown.includes(o) : shown.includes(o))).join(",")}`] }),
          })),
        },
        ...(order === COLS ? [] : [{ items: [{ label: t("cols.reset"), onClick: () => void useStore.getState().saveSettings({ columns: keep("ord:") }) }] }]),
      ],
    });
  const scroller = useRef<HTMLDivElement>(null);
  const v = useRows(scroller, total, list.key);
  const cols = narrow ? want : fitCols(want, v.w - 16); // .list has 8px padding at each side
  const grid = narrow ? GRID_NARROW : cols.map((c) => WIDTH[c]).join(" ");
  const items = v.items;
  // the pages around what is on screen are fetched (store.fill); nothing else of the list is held
  useEffect(() => {
    if (items.length) useStore.getState().setView(items[0].index, items[items.length - 1].index);
  });
  const curIdx = indexOf(list, cur);
  // a job shown from the tray or a download window (tick nav "job:<id>") scrolls into view once its page is here
  const reveal = useStore((s) => s.reveal);
  useEffect(() => {
    if (!reveal || !list.pages[0]) return;
    const i = indexOf(list, reveal);
    if (i >= 0) v.scrollToIndex(i, true);
    useStore.setState({ reveal: null });
  }, [reveal, list, v]);
  // a key press moved to a row whose page was not here yet: it is selected when the page arrives
  const [goTo, setGoTo] = useState<number | null>(null);
  // the Shift+click anchor's index: its page may have left memory since
  const anchor = useRef(-1);
  useEffect(() => {
    const r = goTo == null ? undefined : rowIx(goTo);
    if (!r) return;
    setSel([r.id]);
    anchor.current = goTo!;
    setGoTo(null);
    requestAnimationFrame(() => document.getElementById("row-" + r.id)?.focus());
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [goTo, list]);
  const nSel = selAll ? Math.max(0, total - sel.size) : sel.size;
  const speedSum = Object.values(live).reduce((a, l) => a + l.speed, 0);
  const title = nav.startsWith("cat:")
    ? catName(i18n.language, settings!.categories.find((c) => c.id === nav.slice(4)) ?? { name_km: "", name_en: "" })
    : nav.startsWith("q:")
      ? qName(t, settings!.queues.find((x) => x.id === nav.slice(2)))
      : t(`title.${nav}`);
  const at = (el: Element) => {
    const b = el.getBoundingClientRect();
    return { x: b.left, y: b.bottom + 4 };
  };
  const after = () => void useStore.getState().refreshQueues();
  // every completed download, not only those matching the search box: one query selection, batched in SQL
  const removeDone = () => void api.bulk({ k: "all", lq: { view: "done", q: null, sort: null, desc: false }, except: [] }, "remove");
  // nothing selected: Resume all / Pause all. A selection (or Ctrl+A on a million rows) is one bulk call
  const resume = (s: Sel | null) => void (s ? api.bulk(s, "start") : api.resumeAll());
  const pause = (s: Sel | null) => void (s ? api.bulk(s, "pause") : api.pauseAll());
  const del = (s: Sel | null, file: boolean) => {
    if (!s) return;
    // one row: job_remove (it asks before throwing away downloaded parts); more: one bulk call that asks once
    if (s.k === "ids" && s.ids.length === 1) {
      const r = findRow(s.ids[0]);
      void api.remove(s.ids[0], file && !!r && isDone(r));
    } else void api.bulk(s, file ? "removeFile" : "remove");
  };
  // one queue for the toolbar: the one on screen, else the main queue
  const qid = nav.startsWith("q:") ? nav.slice(2) : "main";
  const qRun = !!queues.find((x) => x.def.id === qid)?.state.active;
  // IDM context menu; items that do not apply are left out, not greyed. Several rows selected: the menu acts on all.
  const oops = (r: Row) => (e: unknown) => (errText(e) === "missing" ? useStore.getState().notify("missing", r.name, r.id) : useStore.getState().say(e, r.name));
  const rowMenu = (r: Row, x: number, y: number) => {
    const s = useStore.getState();
    const many = isSel(s, r.id) && selCount() > 1;
    const target: Sel = many ? selection()! : { k: "ids", ids: [r.id] };
    // the menu shows what applies to the selected rows on screen; a selection reaching rows not loaded offers it all
    const loaded = many ? Object.values(s.list.pages).flatMap((p) => p.rows.filter((j) => isSel(s, j.id))) : [r];
    const big = many && (s.selAll || loaded.length < s.sel.size);
    const list = { some: (f: (j: Row) => boolean) => big || loaded.some(f) };
    const one = !many;
    const putQ = (qid: string | null) => void (target.k === "ids" ? api.queuePut(target.ids, qid) : api.bulk(target, "queue", qid)).then(after);
    const items = (a: (MenuItem | false)[]) => a.filter((i): i is MenuItem => !!i);
    const more = items([
      one && { label: t("rm.window"), onClick: () => void api.popupOpen(r.id).catch((e) => errText(e) === "busy" && s.notify("busy", r.name)) },
      one && isDone(r) && { label: t("rm.rename"), onClick: () => void api.jobRename(r.id).then((p) => p && s.notify("moved", p), oops(r)) },
      one && isDone(r) && { label: t("rm.again"), onClick: () => void api.jobAgain(r.id).then((page) => page && s.setDlg(videoAsk(page)), oops(r)) },
      one && !isDone(r) && { label: t("q.refresh"), onClick: () => s.setDlg({ k: "refresh", id: r.id }) },
      one && !isActive(r) && !isDone(r) && { label: t("prop.url"), onClick: () => s.setDlg({ k: "url", id: r.id }) },
      one && !isActive(r) && !isDone(r) && r.done === 0 && {
        label: t("act.moveTo"),
        onClick: () =>
          void api.jobMove(r.id).then(
            (nid) => nid && s.setSel([nid]),
            (e) => s.notify("error", t(`prop.e.${errText(e)}`, { defaultValue: errText(e) })),
          ),
      },
      ...settings!.queues.filter((x) => list.some((j) => j.queue !== x.id)).map((x) => ({ label: t("rm.addTo", { q: qName(t, x) }), onClick: () => putQ(x.id) })),
      list.some((j) => !!j.queue) && { label: t("q.removeFrom"), onClick: () => putQ(null) },
    ]);
    // the fix a failed or stopped download offers (Try again, Why?, Allow, ...) comes first
    const st = view(r, live[r.id]);
    const own = one ? [...new Set([st.action, st.second])].filter((a): a is Action => !!a && !["open", "openFolder", "pause", "resume"].includes(a)) : [];
    setMenu({
      x,
      y,
      label: t("q.menu"),
      groups: [
        { items: own.map((a) => ({ label: t(`act.${a}`), onClick: () => void act(r, a, onWhy, st.why) })) },
        {
          items: items([
            one && isDone(r) && !r.dangerous && { label: t("act.open"), onClick: () => void openJob(r.id) },
            one && WIN && r.state === "complete" && !r.dangerous && { label: t("pop.openWith"), onClick: () => void api.open(r.id, true).catch(oops(r)) },
            one && (isDone(r) || r.done > 0) && { label: t("act.openFolder"), onClick: () => void openJob(r.id, true) },
            one && { label: t("rm.copy"), onClick: () => void navigator.clipboard?.writeText(r.url).catch(() => {}) },
          ]),
        },
        {
          items: items([
            list.some((j) => !isActive(j) && !isDone(j)) && { label: t("act.resume"), onClick: () => resume(target) },
            list.some(isActive) && { label: one && live[r.id]?.rec ? t("act.stopSave") : t("act.pause"), onClick: () => pause(target) },
          ]),
        },
        {
          items: items([
            { label: t("rm.delete"), onClick: () => del(target, false) },
            list.some(isDone) && { label: t("rm.deleteFile"), onClick: () => del(target, true) },
          ]),
        },
        { items: more.length ? [{ label: t("rm.more"), sub: [{ items: more }] }] : [] },
      ].filter((g) => g.items.length),
    });
  };
  const tasks = (el: Element) => {
    const s = useStore.getState();
    setMenu({
      ...at(el),
      label: t("tasks.menu"),
      groups: [
        {
          items: [
            { label: t("tasks.batch"), onClick: () => s.setDlg({ k: "batch" }) },
            { label: t("tasks.video"), onClick: () => s.setDlg({ k: "video" }) },
          ],
        },
        {
          items: [
            { label: t("tasks.import"), onClick: () => void api.importPick().then((pv) => pv && s.setDlg({ k: "import", pv }), (e) => s.notify("error", t(`imp.e.${errText(e)}`, { defaultValue: errText(e) }))) },
            { label: t("tasks.export"), onClick: () => void api.exportPick().then((p) => p && s.notify("exported", fileName(p)), (e) => s.notify("error", errText(e))) },
          ],
        },
        {
          items: [
            { label: t("tasks.scheduler"), onClick: () => s.openSettings("queues") },
            { label: t("act.removeDone"), onClick: removeDone },
          ],
        },
        { items: [{ label: t("tb.choose") + "…", onClick: () => tbMenu(at(el).x, at(el).y) }] },
      ],
    });
  };
  const saveTb = (l: Tb[]) => void useStore.getState().saveSettings({ columns: [...keep("tb:"), `tb:${l.join(",")}`] });
  // `on` = the button right-clicked: it moves by the menu too (dragging it does the same)
  const tbMenu = (x: number, y: number, on?: Tb) => {
    const i = on ? tb.indexOf(on) : -1;
    setMenu({
      x,
      y,
      label: t("tb.choose"),
      groups: [
        ...(i < 0
          ? []
          : [
              {
                label: t(`tb.b.${tb[i]}`),
                items: [
                  ...(i > 0 ? [{ label: t("tb.left"), onClick: () => saveTb(moved(tb, tb[i], tb[i - 1])) }] : []),
                  ...(i < tb.length - 1 ? [{ label: t("tb.right"), onClick: () => saveTb(moved(tb, tb[i], tb[i + 1])) }] : []),
                ],
              },
            ].filter((g) => g.items.length)),
        {
          label: t("tb.choose"),
          items: TB_ALL.map((b) => ({
            label: t(`tb.b.${b}`),
            checked: tb.includes(b),
            onClick: () => saveTb(tb.includes(b) ? tb.filter((o) => o !== b) : [...tb, b]),
          })),
        },
        { items: [{ label: t("tb.reset"), onClick: () => void useStore.getState().saveSettings({ columns: keep("tb:") }) }] },
      ],
    });
  };
  const tbBtn: Record<Tb, { ic: string; label: string; disabled?: boolean; onClick: () => void }> = {
    resume: { ic: "play", label: t("tb.resume"), onClick: () => resume(selection()) },
    pause: { ic: "pause", label: t("tb.pause"), onClick: () => pause(selection()) },
    delete: { ic: "trash", label: t("tb.delete"), disabled: !nSel, onClick: () => del(selection(), false) },
    removeDone: { ic: "check-circle", label: t("tb.b.removeDone"), onClick: removeDone },
    queue: { ic: "queue", label: qRun ? t("q.stop") : t("q.start"), onClick: () => void (qRun ? api.queueStop(qid) : api.queueStart(qid)).then(after) },
    scheduler: { ic: "clock", label: t("tasks.scheduler"), onClick: () => useStore.getState().openSettings("queues") },
    grab: { ic: "globe", label: t("tb.grab"), onClick: () => useStore.getState().setDlg({ k: "grab" }) },
    video: { ic: "file-video", label: t("tasks.video"), onClick: () => useStore.getState().setDlg({ k: "video" }) },
    batch: { ic: "list-bullets", label: t("tb.b.batch"), onClick: () => useStore.getState().setDlg({ k: "batch" }) },
  };
  const searchRef = useRef<HTMLInputElement>(null);
  const [searching, setSearching] = useState(false);
  useLayoutEffect(() => {
    if (searching) searchRef.current?.focus();
  }, [searching]);

  const click = (e: RME, r: Row, i: number) => {
    const s = useStore.getState();
    if (!e.shiftKey) anchor.current = i;
    if (e.shiftKey && s.cur) {
      const a = indexOf(s.list, s.cur) >= 0 ? indexOf(s.list, s.cur) : anchor.current;
      const [lo, hi] = a < 0 ? [i, i] : [Math.min(a, i), Math.max(a, i)];
      const ids: string[] = [];
      for (let k = lo; k <= hi; k++) {
        const row = rowIx(k);
        if (!row) break; // no need to walk the rest of a million-row range
        ids.push(row.id);
      }
      // a range reaching rows not loaded asks the backend for their ids (at most 100 000)
      if (ids.length === hi - lo + 1) s.setSel(ids, s.cur);
      else void api.listIds(listQ(s), lo, hi - lo + 1).then((x) => {
        const now = useStore.getState();
        if (now.sel === s.sel && now.list.key === s.list.key) now.setSel(x, s.cur);
      }, (e) => s.say(e));
    } else if (e.ctrlKey || e.metaKey) {
      // works the same after Ctrl+A: there `sel` holds the rows taken off
      const n = new Set(s.sel);
      if (n.has(r.id)) n.delete(r.id);
      else n.add(r.id);
      useStore.setState({ sel: n, cur: r.id });
    } else s.setSel([r.id]);
  };
  const onKey = (e: RKE) => {
    if (!total || (e.target as HTMLElement).closest(".cols")) return;
    const go = (i: number) => {
      const k = Math.max(0, Math.min(total - 1, i));
      v.scrollToIndex(k);
      setGoTo(k);
    };
    // the row with keyboard focus leads (Tab lands on a row before anything is selected)
    const focused = document.activeElement?.id.startsWith("row-") ? indexOf(list, document.activeElement.id.slice(4)) : -1;
    const base = focused >= 0 ? focused : curIdx;
    const r = base >= 0 ? rowIx(base) : null;
    if (e.key === "ArrowDown") go(base + 1);
    else if (e.key === "ArrowUp") go(base - 1);
    else if (e.key === "Home") go(0);
    else if (e.key === "End") go(total - 1);
    else if (e.key === "Delete" && nSel) del(selection(), e.shiftKey);
    else if (!r) return;
    else if (e.key === "Enter") openRow(r, onWhy);
    else if (e.key === " ") void (isActive(r) ? api.pause(r.id) : api.start(r.id));
    else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
      const b = document.getElementById("row-" + r.id)!.getBoundingClientRect();
      rowMenu(r, b.left + 40, b.bottom);
    } else return;
    e.preventDefault();
  };
  // Ctrl+A selects every row of the view as a query (a million rows are never loaded for it), not while typing or
  // behind a dialog
  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      if (!e.ctrlKey || dialogOpen()) return;
      const key = e.key.toLowerCase();
      if (key === "f") {
        e.preventDefault();
          setSearching(true);
      } else if (key === "a" && !typing()) {
        e.preventDefault();
        useStore.setState({ selAll: true, sel: new Set() });
      }
    };
    const paste = (e: ClipboardEvent) => {
      if (dialogOpen() || typing()) return;
      const s = e.clipboardData?.getData("text/plain")?.trim() ?? "";
      const many = droppedLinks("", s, 1000); // IDM "Add batch download from clipboard": one link per line
      const one = many[0] ?? s; // the same link on two lines is one link
      if (many.length > 1) void takeLinks(many);
      else if (LINK.test(one)) void addLink(one)?.catch((e) => useStore.getState().say(e, fileName(one)));
    };
    window.addEventListener("keydown", k);
    window.addEventListener("paste", paste);
    return () => {
      window.removeEventListener("keydown", k);
      window.removeEventListener("paste", paste);
    };
  }, []);
  // P1 #21: links dropped on the window (the WebView gets the drop: dragDropEnabled is false), at most 50
  const onDrop = async (e: DragEvent) => {
    e.preventDefault();
    if (e.dataTransfer.types.includes(ROWS_DRAG)) return;
    await takeLinks(droppedLinks(e.dataTransfer.getData("text/uri-list"), e.dataTransfer.getData("text/plain")));
  };
  // links dropped on the drop target (its own small window) take the same path, in the order they came
  const dropped = useStore((s) => s.dropped);
  useEffect(() => {
    if (!dropped.length) return;
    useStore.setState({ dropped: [] });
    void takeLinks(dropped);
  }, [dropped]);
  const upd = tick?.update;
  const banner = tick?.banner;
  const browsers = useBrowsers();
  const noExt = settings!.catch_enabled && browsers.length > 0 && !browsers.some((b) => b.connected);
  return (
    <main className="main" onDragOver={(e) => e.preventDefault()} onDrop={(e) => void onDrop(e)}>
      <div className="col">
        <div
            className="top"
            data-search={searching || !!q || undefined}
          onContextMenu={(e) => {
            if ((e.target as Element).closest("input")) return; // the search box keeps its own menu
            e.preventDefault();
            tbMenu(e.clientX, e.clientY, (e.target as Element).closest<HTMLElement>("[data-tb]")?.dataset.tb as Tb | undefined);
          }}
        >
          <button type="button" className="fx btn btn-p fx-strong" aria-label={t("tb.add")} data-tip={w < 580 ? t("tb.add") : undefined} onClick={() => useStore.getState().setAdding(true)}>
            <Icon n="plus" />
            <span>{t("tb.add")}</span>
          </button>
          {tb.map((b, i) => (
            <Fragment key={b}>
              {i > 0 && TB_ROWS.includes(b) !== TB_ROWS.includes(tb[i - 1]) && <span className="tsep" aria-hidden="true" />}
              <ToolBtn {...tbBtn[b]} id={b} words={words} onMove={(from) => TB_ALL.includes(from) && from !== b && tb.includes(from) && saveTb(moved(tb, from, b))} />
            </Fragment>
          ))}
          <ToolBtn ic="dots-three" label={t("tasks.menu")} words={false} menu onClick={(e) => tasks(e.currentTarget)} />
          <label className="search">
            <Icon n="magnifying-glass" />
            <input ref={searchRef} type="search" value={q} placeholder={t("search")} aria-label={t("search")}
              onFocus={() => setSearching(true)} onBlur={() => setSearching(false)}
              onKeyDown={(e) => {
                if (e.key === "Escape" && !e.nativeEvent.isComposing && !q) e.currentTarget.blur();
              }}
              onChange={(e) => setQ(e.target.value)} />
          </label>
        </div>
        <div className="list" ref={scroller} role="grid" aria-label={title} aria-multiselectable="true" aria-rowcount={total + 1} onKeyDown={onKey}>
          <div
            className="cols"
            role="row"
            aria-rowindex={1}
            style={{ gridTemplateColumns: grid }}
            onContextMenu={(e) => {
              e.preventDefault();
              if (!narrow) colMenu(e.clientX, e.clientY);
            }}
          >
            {cols.map((c) => (
              <span
                key={c}
                role="columnheader"
                draggable={!narrow}
                onDragStart={(e) => (e.dataTransfer.setData(COL_DRAG, c), (e.dataTransfer.effectAllowed = "move"))}
                onDragOver={(e) => e.dataTransfer.types.includes(COL_DRAG) && (e.preventDefault(), (e.dataTransfer.dropEffect = "move"))}
                onDrop={(e) => {
                  if (!e.dataTransfer.types.includes(COL_DRAG)) return;
                  e.preventDefault();
                  e.stopPropagation();
                  colDrop(e.dataTransfer.getData(COL_DRAG) as Col, c);
                }}
                aria-sort={sortBy === c ? (desc ? "descending" : "ascending") : undefined}>
                {c === "desc" || c === "queue" || c === "tried" ? (
                  <span className="colh">{t(`cols.${c}`)}</span>
                ) : (
                  <button type="button" className="fx colh" data-tip={t("cols.hint")} onClick={() => sortClick(c)}>
                    {t(`cols.${c}`)}
                    {sortBy === c && <Icon n="caret-down" />}
                  </button>
                )}
              </span>
            ))}
          </div>
          {list.total === 0 && (
            <div role="row">
              <div role="gridcell" className="empty">
                <p>{q ? t("noMatch") : t("empty")}</p>
                {!q && (
                  <button type="button" className="fx btn btn-p fx-strong" onClick={() => useStore.getState().setAdding(true)}>
                    <Icon n="plus" />
                    {t("tb.add")}
                  </button>
                )}
              </div>
            </div>
          )}
          <div style={{ height: v.height, position: "relative" }}>
            {items.map((it) => {
              const r = rowIx(it.index);
              // a row whose page is on its way: an empty row of the same height (no jump when it arrives)
              if (!r) return <div key={"i" + it.index} className="row ghost" role="row" aria-rowindex={it.index + 2} aria-busy="true" style={{ position: "absolute", top: 0, left: 0, right: 0, height: ROW_H, transform: `translateY(${it.start}px)` }} />;
              return (
                <div key={r.id} style={{ position: "absolute", top: 0, left: 0, right: 0, transform: `translateY(${it.start}px)` }}>
                  <RowView
                    r={r}
                    idx={it.index}
                    sel={selAll ? !sel.has(r.id) : sel.has(r.id)}
                    focusable={r.id === cur || (curIdx < 0 && it.index === 0)}
                    onWhy={onWhy}
                    cols={cols}
                    grid={grid}
                    onClick={(e) => click(e, r, it.index)}
                    onMenu={(x, y) => {
                      if (!isSel(useStore.getState(), r.id)) setSel([r.id]);
                      rowMenu(r, x, y);
                    }}
                  />
                </div>
              );
            })}
          </div>
        </div>
        <footer className="foot">
          <span className="spd">
            {t("foot.total")} <b className="num">{speed(speedSum)}</b>
          </span>
          <button
            type="button"
            className="fx pill"
            onClick={() => void useStore.getState().saveSettings({ limit_on: !settings!.limit_on, limit_kbps: settings!.limit_kbps || 512 })}
          >
            <Icon n="gauge" />
            {settings!.limit_on ? t("foot.limitOn", { v: `${settings!.limit_kbps} KB/s` }) : t("foot.limitOff")}
          </button>
          {/* notices sit in this one footer slot: the list never moves when one appears.
              An operational warning (read-only database, restored backup, browser pipe) outranks an update notice. */}
          <span className="sp">
            {banner ? (
              <Banner text={banner.startsWith("restored:") ? t("banner.restored", { name: banner.slice(9) }) : banner === "readonly" ? t("banner.readonly") : banner === "damaged" ? t("banner.damaged") : t("banner.pipe")} />
            ) : noExt ? (
              <div className="banner warn" role="status">
                <Icon n="puzzle-piece" />
                <span data-tip-overflow data-tip={t("banner.noExt")}>{t("banner.noExt")}</span>
                <button type="button" className="fx act" onClick={() => useStore.getState().openSettings("browsers")}>
                  {t("banner.noExtGo")}
                </button>
              </div>
            ) : (
              upd && (upd.state === "ready" || upd.state === "available" || upd.state === "failed") && <UpdateBanner />
            )}
          </span>
          <span className="clip1 cnt" data-tip-overflow data-tip={t("foot.hint")}>
            {t("foot.items", { n: total })}
            {!banner && !noExt && !(upd && ["ready", "available", "failed"].includes(upd.state)) && " · " + t("foot.hint")}
          </span>
        </footer>
      </div>
      {menu && <Menu {...menu} onClose={() => setMenu(null)} />}
    </main>
  );
}

function ToolBtn({ ic, label, words, menu, disabled, onClick, id, onMove }: { ic: string; label: string; words: boolean; menu?: boolean; disabled?: boolean; onClick: (e: RME<HTMLButtonElement>) => void; id?: Tb; onMove?: (from: Tb) => void }) {
  return (
    <button
      type="button"
      className={"fx btn btn-s tb" + (words ? "" : " icon")}
      aria-label={words ? undefined : label}
      data-tip={words ? undefined : label}
      data-tip-side="bottom"
      aria-haspopup={menu ? "menu" : undefined}
      disabled={disabled}
      onClick={onClick}
      data-tb={id}
      draggable={!!id}
      onDragStart={(e) => id && (e.dataTransfer.setData(TB_DRAG, id), (e.dataTransfer.effectAllowed = "move"))}
      onDragOver={(e) => onMove && e.dataTransfer.types.includes(TB_DRAG) && (e.preventDefault(), (e.dataTransfer.dropEffect = "move"))}
      onDrop={(e) => {
        if (!onMove || !e.dataTransfer.types.includes(TB_DRAG)) return;
        e.preventDefault();
        e.stopPropagation();
        onMove(e.dataTransfer.getData(TB_DRAG) as Tb);
      }}
    >
      <Icon n={ic} />
      {words && <span>{label}</span>}
    </button>
  );
}

function RowView({ r, idx, sel, focusable, onWhy, cols, grid, onClick, onMenu }: { r: Row; idx: number; sel: boolean; focusable: boolean; onWhy: (k: string) => void; cols: Col[]; grid: string; onClick: (e: RME) => void; onMenu: (x: number, y: number) => void }) {
  const { t, i18n } = useTranslation();
  const l = useStore((s) => s.live[r.id]);
  const st = view(r, l);
  const p = progress(t, r, st, l);
  const text = t(`st.${st.key}`, st.vars ?? {});
  const running = !!l && r.state === "downloading";
  const showAct = st.action && st.key !== "paused" && !["pause", "resume", "open", "openFolder"].includes(st.action);
  const qn = useStore((s) => (cols.includes("queue") && r.queue ? qName(t, s.settings?.queues.find((x) => x.id === r.queue)) : ""));
  return (
    <div
      id={"row-" + r.id}
      role="row"
      aria-rowindex={idx + 2}
      aria-selected={sel}
      tabIndex={focusable ? 0 : -1}
      className={"fx row" + (sel ? " is-selected" : "")}
      style={{ gridTemplateColumns: grid }}
      onMouseDown={(e) => e.shiftKey && e.preventDefault()}
      onClick={onClick}
      onDoubleClick={(e) => {
        if (!(e.target as Element).closest("button")) openRow(r, onWhy);
      }}
      draggable
      onDragStart={(e) => {
        const s = useStore.getState();
        // one finished file is dragged as the file itself (IDM: to Explorer, a player, a chat); a queue in the
        // sidebar takes it too (`outRow`). Several rows, or one not finished, only go to a queue
        if (WIN && r.state === "complete" && !(isSel(s, r.id) && selCount() > 1)) {
          e.preventDefault();
          s.setSel([r.id]);
          outRow = r.id;
          void api.drag(r.id).catch(() => {}).finally(() => (outRow = null));
          return;
        }
        // a row outside the selection drags alone, like Explorer
        if (!isSel(useStore.getState(), r.id)) useStore.getState().setSel([r.id]);
        e.dataTransfer.setData(ROWS_DRAG, "1");
        e.dataTransfer.effectAllowed = "move";
      }}
      onContextMenu={(e) => {
        e.preventDefault();
        onMenu(e.clientX, e.clientY);
      }}
    >
      {cols.map((c, ci) => {
        // a stopped row has no time left: its reason takes that empty cell too (beside "Open in browser" the reason
        // was cut to one letter)
        const wide = !running && !(isDone(r) && st.tone === "done") && cols[cols.indexOf("speed") + 1] === "eta";
        if (c === "eta" && wide && cols[ci - 1] === "speed") return null;
        switch (c) {
          case "name":
            return (
              <span key={c} role="gridcell" className="nm">
                <span className={"ft " + ftClass(r.category)} aria-hidden="true">
                  <Icon n={ftIcon(r.category)} />
                </span>
                <b data-tip-overflow data-tip={r.name}>{r.name}</b>
                {r.dangerous && r.ext && <span className="ext danger">{r.ext}</span>}
              </span>
            );
          case "size":
            return (
              <span key={c} role="gridcell" className="num">
                {bytes(l?.total || r.size)}
              </span>
            );
          case "progress":
            return (
              <span key={c} role="gridcell" className="pc">
                <span className={"bar" + (p.tone ? " " + p.tone : "")}>
                  <i style={{ width: `${p.pct}%` }} />
                </span>
                <span className={"pct " + p.tone}>{p.label}</span>
              </span>
            );
          case "eta":
            return (
              <span key={c} role="gridcell" className="num">
                {running ? eta(t, l.total - l.done, l.speed) : "·"}
              </span>
            );
          case "added":
            return (
              <span key={c} role="gridcell" className="num">
                {added(t, i18n.language, r.created_at)}
              </span>
            );
          case "tried":
            return (
              <span key={c} role="gridcell" className="num">
                {r.tried_at ? added(t, i18n.language, r.tried_at) : "·"}
              </span>
            );
          case "queue":
            return (
              <span key={c} role="gridcell" className="dsc clip1" data-tip-overflow data-tip={qn || undefined}>
                {qn}
              </span>
            );
          case "desc":
            return (
              <span key={c} role="gridcell" className="dsc clip1" data-tip-overflow data-tip={r.description || undefined}>
                {r.description ?? ""}
              </span>
            );
        }
        return (
          <span key={c} role="gridcell" aria-colspan={wide ? 2 : undefined} style={wide ? { gridColumn: "span 2" } : undefined} className={running ? "num" : "st " + st.tone}>
            {running ? (
              speed(l.speed)
            ) : isDone(r) && st.tone === "done" ? (
              <span className="num">·</span>
            ) : (
              <>
                <span className="tx" data-tip-overflow data-tip={text}>
                  {text}
                </span>
                {showAct && (
                  <button type="button" className="fx act" tabIndex={-1} onClick={(e) => (e.stopPropagation(), void act(r, st.action, onWhy, st.why))}>
                    {t(`act.${st.action}`)}
                  </button>
                )}
              </>
            )}
          </span>
        );
      })}
    </div>
  );
}

function Banner({ text }: { text: string }) {
  return (
    <div className="banner" role="status">
      <Icon n="info" />
      <span data-tip-overflow data-tip={text}>{text}</span>
    </div>
  );
}

function UpdateBanner() {
  const { t, i18n } = useTranslation();
  const u = useStore((s) => s.tick?.update);
  if (!u) return null;
  const notes = i18n.language === "en" ? u.notes_en : u.notes_km;
  if (u.state === "failed")
    return (
      <div className="banner warn" role="status">
        <Icon n="warning" />
        <span data-tip-overflow data-tip={t("banner.updFailed")}>{t("banner.updFailed")}</span>
        <button type="button" className="fx act" onClick={() => void api.updateCheck()}>
          {t("banner.updRetry")}
        </button>
        <button type="button" className="fx act" onClick={() => void api.openLink("releases")}>
          {t("banner.updGithub")}
        </button>
      </div>
    );
  return (
    <div className={"banner" + (u.security ? " sec" : "")} role="status" data-tip={notes ?? ""}>
      <Icon n={u.security ? "shield-check" : "arrow-clockwise"} />
      <span data-tip-overflow data-tip={(u.state === "ready" ? t("banner.updReady", { v: u.version }) : t("banner.updAvail", { v: u.version })) + (u.security ? " · " + t("banner.updSecurity") : "")}>
        {u.state === "ready" ? t("banner.updReady", { v: u.version }) : t("banner.updAvail", { v: u.version })}
        {u.security ? " · " + t("banner.updSecurity") : ""}
      </span>
      {u.state === "ready" ? (
        <button type="button" className="fx act" onClick={() => void api.updateRestart()}>
          {t("banner.updNow")}
        </button>
      ) : (
        <button type="button" className="fx act" onClick={() => void api.updateCheck()}>
          {t("banner.updGet")}
        </button>
      )}
    </div>
  );
}

const PAGE_EXT = /^(html?|xhtml|shtml|php\d?|aspx?|jspx?|cgi)$/i;
const IMAGE_EXT = /^(jpe?g|png|gif|webp|avif|bmp|ico|svg|tiff?|heic)$/i;

function InfoDialog() {
  const { t, i18n } = useTranslation();
  const pending = useStore((s) => s.tick?.pending ?? NONE);
  const live = useStore((s) => s.live);
  const settings = useStore((s) => s.settings)!;
  const closed = useStore((s) => s.infoClosed);
  const popups = useStore((s) => s.tick?.popups);
  // a capture shown in its own download window is decided there
  const items = pending.filter((p) => !closed.includes(p.id) && !popups?.includes(p.id));
  const [checked, setChecked] = useState<Record<string, boolean>>({});
  const [filt, setFilt] = useState({ pages: false, images: false });
  const [name, setName] = useState("");
  const [cat, setCat] = useState("");
  const [armed, setArmed] = useState(false);
  const [queue, setQueue] = useState("main");
  const first = items[0];
  const key = items.map((i) => i.id).join(",");
  useEffect(() => {
    // C-03: the Start button takes Enter only after 400 ms (typing in the browser must not confirm it)
    setArmed(false);
    const tm = setTimeout(() => setArmed(true), 400);
    if (first) {
      setName(first.name);
      setCat(first.category);
    }
    return () => clearTimeout(tm);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [key]);
  if (!items.length) return null;
  const hide = (ids: string[]) => useStore.setState({ infoClosed: [...useStore.getState().infoClosed, ...ids] });
  const many = items.length > 1;
  // IDM "Hide HTML files / Hide images": a hidden file is not downloaded (it is cancelled with the unticked ones)
  const hidden = (it: Row) => (filt.pages && PAGE_EXT.test(it.ext ?? "")) || (filt.images && IMAGE_EXT.test(it.ext ?? ""));
  const shown = items.filter((it) => !hidden(it));
  const isOn = (it: Row) => !hidden(it) && (checked[it.id] ?? true);
  const tickAll = (on: boolean) => setChecked(Object.fromEntries(items.map((i) => [i.id, on])));
  const confirm = async (later: boolean) => {
    hide(items.map((i) => i.id));
    const ids: string[] = [];
    const failed: string[] = [];
    // each file on its own: one that fails (its folder gone) is said and shown again, the others still go (U2)
    for (const it of many ? items : [first]) {
      try {
        if (!many) ids.push(await api.infoConfirm(it.id, name, cat, later));
        else if (isOn(it)) ids.push(await api.infoConfirm(it.id, null, null, later));
        else await api.infoCancel(it.id);
      } catch (e) {
        failed.push(it.id);
        useStore.getState().say(e, it.name);
      }
    }
    if (failed.length) useStore.setState({ infoClosed: useStore.getState().infoClosed.filter((x) => !failed.includes(x)) });
    // IDM "Download later" with the queue selection panel: the files wait in the chosen queue
    if (later && ids.length) {
      await api.queuePut(ids, queue);
      await useStore.getState().refreshQueues();
    }
  };
  const cancel = async () => {
    hide(items.map((i) => i.id));
    for (const it of items) await api.infoCancel(it.id);
  };
  const started = items.some((i) => live[i.id]);
  // the footer size is what will be downloaded: the checked files; unknown sizes are said, never counted as 0
  const sizeOf = (it: Row) => live[it.id]?.total || it.size || 0;
  const picked = many ? items.filter(isOn) : [first];
  const known = picked.reduce((a, i) => a + sizeOf(i), 0);
  const unknown = picked.filter((i) => !sizeOf(i)).length;
  const c = settings.categories.find((x) => x.id === cat);
  const saveTo = c?.dir || settings.download_dir + (c?.sub ? "\\" + c.sub : "");
  return (
    <Modal label={many ? t("info.batch", { n: items.length }) : t("info.title")} onClose={() => void cancel()} wide={many}>
      <h2>{many ? t("info.batch", { n: items.length }) : t("info.title")}</h2>
      <div className="note">
        <Icon n="lightning" />
        <span>{started ? t("info.note") : t("info.notStarted")}</span>
      </div>
      {many ? (
        <>
        <div className="prow tight btools">
          <button type="button" className="fx btn btn-g" onClick={() => tickAll(true)}>
            {t("grab.all")}
          </button>
          <button type="button" className="fx btn btn-g" onClick={() => tickAll(false)}>
            {t("grab.none")}
          </button>
          <span className="sp" />
          {(["pages", "images"] as const).map((k) => (
            <button key={k} type="button" className="fx check" role="checkbox" aria-checked={filt[k]} onClick={() => setFilt({ ...filt, [k]: !filt[k] })}>
              <i>{filt[k] && <Icon n="check" />}</i>
              <span>{t(k === "pages" ? "info.hidePages" : "info.hideImages")}</span>
            </button>
          ))}
        </div>
        <div className="batch" role="group" aria-label={t("info.batch", { n: items.length })}>
          {shown.map((it) => (
            <button key={it.id} type="button" className="fx check" role="checkbox" aria-checked={isOn(it)} onClick={() => setChecked({ ...checked, [it.id]: !isOn(it) })}>
              <i>{isOn(it) && <Icon n="check" />}</i>
              <span className="clip1" data-tip-overflow data-tip={it.name}>
                {it.name}
              </span>
              <span className="num">{bytes(live[it.id]?.total || it.size)}</span>
            </button>
          ))}
        </div>
        </>
      ) : (
        <>
          <label className="fld">
            <span>{t("info.name")}</span>
            <span className="in">
              {/* a file that already finished keeps its name and folder: the backend ignores changes to them */}
              <input value={name} readOnly={isDone(first)} onChange={(e) => setName(e.target.value)} />
            </span>
          </label>
          <div className="two">
            <label className="fld">
              <span>{t("info.cat")}</span>
              <select className="fx sel" value={cat} disabled={isDone(first)} onChange={(e) => setCat(e.target.value)}>
                {settings.categories.map((x) => (
                  <option key={x.id} value={x.id}>
                    {catName(i18n.language, x)}
                  </option>
                ))}
              </select>
            </label>
            <div className="fld">
              <span>{t("info.save")}</span>
              <div className="url clip1" data-tip-overflow data-tip={saveTo}>
                {saveTo}
              </div>
            </div>
          </div>
          {c && (
            <div className="row-btns tight">
              <button type="button" className="fx btn btn-s" onClick={() => void rememberDir(c.id, false)}>
                <Icon n="folder-open" />
                {t("info.remember", { c: catName(i18n.language, c) })}
              </button>
              {c.dir && (
                <button type="button" className="fx btn btn-g" onClick={() => void rememberDir(c.id, true)}>
                  {t("info.forget")}
                </button>
              )}
            </div>
          )}
          <span className="lab">{t("info.url")}</span>
          <div className="url">{readable(first.url)}</div>
        </>
      )}
      <QueueSelect value={queue} onChange={setQueue} label={t("info.queue")} />
      <div className="mfoot">
        <span className="meta num">
          {many && t("info.picked", { n: picked.length }) + " · "}
          {known || !unknown ? bytes(known) : ""}
          {unknown > 0 && (known ? " + " : "") + t("info.unknownN", { n: unknown })}
        </span>
        <span className="sp" />
        <button type="button" className="fx btn btn-g" onClick={() => void cancel()}>
          {t("info.cancel")}
        </button>
        <button type="button" className="fx btn btn-s" onClick={() => void confirm(true)}>
          {t("info.later")}
        </button>
        <button type="button" className="fx btn btn-p fx-strong" aria-disabled={!armed} onClick={() => armed && void confirm(false)}>
          {t("info.start")}
        </button>
      </div>
    </Modal>
  );
}

function AddDialog() {
  const { t } = useTranslation();
  const [url, setUrl] = useState("");
  const [bad, setBad] = useState<string | false>(false);
  const [auth, setAuth] = useState(false);
  const { busy, submit } = useSubmission();
  const [user, setUser] = useState("");
  const [pass, setPass] = useState("");
  const close = () => useStore.getState().setAdding(false);
  // a link already on the clipboard is filled in; the WebView may refuse clipboard reads, then the field stays empty
  useEffect(() => {
    navigator.clipboard
      ?.readText()
      .then((s) => LINK.test(s.trim()) && setUrl((u) => u || s.trim()))
      .catch(() => {});
  }, []);
  const go = async () => {
    if (!LINK.test(url.trim())) return setBad(t("addDlg.bad"));
    await submit(async () => {
      if (auth && user.trim()) await api.loginSet(url.trim(), user.trim(), pass);
      await addLink(url);
    }, close, (e) => {
      const c = errText(e);
      setBad(c === "bad-url" ? t("addDlg.bad") : t(`errs.${c.split(":")[0].trim()}`, { defaultValue: c }));
    });
  };
  return (
    <Modal label={t("addDlg.title")} onClose={close}>
      <h2>{t("addDlg.title")}</h2>
      <label className="fld">
        <span>{t("addDlg.url")}</span>
        <span className="in">
          <input className="mono" value={url} readOnly={busy} aria-invalid={!!bad} onChange={(e) => (setUrl(e.target.value), setBad(false))} onKeyDown={(e) => e.key === "Enter" && !e.nativeEvent.isComposing && void go()} />
        </span>
      </label>
      <ErrLine msg={bad} />
      <button type="button" className="fx check" role="checkbox" aria-checked={auth} onClick={() => setAuth(!auth)}>
        <i>{auth && <Icon n="check" />}</i>
        <span>
          {t("addDlg.auth")}
          <small className="meta block">{t("addDlg.authS")}</small>
        </span>
      </button>
      {auth && (
        <div className="two">
          <label className="fld">
            <span>{t("px.user")}</span>
            <span className="in">
              <input value={user} autoComplete="off" onChange={(e) => setUser(e.target.value)} />
            </span>
          </label>
          <label className="fld">
            <span>{t("px.pass")}</span>
            <span className="in">
              <input type="password" value={pass} autoComplete="new-password" onChange={(e) => setPass(e.target.value)} onKeyDown={(e) => e.key === "Enter" && void go()} />
            </span>
          </label>
        </div>
      )}
      <div className="mfoot">
        <span className="sp" />
        <button type="button" className="fx btn btn-g" onClick={close}>
          {t("info.cancel")}
        </button>
        <button type="button" className="fx btn btn-p fx-strong" aria-disabled={busy} aria-busy={busy} onClick={() => void go()}>
          {t("addDlg.go")}
        </button>
      </div>
    </Modal>
  );
}

function WhyDialog({ k, onClose }: { k: string; onClose: () => void }) {
  const { t } = useTranslation();
  return (
    <Modal label={t("act.why")} onClose={onClose}>
      <h2>{t("act.why")}</h2>
      <p className="why">{t(`why.${k}`)}</p>
      <div className="mfoot">
        <span className="sp" />
        {k === "blocked" && (
          <button type="button" className="fx btn btn-s" onClick={() => void api.openLink("windows-security")}>
            Windows Security
          </button>
        )}
        <button type="button" className="fx btn btn-p fx-strong" onClick={onClose}>
          {t("d.close")}
        </button>
      </div>
    </Modal>
  );
}

/** Mazer toast tones: the card is washed from the left in the kind's colour, the badge is filled with it */
const toneOf = (k: string) =>
  k === "blocked" || k === "failed" || k === "error" || k === "missing" ? "err" : k === "unprotected" || k === "queue-needs-you" ? "warn" : k === "info" || k === "busy" || k === "refresh" || k === "video-link" || k === "browser-proxy" ? "info" : "ok";

function Toasts() {
  const { t } = useTranslation();
  const toasts = useStore((s) => s.toasts);
  const countdown = useStore((s) => !!s.tick?.countdown);
  const queues = useStore((s) => s.settings!.queues);
  // queue-done names the queue (the built-in ones come as ""); refresh names the file
  const sub = (x: { kind: string; id: string; name: string }) =>
    x.kind === "queue-done" ? qName(t, queues.find((q) => q.id === x.id)) : x.kind === "refresh" ? (findRow(x.id)?.name ?? "") : x.name;
  useEffect(() => {
    if (!toasts.length || countdown) return;
    const expire = () => {
      // Keep actions available while the pointer or keyboard is inside, or
      // a dialog is covering them (e.g. a video request during Download Info).
      if (document.querySelector(".scrim, .toasts:hover, .toasts:focus-within") || document.hidden) {
        tm = setTimeout(expire, 1000);
      } else useStore.getState().dismiss(toasts[0].n);
    };
    let tm = setTimeout(expire, 8000);
    return () => clearTimeout(tm);
  }, [toasts, countdown]);
  return (
    <div className="toasts" role="status" aria-live="polite">
      {/* the shutdown countdown is the first card of the toast stack: it floats over the list corner, never over the toolbar */}
      <Countdown />
      {!countdown && toasts.map((x) => (
        <div key={x.n} className={"toast " + x.kind} data-tone={toneOf(x.kind)}>
          <span className="badge">
            <Icon n={toneOf(x.kind) === "err" ? "warning-circle" : x.kind === "info" || x.kind === "busy" ? "info" : x.kind === "video-link" ? "file-video" : x.kind === "browser-proxy" ? "plugs-connected" : toneOf(x.kind) === "warn" ? "warning" : "check-circle"} />
          </span>
          <div className="tt">
            <b>
              {x.kind === "info"
                ? t(`toast.infoMsg.${x.name}`, { defaultValue: x.name })
                : x.kind === "queue-needs-you"
                  ? t("toast.queue-needs-you", { count: Number(x.name), q: qName(t, queues.find((q) => q.id === x.id)) })
                  : t(`toast.${x.kind}`, { defaultValue: x.kind })}
            </b>
            {x.kind !== "info" && x.kind !== "queue-needs-you" && (
              <span className="clip1" data-tip-overflow data-tip={sub(x)}>
                {sub(x)}
              </span>
            )}
          </div>
          {x.kind === "video-link" && (
            <>
              <button type="button" className="fx act" onClick={() => (useStore.getState().setDlg({ k: "video", url: x.name, auto: x.id.startsWith("auto"), priv: x.id.endsWith("private") }), useStore.getState().dismiss(x.n))}>
                {t("toast.chooseQuality")}
              </button>
              <button type="button" className="fx act" onClick={() => useStore.getState().dismiss(x.n)}>
                {t("toast.dismiss")}
              </button>
            </>
          )}
          {x.kind === "browser-proxy" && (
            <>
              <button
                type="button"
                className="fx act"
                onClick={() => {
                  const s = useStore.getState();
                  s.dismiss(x.n);
                  void api.browserProxyUse(x.id).then(
                    (settings) => (useStore.setState({ settings }), useStore.getState().notify("proxy-set", x.name)),
                    (e) => useStore.getState().say(e),
                  );
                }}
              >
                {t("toast.useIt")}
              </button>
              <button type="button" className="fx act" onClick={() => useStore.getState().dismiss(x.n)}>
                {t("toast.dismiss")}
              </button>
            </>
          )}
          {x.kind === "queue-needs-you" && (
            <button type="button" className="fx act" onClick={() => (useStore.getState().setNav("unfinished"), useStore.getState().dismiss(x.n))}>
              {t("toast.show")}
            </button>
          )}
          {x.kind === "missing" && x.id && (
            <button type="button" className="fx act" onClick={() => (void api.remove(x.id, false), useStore.getState().dismiss(x.n))}>
              {t("act.remove")}
            </button>
          )}
          {x.kind === "refresh" && (
            <button type="button" className="fx act" onClick={() => (useStore.getState().setDlg({ k: "refresh", id: x.id }), useStore.getState().dismiss(x.n))}>
              {t("toast.choose")}
            </button>
          )}
          {/* a finished video has no list row (no id): no Open buttons that would do nothing */}
          {x.kind === "complete" && x.id && !x.dangerous && (
            <button type="button" className="fx act" onClick={() => void openJob(x.id)}>
              {t("act.open")}
            </button>
          )}
          {(x.kind === "complete" || x.kind === "unprotected") && x.id && (
            <button type="button" className="fx act" onClick={() => void openJob(x.id, true)}>
              {t("act.openFolder")}
            </button>
          )}
          <button type="button" className="fx mini" aria-label={t("toast.close")} data-tip={t("toast.close")} onClick={() => useStore.getState().dismiss(x.n)}>
            <Icon n="x" />
          </button>
        </div>
      ))}
    </div>
  );
}
