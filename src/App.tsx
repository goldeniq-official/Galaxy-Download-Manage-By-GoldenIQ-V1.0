// SPDX-License-Identifier: RPL-1.5
// Main window (v2, design/mockups/v2/d.png): sidebar + toolbar + one dense list (TanStack Virtual) + status bar.
// Per-file controls live in the download window (Popup.tsx); double-click opens it. Download Info stays here as the
// fallback when every download window is busy, and for batches.
// All text is rendered as React text nodes (X-01); actions call commands with job ids only (X-02).
import { useEffect, useMemo, useRef, useState, type DragEvent, type KeyboardEvent as RKE, type MouseEvent as RME } from "react";
import { useTranslation } from "react-i18next";
import type { TFunction } from "i18next";
import { useVirtualizer } from "@tanstack/react-virtual";
import { api, droppedLinks, errText, fileName, type Live, type QueueView, type Row } from "./api";
import { useStore, type Nav } from "./store";
import { bytes, eta, isActive, isDone, speed, view, type Action, type View } from "./status";
import { catIcon, ErrLine, ftClass, ftIcon, Icon, Menu, Modal, TitleBar, type MenuGroup, type MenuItem } from "./ui";
import { Onboarding, SettingsView, useBrowsers } from "./Settings";
import { Countdown, G7Dialogs, qName, QueueSelect, rememberDir } from "./Dialogs";
import { SmartFolders } from "./SmartFolders";
import i18n from "./i18n";

const NONE: Row[] = []; // a stable empty list: a new [] in a selector re-renders forever (React #185)
const LINK = /^https?:\/\/\S+$/i;

/** a smart folder's name; `general` is always "Other" (files no smart folder takes) */
export const catName = (lang: string, c: { id?: string; name_km: string; name_en: string }) => (c.id === "general" ? i18n.t("sf.other", { lng: lang }) : lang === "en" ? c.name_en : c.name_km);
/** a video page (not a file): it goes to "Add video" (quality list) instead of being downloaded as an HTML page */
const videoPage = (u: string) => /^https?:\/\/((www|m|music)\.)?(youtube\.com\/(watch|shorts\/|live\/)|youtu\.be\/)/i.test(u.trim());
/** a link typed, pasted or added: video pages open the quality list, everything else is a download */
export function addLink(u: string) {
  if (videoPage(u)) return void useStore.getState().setDlg({ k: "video", url: u.trim() });
  return api.addUrl(u.trim()).then((id) => {
    // the same unfinished link is already in the list: no new job and no Info dialog, its own window shows
    if (useStore.getState().jobs.some((j) => j.id === id)) useStore.setState({ sel: new Set([id]), cur: id, reveal: id });
    return id;
  });
}
/** Open / Open folder; a file moved or deleted outside GDM says so and offers Remove from list */
export const openJob = (id: string, folder = false) =>
  (folder ? api.folder(id) : api.open(id)).then(
    () => true,
    (e) => {
      const s = useStore.getState();
      if (errText(e) === "missing") s.notify("missing", s.jobs.find((j) => j.id === id)?.name ?? "", id);
      else s.notify("error", errText(e));
      return false;
    },
  );
/** a dialog is open: window-wide shortcuts (Ctrl+N, Ctrl+F, paste a link) must not act behind it */
const dialogOpen = () => !!document.querySelector(".scrim");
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
      <TitleBar />
      {settings.onboarded ? <Shell /> : <Onboarding />}
    </>
  );
}

function Shell() {
  const { t, i18n } = useTranslation();
  const { nav, setNav, settings, jobs, queues } = useStore();
  const setOpen = useStore((s) => s.settingsOpen);
  const [why, setWhy] = useState<string | null>(null);
  const [menu, setMenu] = useState<{ x: number; y: number; label: string; groups: MenuGroup[] } | null>(null);
  const adding = useStore((s) => s.adding);
  const lang = i18n.language;
  const counts = useMemo(() => {
    const c: Record<string, number> = { all: jobs.length, unfinished: 0, done: 0 };
    for (const j of jobs) {
      if (isDone(j)) c.done++;
      else c.unfinished++;
      c["cat:" + j.category] = (c["cat:" + j.category] ?? 0) + 1;
    }
    return c;
  }, [jobs]);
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
  const qMenu = (q: QueueView, x: number, y: number) =>
    setMenu({
      x,
      y,
      label: qName(t, q.def),
      groups: [{ items: [q.state.active ? { label: t("q.stop"), onClick: () => void api.queueStop(q.def.id).then(after) } : { label: t("q.start"), onClick: () => void api.queueStart(q.def.id).then(after) }] }],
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
                <NavBtn ic={q.def.sync ? "arrow-clockwise" : "queue"} label={qName(t, q.def)} n={q.jobs.length} sel={nav === `q:${q.def.id}`} onClick={() => setNav(`q:${q.def.id}`)} onMenu={(x, y) => qMenu(q, x, y)} />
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

function NavBtn({ ic, label, n, sel, sub, onClick, onMenu }: { ic: string; label: string; n?: number; sel: boolean; sub?: boolean; onClick: () => void; onMenu?: (x: number, y: number) => void }) {
  // labels are visible from 760 px (sidebar 196 px); below that the icon button needs its name
  const showLabel = useWide() >= 760;
  return (
    <button
      type="button"
      className={"fx nav" + (sub ? " sub" : "") + (sel ? " is-selected" : "")}
      aria-current={sel ? "page" : undefined}
      aria-label={showLabel ? undefined : label}
      data-tip={label}
      data-tip-overflow={showLabel || undefined}
      data-tip-side="right"
      onClick={onClick}
      onContextMenu={onMenu && ((e) => (e.preventDefault(), onMenu(e.clientX, e.clientY)))}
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

export type Col = "name" | "size" | "progress" | "speed" | "eta" | "added";
const COLS: Col[] = ["name", "size", "progress", "speed", "eta", "added"];
const GRID = "minmax(0,1fr) 84px 170px 210px 76px 108px";
const GRID_NARROW = "minmax(0,1fr) 150px";
// ponytail: the sort rides in settings.columns as one "sort:<col>:<asc|desc>" entry (no separate settings field)
function sortModel(list: string[]) {
  const s = list.find((c) => c.startsWith("sort:"))?.split(":") ?? [];
  const by = s[1] === "status" ? "progress" : s[1];
  return { sortBy: (COLS as string[]).includes(by) ? (by as Col) : null, desc: s[2] === "desc" };
}

function filterRows(jobs: Row[], nav: Nav, queues: QueueView[]) {
  if (nav.startsWith("q:")) {
    // a queue shows its files in queue order (IDM "Files in the queue")
    const by = new Map(jobs.map((j) => [j.id, j]));
    return (queues.find((q) => q.def.id === nav.slice(2))?.jobs ?? []).flatMap((id) => by.get(id) ?? []);
  }
  if (nav === "done") return jobs.filter(isDone);
  if (nav === "unfinished") return jobs.filter((j) => !isDone(j));
  if (nav.startsWith("cat:")) return jobs.filter((j) => j.category === nav.slice(4));
  return jobs;
}

export async function act(r: Row, a: Action | undefined, onWhy: (k: string) => void, why?: string) {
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
  return d.toLocaleDateString(loc, { day: "numeric", month: "short" });
}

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
  const { jobs, nav, q, setQ, sel, cur, setSel, live, tick, settings, queues } = useStore();
  const { sortBy, desc } = sortModel(settings!.columns);
  const rows = useMemo(() => {
    const r = filterRows(jobs, nav, queues);
    if (!sortBy || nav.startsWith("q:")) return r; // a queue keeps its own order
    const left = (j: Row) => (live[j.id] ? (live[j.id].total - live[j.id].done) / (live[j.id].speed || 1) : Infinity);
    const key = (j: Row): number | string =>
      sortBy === "name" ? j.name.toLowerCase() : sortBy === "size" ? (j.size ?? -1) : sortBy === "progress" ? (isDone(j) ? 101 : j.size ? j.done / j.size : 0) : sortBy === "added" ? j.created_at : sortBy === "speed" ? (live[j.id]?.speed ?? 0) : left(j);
    return [...r].sort((a, b) => {
      const x = key(a), y = key(b);
      return (x < y ? -1 : x > y ? 1 : 0) * (desc ? -1 : 1);
    });
    // live speed changes every tick: sorting by speed/eta re-sorts then, by design
  }, [jobs, nav, queues, sortBy, desc, live]);
  const [menu, setMenu] = useState<{ x: number; y: number; label: string; groups: MenuGroup[] } | null>(null);
  const w = useWide();
  // toolbar words need ~860 px beside the 196 px sidebar; below that the buttons are icons with their name as a tooltip
  const words = w >= 1100;
  const narrow = w < 760;
  const grid = narrow ? GRID_NARROW : GRID;
  const cols: Col[] = narrow ? ["name", "progress"] : COLS;
  const sortClick = (c: Col) => {
    const next: [Col, boolean] | null = sortBy !== c ? [c, false] : !desc ? [c, true] : null;
    void useStore.getState().saveSettings({ columns: next ? [`sort:${next[0]}:${next[1] ? "desc" : "asc"}`] : [] });
  };
  const scroller = useRef<HTMLDivElement>(null);
  const v = useVirtualizer({ count: rows.length, getScrollElement: () => scroller.current, estimateSize: () => ROW_H, overscan: 8 });
  const curIdx = rows.findIndex((r) => r.id === cur);
  // a job shown from the tray or a download window (tick nav "job:<id>") scrolls into view once
  const reveal = useStore((s) => s.reveal);
  useEffect(() => {
    if (!reveal) return;
    const i = rows.findIndex((r) => r.id === reveal);
    if (i >= 0) v.scrollToIndex(i, { align: "center" });
    useStore.setState({ reveal: null });
  }, [reveal, rows, v]);
  const picked = rows.filter((r) => sel.has(r.id));
  const total = Object.values(live).reduce((a, l) => a + l.speed, 0);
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
  // every completed download, not only those matching the search box (the list in the store is the searched one)
  const removeDone = async () => {
    for (const j of (await api.snapshot(null)).jobs.filter(isDone)) await api.remove(j.id, false).catch(() => {});
  };
  const resume = (list: Row[]) => (list.length ? list.filter((r) => !isActive(r) && !isDone(r)).forEach((r) => void api.start(r.id)) : void api.resumeAll());
  const pause = (list: Row[]) => (list.length ? list.filter(isActive).forEach((r) => void api.pause(r.id)) : void api.pauseAll());
  const del = (list: Row[], file: boolean) => list.forEach((r) => void api.remove(r.id, file && isDone(r)));
  // one queue for the toolbar: the one on screen, else the main queue
  const qid = nav.startsWith("q:") ? nav.slice(2) : "main";
  const qRun = !!queues.find((x) => x.def.id === qid)?.state.active;
  // IDM context menu; items that do not apply are left out, not greyed. Several rows selected: the menu acts on all.
  const rowMenu = (r: Row, x: number, y: number) => {
    const list = sel.has(r.id) && sel.size > 1 ? rows.filter((j) => sel.has(j.id)) : [r];
    const one = list.length === 1;
    const s = useStore.getState();
    const items = (a: (MenuItem | false)[]) => a.filter((i): i is MenuItem => !!i);
    const more = items([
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
      ...settings!.queues.filter((x) => list.some((j) => j.queue !== x.id)).map((x) => ({ label: t("rm.addTo", { q: qName(t, x) }), onClick: () => void api.queuePut(list.map((j) => j.id), x.id).then(after) })),
      list.some((j) => j.queue) && { label: t("q.removeFrom"), onClick: () => void api.queuePut(list.map((j) => j.id), null).then(after) },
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
            one && (isDone(r) || r.done > 0) && { label: t("act.openFolder"), onClick: () => void openJob(r.id, true) },
            one && { label: t("rm.copy"), onClick: () => void navigator.clipboard?.writeText(r.url).catch(() => {}) },
          ]),
        },
        {
          items: items([
            list.some((j) => !isActive(j) && !isDone(j)) && { label: t("act.resume"), onClick: () => resume(list) },
            list.some(isActive) && { label: t("act.pause"), onClick: () => pause(list) },
          ]),
        },
        {
          items: items([
            { label: t("rm.delete"), onClick: () => del(list, false) },
            list.some(isDone) && { label: t("rm.deleteFile"), onClick: () => del(list, true) },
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
            { label: t("act.removeDone"), onClick: () => void removeDone() },
          ],
        },
      ],
    });
  };
  const searchRef = useRef<HTMLInputElement>(null);

  const click = (e: RME, r: Row, i: number) => {
    const s = useStore.getState();
    if (e.shiftKey && s.cur) {
      const a = rows.findIndex((x) => x.id === s.cur);
      const [lo, hi] = a < 0 ? [i, i] : [Math.min(a, i), Math.max(a, i)];
      s.setSel(rows.slice(lo, hi + 1).map((x) => x.id), s.cur);
    } else if (e.ctrlKey || e.metaKey) {
      const n = new Set(s.sel);
      if (n.has(r.id)) n.delete(r.id);
      else n.add(r.id);
      s.setSel([...n], r.id);
    } else s.setSel([r.id]);
  };
  const onKey = (e: RKE) => {
    if (!rows.length || (e.target as HTMLElement).closest(".cols")) return;
    const go = (i: number) => {
      const k = Math.max(0, Math.min(rows.length - 1, i));
      setSel([rows[k].id]);
      v.scrollToIndex(k);
      requestAnimationFrame(() => document.getElementById("row-" + rows[k].id)?.focus());
    };
    // the row with keyboard focus leads (Tab lands on a row before anything is selected)
    const at = rows.findIndex((x) => document.activeElement?.id === "row-" + x.id);
    const base = at >= 0 ? at : curIdx;
    const r = base >= 0 ? rows[base] : null;
    if (e.key === "ArrowDown") go(base + 1);
    else if (e.key === "ArrowUp") go(base - 1);
    else if (e.key === "Home") go(0);
    else if (e.key === "End") go(rows.length - 1);
    else if (e.key === "Delete" && picked.length) del(picked, e.shiftKey);
    else if (!r) return;
    else if (e.key === "Enter") openRow(r, onWhy);
    else if (e.key === " ") void (isActive(r) ? api.pause(r.id) : api.start(r.id));
    else if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
      const b = document.getElementById("row-" + r.id)!.getBoundingClientRect();
      rowMenu(r, b.left + 40, b.bottom);
    } else return;
    e.preventDefault();
  };
  // Ctrl+A in the window selects every row on screen (not while typing or behind a dialog)
  const rowsRef = useRef(rows);
  rowsRef.current = rows;
  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      if (!e.ctrlKey || dialogOpen()) return;
      const key = e.key.toLowerCase();
      if (key === "f") {
        e.preventDefault();
        searchRef.current?.focus();
      } else if (key === "a" && !typing()) {
        e.preventDefault();
        const ids = rowsRef.current.map((r) => r.id);
        useStore.getState().setSel(ids, useStore.getState().cur ?? ids[0] ?? null);
      }
    };
    const paste = (e: ClipboardEvent) => {
      if (dialogOpen() || typing()) return;
      const s = e.clipboardData?.getData("text/plain")?.trim() ?? "";
      if (LINK.test(s)) void addLink(s);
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
    // a dropped video page opens Add video (the first one; one dialog at a time), every other link is a download
    let video = false;
    for (const u of droppedLinks(e.dataTransfer.getData("text/uri-list"), e.dataTransfer.getData("text/plain"))) {
      if (videoPage(u)) {
        if (!video) void addLink(u);
        video = true;
      } else await addLink(u)?.catch((e) => useStore.getState().notify("error", `${fileName(u)} · ${errText(e)}`));
    }
  };
  const upd = tick?.update;
  const banner = tick?.banner;
  const browsers = useBrowsers();
  const noExt = settings!.catch_enabled && browsers.length > 0 && !browsers.some((b) => b.connected);
  return (
    <main className="main" onDragOver={(e) => e.preventDefault()} onDrop={(e) => void onDrop(e)}>
      <div className="col">
        <div className="top">
          <button type="button" className="fx btn btn-p fx-strong" onClick={() => useStore.getState().setAdding(true)}>
            <Icon n="plus" />
            {t("tb.add")}
          </button>
          <ToolBtn ic="play" label={t("tb.resume")} words={words} onClick={() => resume(picked)} />
          <ToolBtn ic="pause" label={t("tb.pause")} words={words} onClick={() => pause(picked)} />
          <ToolBtn ic="trash" label={t("tb.delete")} words={words} disabled={!picked.length} onClick={() => del(picked, false)} />
          <span className="tsep" aria-hidden="true" />
          <ToolBtn ic="queue" label={qRun ? t("q.stop") : t("q.start")} words={words} onClick={() => void (qRun ? api.queueStop(qid) : api.queueStart(qid)).then(after)} />
          <ToolBtn ic="globe" label={t("tb.grab")} words={words} onClick={() => useStore.getState().setDlg({ k: "grab" })} />
          <ToolBtn ic="dots-three" label={t("tasks.menu")} words={false} menu onClick={(e) => tasks(e.currentTarget)} />
          <label className="search">
            <Icon n="magnifying-glass" />
            <input ref={searchRef} type="search" value={q} placeholder={t("search")} aria-label={t("search")} onChange={(e) => setQ(e.target.value)} />
          </label>
        </div>
        <div className="list" ref={scroller} role="grid" aria-label={title} aria-multiselectable="true" aria-rowcount={rows.length + 1} onKeyDown={onKey}>
          <div className="cols" role="row" aria-rowindex={1} style={{ gridTemplateColumns: grid }}>
            {cols.map((c) => (
              <span key={c} role="columnheader" aria-sort={sortBy === c ? (desc ? "descending" : "ascending") : undefined}>
                <button type="button" className="fx colh" data-tip={t("cols.hint")} onClick={() => sortClick(c)}>
                  {t(`cols.${c}`)}
                  {sortBy === c && <Icon n="caret-down" />}
                </button>
              </span>
            ))}
          </div>
          {rows.length === 0 && (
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
          <div style={{ height: v.getTotalSize(), position: "relative" }}>
            {v.getVirtualItems().map((it) => {
              const r = rows[it.index];
              return (
                <div key={r.id} style={{ position: "absolute", top: 0, left: 0, right: 0, transform: `translateY(${it.start}px)` }}>
                  <RowView
                    r={r}
                    idx={it.index}
                    sel={sel.has(r.id)}
                    focusable={r.id === cur || (curIdx < 0 && it.index === 0)}
                    onWhy={onWhy}
                    narrow={narrow}
                    grid={grid}
                    onClick={(e) => click(e, r, it.index)}
                    onMenu={(x, y) => {
                      if (!sel.has(r.id)) setSel([r.id]);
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
            {t("foot.total")} <b className="num">{speed(total)}</b>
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
              <Banner text={banner.startsWith("restored:") ? t("banner.restored", { name: banner.slice(9) }) : banner === "readonly" ? t("banner.readonly") : t("banner.pipe")} />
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
            {t("foot.items", { n: rows.length })}
            {!banner && !noExt && !(upd && ["ready", "available", "failed"].includes(upd.state)) && " · " + t("foot.hint")}
          </span>
        </footer>
      </div>
      {menu && <Menu {...menu} onClose={() => setMenu(null)} />}
    </main>
  );
}

function ToolBtn({ ic, label, words, menu, disabled, onClick }: { ic: string; label: string; words: boolean; menu?: boolean; disabled?: boolean; onClick: (e: RME<HTMLButtonElement>) => void }) {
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
    >
      <Icon n={ic} />
      {words && <span>{label}</span>}
    </button>
  );
}

function RowView({ r, idx, sel, focusable, onWhy, narrow, grid, onClick, onMenu }: { r: Row; idx: number; sel: boolean; focusable: boolean; onWhy: (k: string) => void; narrow: boolean; grid: string; onClick: (e: RME) => void; onMenu: (x: number, y: number) => void }) {
  const { t, i18n } = useTranslation();
  const l = useStore((s) => s.live[r.id]);
  const st = view(r, l);
  const p = progress(t, r, st, l);
  const text = t(`st.${st.key}`, st.vars ?? {});
  const running = !!l && r.state === "downloading";
  const showAct = st.action && st.key !== "paused" && !["pause", "resume", "open", "openFolder"].includes(st.action);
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
      onDoubleClick={() => openRow(r, onWhy)}
      onContextMenu={(e) => {
        e.preventDefault();
        onMenu(e.clientX, e.clientY);
      }}
    >
      <span role="gridcell" className="nm">
        <span className={"ft " + ftClass(r.category)} aria-hidden="true">
          <Icon n={ftIcon(r.category)} />
        </span>
        <b data-tip-overflow data-tip={r.name}>{r.name}</b>
        {r.dangerous && r.ext && <span className="ext danger">{r.ext}</span>}
      </span>
      {!narrow && (
        <span role="gridcell" className="num">
          {bytes(l?.total || r.size)}
        </span>
      )}
      <span role="gridcell" className="pc">
        <span className={"bar" + (p.tone ? " " + p.tone : "")}>
          <i style={{ width: `${p.pct}%` }} />
        </span>
        <span className={"pct " + p.tone}>{p.label}</span>
      </span>
      {!narrow && (
        <>
          <span role="gridcell" className={running ? "num" : "st " + st.tone}>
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
          <span role="gridcell" className="num">
            {running ? eta(t, l.total - l.done, l.speed) : "·"}
          </span>
          <span role="gridcell" className="num">
            {added(t, i18n.language, r.created_at)}
          </span>
        </>
      )}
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
  const isOn = (id: string) => checked[id] ?? true;
  const confirm = async (later: boolean) => {
    hide(items.map((i) => i.id));
    const ids: string[] = [];
    if (!many) ids.push(await api.infoConfirm(first.id, name, cat, later));
    else
      for (const it of items) {
        if (isOn(it.id)) ids.push(await api.infoConfirm(it.id, null, null, later));
        else await api.infoCancel(it.id);
      }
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
  const picked = many ? items.filter((i) => isOn(i.id)) : [first];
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
        <div className="batch" role="group" aria-label={t("info.batch", { n: items.length })}>
          {items.map((it) => (
            <button key={it.id} type="button" className="fx check" role="checkbox" aria-checked={isOn(it.id)} onClick={() => setChecked({ ...checked, [it.id]: !isOn(it.id) })}>
              <i>{isOn(it.id) && <Icon n="check" />}</i>
              <span className="clip1" data-tip-overflow data-tip={it.name}>
                {it.name}
              </span>
              <span className="num">{bytes(live[it.id]?.total || it.size)}</span>
            </button>
          ))}
        </div>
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
  const [bad, setBad] = useState(false);
  const close = () => useStore.getState().setAdding(false);
  // a link already on the clipboard is filled in; the WebView may refuse clipboard reads, then the field stays empty
  useEffect(() => {
    navigator.clipboard
      ?.readText()
      .then((s) => LINK.test(s.trim()) && setUrl((u) => u || s.trim()))
      .catch(() => {});
  }, []);
  const go = async () => {
    if (!LINK.test(url.trim())) return setBad(true);
    try {
      await addLink(url);
      close();
    } catch {
      setBad(true);
    }
  };
  return (
    <Modal label={t("addDlg.title")} onClose={close}>
      <h2>{t("addDlg.title")}</h2>
      <label className="fld">
        <span>{t("addDlg.url")}</span>
        <span className="in">
          <input className="mono" value={url} aria-invalid={bad} onChange={(e) => (setUrl(e.target.value), setBad(false))} onKeyDown={(e) => e.key === "Enter" && void go()} />
        </span>
      </label>
      <ErrLine msg={bad && t("addDlg.bad")} />
      <div className="mfoot">
        <span className="sp" />
        <button type="button" className="fx btn btn-g" onClick={close}>
          {t("info.cancel")}
        </button>
        <button type="button" className="fx btn btn-p fx-strong" onClick={() => void go()}>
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
  k === "blocked" || k === "failed" || k === "error" || k === "missing" ? "err" : k === "unprotected" || k === "queue-needs-you" ? "warn" : k === "info" || k === "busy" || k === "refresh" || k === "video-link" ? "info" : "ok";

function Toasts() {
  const { t } = useTranslation();
  const toasts = useStore((s) => s.toasts);
  const jobs = useStore((s) => s.jobs);
  const queues = useStore((s) => s.settings!.queues);
  // queue-done names the queue (the built-in ones come as ""); refresh names the file
  const sub = (x: { kind: string; id: string; name: string }) =>
    x.kind === "queue-done" ? qName(t, queues.find((q) => q.id === x.id)) : x.kind === "refresh" ? (jobs.find((j) => j.id === x.id)?.name ?? "") : x.name;
  useEffect(() => {
    if (!toasts.length) return;
    const tm = setTimeout(() => useStore.getState().dismiss(toasts[0].n), 8000);
    return () => clearTimeout(tm);
  }, [toasts]);
  return (
    <div className="toasts" role="status" aria-live="polite">
      {/* the shutdown countdown is the first card of the toast stack: it floats over the list corner, never over the toolbar */}
      <Countdown />
      {toasts.map((x) => (
        <div key={x.n} className={"toast " + x.kind} data-tone={toneOf(x.kind)}>
          <span className="badge">
            <Icon n={toneOf(x.kind) === "err" ? "warning-circle" : x.kind === "info" || x.kind === "busy" ? "info" : x.kind === "video-link" ? "file-video" : toneOf(x.kind) === "warn" ? "warning" : "check-circle"} />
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
              <button type="button" className="fx act" onClick={() => (useStore.getState().setDlg({ k: "video", url: x.name }), useStore.getState().dismiss(x.n))}>
                {t("toast.chooseQuality")}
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
          <button type="button" className="fx mini" aria-label={t("toast.close")} onClick={() => useStore.getState().dismiss(x.n)}>
            <Icon n="x" />
          </button>
        </div>
      ))}
    </div>
  );
}
