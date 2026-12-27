// SPDX-License-Identifier: RPL-1.5
// The small download window (docs/v2/contract.md §1, design/mockups/v2 a/b/c): one window per download, three views.
// A = a browser capture waits for Download / Later / Cancel; B = progress; C = complete. The window learns its job
// from every tick (the slot can be reused for another job; dl-0 is kept hidden between jobs and gets no event when shown).
import { useEffect, useImperativeHandle, useLayoutEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { useTranslation } from "react-i18next";
import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
import { api, errText, inTauri, type Detail, type Row } from "./api";
import { errSay, useRow, useStore } from "./store";
import { bytes, dur, eta, host, isActive, isDone, scheme, speed, view } from "./status";
import { catIcon, catTone, ftClass, ftIcon, Icon, Menu, Tabs, TitleBar, type MenuGroup } from "./ui";
import { catName, readable } from "./App";
import { QueueSelect } from "./Dialogs";
import { catPath, moveTo } from "./SmartFolders";

type Ask = { text: string; yes: string; go: () => void } | null;

/** one window size for capture, progress and complete, in both languages (owner 2026-12-14: the window changed
 *  size A 520x375 -> B 460x313 -> C 460x290 and looked like a different window). The buttons sit on the bottom
 *  edge; only the user's own "More" makes it taller (as IDM's "Show details"). Same numbers as popup.rs W/H. */
export const POP_W = 520;
export const POP_H = 388;

/** the window keeps POP_W x POP_H unless its content needs more (More open, a long error): then it grows to fit,
 *  never past the screen (the content scrolls instead). The content is measured without the pinned footer's
 *  free space, so closing More shrinks it back. Measured after every render and after each resize. */
/** IDM "Preview" of a zip before it downloads: its file names, asked for when the user presses the button */
function ZipPreview({ id }: { id: string }) {
  const { t } = useTranslation();
  const [list, setList] = useState<{ name: string; size: number }[] | null>(null);
  const [err, setErr] = useState("");
  const [busy, setBusy] = useState(false);
  const go = () => {
    setBusy(true);
    setErr("");
    api
      .zipList(id)
      .then(setList, (e) => {
        const c = errText(e);
        setErr(t(`pop.zipE.${c}`, { defaultValue: t("pop.zipE.other") }));
      })
      .finally(() => setBusy(false));
  };
  if (!list)
    return (
      <div className="prow">
        <button type="button" className="fx btn btn-s sm" disabled={busy} onClick={go}>
          <Icon n="file-zip" />
          {t("pop.zipPreview")}
        </button>
        <span className="sp err-t clip1" role="alert" data-tip-overflow data-tip={err || undefined}>
          {err}
        </span>
      </div>
    );
  return (
    <div className="fld">
      <span>{t("pop.zipFiles", { n: list.length })}</span>
      <ul className="grab-list zipl">
        {list.map((f, i) => (
          <li key={i} className="prow">
            <span className="grow clip1 mono" data-tip-overflow data-tip={f.name}>
              {f.name}
            </span>
            <span className="num">{bytes(f.size)}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}

function useFit(k: string) {
  useLayoutEffect(() => {
    let requested = "";
    const fit = () => {
      const pad = document.querySelector<HTMLElement>(".ppad");
      const acts = pad?.querySelector<HTMLElement>(":scope > .pacts");
      const before = acts?.previousElementSibling;
      if (!pad || !acts || !before || !k) return;
      const top = pad.getBoundingClientRect().top - pad.scrollTop;
      const css = getComputedStyle(pad);
      const need = before.getBoundingClientRect().bottom - top + 16 + acts.offsetHeight + parseFloat(css.paddingBottom);
      const w = Math.min(POP_W, screen.availWidth);
      const h = Math.min(Math.max(POP_H, Math.ceil(pad.offsetTop + need)), screen.availHeight);
      // Native fitting can take a few pixels off for the window frame. Do
      // not fight it or issue another resize for every progress tick.
      const size = `${w}x${h}`;
      if (requested === size) return;
      requested = size;
      document.documentElement.dataset.fit = size;
      if (inTauri && (w !== window.innerWidth || Math.abs(h - window.innerHeight) > 1)) {
        void getCurrentWindow().setSize(new LogicalSize(w, h)).catch(() => { requested = ""; });
      }
    };
    fit();
    window.addEventListener("resize", fit);
    // a view's own state (More, the smart folder's explanation line) changes the height without re-rendering Popup
    const pad = document.querySelector(".ppad");
    const mo = new MutationObserver(fit);
    const ro = new ResizeObserver(fit); // the Khmer font arriving late makes lines taller
    if (pad) {
      mo.observe(pad, { childList: true, subtree: true, characterData: true });
      for (const el of pad.children) ro.observe(el);
    }
    return () => {
      window.removeEventListener("resize", fit);
      mo.disconnect();
      ro.disconnect();
    };
  }, [k]);
}

export default function Popup() {
  const { t } = useTranslation();
  const [id, setId] = useState<string | null | undefined>(undefined);
  const job = useStore((s) => s.tick?.job);
  useEffect(() => {
    if (job === undefined) return;
    api.bindJob(job);
    setId(job);
  }, [job]);
  const ticked = useStore((s) => !!s.tick);
  const row = useRow(id);
  const pending = useStore((s) => !!id && !!s.tick?.pending.some((p) => p.id === id));
  const pct = useStore((s) => {
    const l = id ? s.live[id] : undefined;
    return l && l.total ? Math.floor((l.done / l.total) * 100) : null;
  });
  // no job yet (dl-0 shown for a new one before its next tick): blank, never "gone" with a Close that frees it
  const k = !id || !ticked || row === undefined ? "" : !row ? "gone" : pending ? "a" : isDone(row) ? "c" : "b";
  const cancel = useRef<() => void>(null);
  const viewKey = k + ":" + id;
  useFit(viewKey);
  if (!k) return <div id="pop" className="pop" />;
  const close = () => void api.popupClose();
  const title = k === "a" ? t("pop.titleA") : k === "c" ? t("pop.titleC") : k === "b" ? (pct != null ? `${pct}% · ` : "") + row!.name : t("app");
  document.title = title;
  return (
    <div id="pop" className="pop">
      <TitleBar title={title} min max={false} onClose={k === "a" ? () => cancel.current?.() : close} />
      <div className="ppad" key={viewKey}>
        {k === "a" ? <ViewA r={row!} onId={setId} cancelRef={cancel} /> : k === "b" ? <ViewB r={row!} /> : k === "c" ? <ViewC r={row!} /> : <Gone />}
      </div>
    </div>
  );
}

/** Enter and Esc for the whole window; Enter on a focused button is the button's own */
function useKeys(enter: () => void, esc: () => void) {
  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.repeat || document.querySelector(".menu")) return;
      if (e.key === "Escape") esc();
      else if (e.key === "Enter" && (e.target as HTMLElement).tagName !== "BUTTON" && (e.target as HTMLElement).tagName !== "SELECT") enter();
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", k);
    return () => window.removeEventListener("keydown", k);
  });
}

/** `drag` (complete view): press on the file and move 4 px to drag it out, like IDM's complete dialog; a click stays a click */
function Head({ r, meta, drag }: { r: Row; meta: string; drag?: () => void }) {
  const { t } = useTranslation();
  const down = (e: { button: number; clientX: number; clientY: number }) => {
    if (!drag || e.button !== 0) return;
    const [x, y] = [e.clientX, e.clientY];
    const move = (m: PointerEvent) => {
      if (Math.abs(m.clientX - x) + Math.abs(m.clientY - y) < 4) return;
      stop();
      drag();
    };
    const stop = () => {
      removeEventListener("pointermove", move);
      removeEventListener("pointerup", stop);
    };
    addEventListener("pointermove", move);
    addEventListener("pointerup", stop);
  };
  return (
    <div className={drag ? "prow pdrag" : "prow"} onPointerDown={down} data-tip={drag ? t("pop.drag") : undefined} data-tip-side="bottom">
      <div className={"ptile ft " + ftClass(r.category)} aria-hidden="true">
        <Icon n={ftIcon(r.category)} />
      </div>
      <div className="pcol">
        <div className="pname clip1" data-tip-overflow data-tip={r.name}>
          {r.name}
        </div>
        <div className="meta clip1" data-tip-overflow data-tip={meta}>
          {meta}
        </div>
      </div>
    </div>
  );
}

function More({ label, children }: { label: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="fx pmore" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon n={open ? "caret-down" : "caret-right"} />
        <span className="clip1" data-tip-overflow data-tip={label}>
          {label}
        </span>
      </button>
      {open && <div className="pmore-body">{children}</div>}
    </>
  );
}

function Check({ on, label, onChange }: { on: boolean; label: string; onChange: () => void }) {
  return (
    <button type="button" className="fx check pchk" role="checkbox" aria-checked={on} onClick={onChange}>
      <i>{on && <Icon n="check" />}</i>
      <span>{label}</span>
    </button>
  );
}

/** a hard-to-undo action asks on the same line instead of a dialog over a small window */
function Acts({ ask, setAsk, children }: { ask: Ask; setAsk: (a: Ask) => void; children: ReactNode }) {
  const { t } = useTranslation();
  if (!ask) return <div className="pacts">{children}</div>;
  return (
    <div className="pacts" role="alert">
      <span className="pask">{ask.text}</span>
      <button type="button" className="fx btn btn-g" onClick={() => setAsk(null)}>
        {t("pop.back")}
      </button>
      <button type="button" className="fx btn btn-p fx-strong" autoFocus onClick={() => (setAsk(null), ask.go())}>
        {ask.yes}
      </button>
    </div>
  );
}

function ViewA({ r, onId, cancelRef }: { r: Row; onId: (id: string) => void; cancelRef: Ref<() => void> }) {
  const { t, i18n } = useTranslation();
  const settings = useStore((s) => s.settings)!;
  const l = useStore((s) => s.live[r.id]);
  const [name, setName] = useState(r.name);
  const [dir, setDir] = useState<string | null>(null);
  // contract §5: the smart folder picked by itself (r.category: site first, then type) or a folder chosen by hand
  const [mode, setMode] = useState<"smart" | "choose">("smart");
  const [cat, setCat] = useState(r.category);
  const [learn, setLearn] = useState(false);
  const [menu, setMenu] = useState<{ x: number; y: number; label: string; groups: MenuGroup[] } | null>(null);
  const [queue, setQueue] = useState("main");
  const [desc, setDesc] = useState(r.description ?? "");
  // a small file can finish before Download is pressed: its name and folder can no longer change
  const done = isDone(r);
  // C-03: Download takes Enter only after 400 ms (typing in the browser must not confirm it)
  const [armed, setArmed] = useState(false);
  useEffect(() => {
    const tm = setTimeout(() => setArmed(true), 400);
    return () => clearTimeout(tm);
  }, []);
  const lang = i18n.language;
  const auto = settings.categories.find((x) => x.id === r.category) ?? settings.categories[0];
  const c = settings.categories.find((x) => x.id === cat) ?? auto;
  const saveTo = mode === "choose" ? (dir ?? catPath(settings, auto)) : catPath(settings, c);
  const ext = r.ext;
  const why = !ext ? null : auto.exts.includes(ext) ? "whyExt" : auto.id === "general" ? "whyNone" : "whySite";
  const pickDir = () => void api.pickJobDir(r.id).then((d) => d && setDir(d));
  // IDM "Remember last save path": the folder chosen here becomes the smart folder's own
  const [keepDir, setKeepDir] = useState(false);
  const total = l?.total || r.size || 0;
  const meta = [bytes(total || null), host(r.url), scheme(r.url)].join(" · ");
  const [err, setErr] = useState("");
  // A successful confirmation is followed by a tick. Do not send a second
  // Download, Later or Cancel in the interval before the progress view arrives.
  const submitted = useRef(false);
  const [busy, setBusy] = useState(false);
  const confirm = (later: boolean) => {
    if (submitted.current) return;
    submitted.current = true;
    setBusy(true);
    void go(later).catch((e) => {
      submitted.current = false;
      setBusy(false);
      const c = errText(e);
      setErr(t(`errs.${c.split(":")[0].trim()}`, { defaultValue: c }));
    });
  };
  const go = async (later: boolean) => {
    setErr("");
    if (desc !== (r.description ?? "")) await api.desc(r.id, desc).catch(() => {});
    const own = mode === "smart" && cat !== auto.id;
    // "Always put .x in <folder>": the type moves there first, so this and every later .x file goes there
    if (own && learn && ext) await useStore.getState().saveSettings({ categories: moveTo(settings.categories, cat, [ext]).cats.map((x) => (x.id === "general" ? { ...x, exts: [] } : x)) }).catch(() => {});
    const nid = await api.infoConfirm(r.id, name, mode === "smart" ? cat : auto.id, later, mode === "choose" ? dir : null, mode === "choose" && !!dir && keepDir);
    if (later) {
      await api.queuePut([nid], queue).finally(() => void api.popupClose());
      return;
    }
    if (settings.show_progress === false) return void api.popupClose();
    onId(nid);
    // IDM "Show minimized": the progress goes on in the taskbar; the done view comes up again by itself
    if (settings.progress_min && inTauri) void getCurrentWindow().minimize();
  };
  const cancel = () => {
    if (submitted.current) return;
    submitted.current = true;
    void api.infoCancel(r.id).finally(() => void api.popupClose());
  };
  useImperativeHandle(cancelRef, () => cancel);
  useKeys(() => armed && confirm(false), cancel);
  return (
    <>
      <Head r={{ ...r, name }} meta={meta} />
      {l && (
        <div className="plive">
          <div className="prow tight">
            <Icon n="lightning" />
            <span className="clip1" data-tip-overflow data-tip={t("pop.live")}>
              {t("pop.live")} · <b>{bytes(l.done)}</b> · <b>{speed(l.speed)}</b>
            </span>
          </div>
          <span className="bar">
            <i style={{ width: `${total ? Math.floor((l.done / total) * 100) : 0}%` }} />
          </span>
        </div>
      )}
      <div className="pfield">
        <div className="prow pfhead">
          <div className="plab grow">{t("pop.saveTo")}</div>
          {!done && (
            <Tabs
              value={mode}
              label={t("pop.saveTo")}
              items={[["smart", t("pop.smart")], ["choose", t("pop.choose")]]}
              onChange={(m) => {
                setMode(m);
                if (m === "choose" && !dir) pickDir();
              }}
            />
          )}
        </div>
        <div className="in">
          {mode === "smart" ? (
            <span className={"pfi ft " + catTone(c)} aria-hidden="true">
              <Icon n={catIcon(c)} />
            </span>
          ) : (
            <Icon n="folder" />
          )}
          <span className="grow pfpath">
            {mode === "smart" && <b className="clip1" data-tip-overflow data-tip={catName(lang, c)}>{catName(lang, c)}</b>}
            <span className="mono" data-tip-overflow data-tip={saveTo}>
              {saveTo}
            </span>
          </span>
          {!done &&
            (mode === "smart" ? (
              <button
                type="button"
                className="fx btn btn-s sm"
                aria-haspopup="menu"
                onClick={(e) => {
                  const b = e.currentTarget.getBoundingClientRect();
                  setMenu({
                    x: b.right - 240,
                    y: b.bottom + 4,
                    label: t("sf.title"),
                    groups: [{ items: settings.categories.map((x) => ({ label: catName(lang, x), checked: x.id === cat, onClick: () => setCat(x.id) })) }],
                  });
                }}
              >
                {t("pop.change")}
                <Icon n="caret-down" />
              </button>
            ) : (
              <button type="button" className="fx btn btn-s sm" onClick={pickDir}>
                {t("pop.change")}
              </button>
            ))}
        </div>
        {mode === "smart" && cat !== auto.id && why && (
          <>
            <p className="meta pwhy">{t(`pop.${why}`, { auto: catName(lang, auto), ext, host: host(r.url), to: catName(lang, c) })}</p>
            <Check on={learn} label={t("pop.learn", { ext, to: catName(lang, c) })} onChange={() => setLearn(!learn)} />
          </>
        )}
        {mode === "choose" && dir && !done && <Check on={keepDir} label={t("pop.keepDir", { c: catName(lang, auto) })} onChange={() => setKeepDir(!keepDir)} />}
      </div>
      {menu && <Menu {...menu} onClose={() => setMenu(null)} />}
      {/* IDM's Download File Info shows the link and the description in the dialog itself: they fill the window's
          one fixed size instead of an empty band above the buttons */}
      <div className="fld pinl">
        <span>{t("d.url")}</span>
        <span className="in">
          <span className="grow mono clip1" data-tip-overflow data-tip={readable(r.url)}>
            {readable(r.url)}
          </span>
        </span>
      </div>
      <label className="fld pinl">
        <span>{t("d.desc")}</span>
        <span className="in">
          <input value={desc} maxLength={2000} onChange={(e) => setDesc(e.target.value)} />
        </span>
      </label>
      <More label={t("pop.moreA")}>
        {!done && (
          <label className="fld">
            <span>{t("info.name")}</span>
            <span className="in">
              <input value={name} onChange={(e) => setName(e.target.value)} />
            </span>
          </label>
        )}
        <QueueSelect value={queue} onChange={setQueue} label={t("pop.queue")} />
        {l && <Conns id={r.id} n={l.conns} />}
        {ext === "zip" && !done && <ZipPreview id={r.id} />}
      </More>
      <div className="pacts" aria-busy={busy}>
        <span className="sp err-t clip1" role="alert" data-tip-overflow data-tip={err || undefined}>
          {err}
        </span>
        <button type="button" className="fx btn btn-g" aria-disabled={busy} onClick={cancel}>
          {t("info.cancel")}
        </button>
        <button type="button" className="fx btn btn-s" aria-disabled={busy} onClick={() => confirm(true)}>
          {t("pop.later")}
        </button>
        <button type="button" className="fx btn btn-p fx-strong" aria-disabled={!armed || busy} onClick={() => armed && confirm(false)}>
          {t("pop.download")}
          <kbd>Enter</kbd>
        </button>
      </div>
    </>
  );
}

function Conns({ id, n }: { id: string; n: number }) {
  const { t } = useTranslation();
  return (
    <div className="fld prow tight">
      <span className="plab grow">{t("d.conns")}</span>
      <span className="step">
        <button type="button" className="fx" aria-label={t("d.connsLess")} data-tip={t("d.connsLess")} disabled={n <= 1} onClick={() => void api.conns(id, Math.max(1, n - 1))}>
          <Icon n="minus" />
        </button>
        <span className="num">{n}</span>
        <button type="button" className="fx" aria-label={t("d.connsMore")} data-tip={t("d.connsMore")} disabled={n >= 32} onClick={() => void api.conns(id, Math.min(32, n + 1))}>
          <Icon n="plus" />
        </button>
      </span>
    </div>
  );
}

function ViewB({ r }: { r: Row }) {
  const { t, i18n } = useTranslation();
  const settings = useStore((s) => s.settings)!;
  const l = useStore((s) => s.live[r.id]);
  const [d, setD] = useState<Detail | null>(null);
  const [desc, setDesc] = useState(r.description ?? "");
  const [after, setAfter] = useState("none");
  const [ask, setAsk] = useState<Ask>(null);
  useEffect(() => {
    void api.detail(r.id).then((x) => (setD(x), setAfter(x.after)), () => setD(null));
  }, [r.id, r.state]);
  const st = view(r, l);
  const total = l?.total || r.size || 0;
  const done = l?.done ?? r.done;
  const pct = total ? Math.min(100, Math.floor((done / total) * 100)) : 0;
  const segs = l?.segs ?? d?.segments ?? [];
  const running = isActive(r);
  const c = settings.categories.find((x) => x.id === r.category);
  const limit = d?.limit_kbps ?? 0;
  const showDone = settings.show_done !== false;
  const cancel = () => setAsk({ text: t("pop.cancelAsk"), yes: t("pop.cancelYes"), go: () => void api.remove(r.id, false).finally(() => void api.popupClose()) });
  useKeys(() => {}, () => (ask ? setAsk(null) : void api.popupClose()));
  // the same header as the capture and complete views: the file stays where it was when the view changes
  const meta = [host(r.url), scheme(r.url)].join(" · ");
  return (
    <>
      <Head r={r} meta={meta} />
      <div className="prow end pfig">
        <div className="pbig">{l?.rec ? bytes(done) : `${pct}%`}</div>
        <div className="meta pof">{l?.rec ? t("st.recording") : t("pop.of", { a: bytes(done), b: bytes(total || null) })}</div>
        <span className="sp" />
        <div className="pcol right">
          {running && l ? (
            <>
              <div className="pspd num">{speed(l.speed)}</div>
              {!l.rec && <div className="meta">{t("pop.left", { t: eta(t, total - done, l.speed) })}</div>}
            </>
          ) : (
            <>
              <div className={"st " + st.tone}>
                <span className="tx clip1" data-tip-overflow data-tip={t(`st.${st.key}`, st.vars ?? {})}>
                  {t(`st.${st.key}`, st.vars ?? {})}
                </span>
              </div>
              {(st.tone === "err" || (st.tone === "warn" && st.key !== "paused")) && (
                <button type="button" className="fx act" onClick={() => void api.showMainJob(r.id)}>
                  {t("pop.showMain")}
                </button>
              )}
            </>
          )}
        </div>
      </div>
      <span className={"bar pbar" + (st.barTone === "warn" || (!running && st.tone === "warn") ? " warn" : "")}>
        <i style={{ width: `${pct}%` }} />
      </span>
      <div className="psegs" style={{ gridTemplateColumns: `repeat(${Math.max(1, Math.min(segs.length, 32))}, 1fr)` }} aria-hidden="true">
        {segs.length > 1 &&
          segs.slice(0, 32).map(([a, b, w], i) => (
            <i key={i}>
              <b style={{ width: `${b > a ? Math.min(100, Math.max(0, ((w - a) / (b - a)) * 100)) : 0}%` }} />
            </i>
          ))}
      </div>
      <div className="pstats">
        <div>
          {t("d.conns")} <b>{l?.conns ?? "·"}</b>
        </div>
        <div>
          {t("pop.resume")} <b className={l?.resumable ? "ok-t" : ""}>{!l ? "·" : l.resumable ? t("pop.yes") : t("pop.no")}</b>
        </div>
        <div>
          {t("pop.limit")} <b>{limit ? `${limit} KB/s` : settings.limit_on ? `${settings.limit_kbps} KB/s` : t("pop.none")}</b>
        </div>
        <div>
          {t("pop.saveTo")} <b className="clip1" data-tip-overflow data-tip={r.dir}>{c ? catName(i18n.language, c) : r.dir}</b>
        </div>
      </div>
      <More label={t("pop.moreB")}>
        {l && <Conns id={r.id} n={l.conns} />}
        {segs.length > 1 && (
          // IDM "Show details": what each connection has brought of its part
          <table className="pconn" aria-label={t("pop.parts")}>
            <tbody>
              {segs.map(([a, b, w], i) => (
                <tr key={i}>
                  <td>{i + 1}</td>
                  <td>{t("pop.of", { a: bytes(w - a), b: bytes(b - a) })}</td>
                  <td>{w >= b ? t("pop.partDone") : `${Math.floor(((w - a) / (b - a)) * 100)}%`}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        <label className="fld">
          <span>{t("d.limit")}</span>
          <span className="in">
            <input type="number" min={0} key={limit} defaultValue={limit} onChange={(e) => void api.limit(r.id, Math.max(0, Number(e.target.value) || 0))} />
          </span>
        </label>
        <label className="fld">
          <span>{t("d.after")}</span>
          <select className="fx sel" value={after} onChange={(e) => (setAfter(e.target.value), void api.jobAfter(r.id, e.target.value).catch(() => setAfter("none")))}>
            {["none", "exit", "sleep", "hibernate", "shutdown"].map((x) => (
              <option key={x} value={x}>
                {t(`od.${x}`)}
              </option>
            ))}
          </select>
        </label>
        <label className="fld">
          <span>{t("d.desc")}</span>
          <span className="in">
            <input value={desc} maxLength={2000} onChange={(e) => setDesc(e.target.value)} onBlur={() => desc !== (r.description ?? "") && void api.desc(r.id, desc)} />
          </span>
        </label>
        <span className="plab">{t("d.sha")}</span>
        <div className="url">{r.sha256 ?? t("d.shaWait")}</div>
        <span className="plab">{t("d.url")}</span>
        <div className="url">{readable(d?.final_url ?? r.url)}</div>
        {d?.referrer && (
          <>
            <span className="plab">{t("d.ref")}</span>
            <div className="url">{readable(d.referrer)}</div>
          </>
        )}
      </More>
      <Acts ask={ask} setAsk={setAsk}>
        <Check on={showDone} label={t("pop.showDone")} onChange={() => void useStore.getState().saveSettings({ show_done: !showDone })} />
        <span className="sp" />
        <button type="button" className="fx btn btn-g" onClick={cancel}>
          {t("info.cancel")}
        </button>
        <button type="button" className="fx btn btn-s" onClick={() => void (running ? api.pause(r.id) : api.start(r.id))}>
          <Icon n={l?.rec ? "check" : running ? "pause" : "play"} />
          {l?.rec ? t("act.stopSave") : running ? t("act.pause") : t("act.resume")}
        </button>
        <button type="button" className="fx btn btn-s" onClick={() => void api.popupClose()}>
          {t("pop.hide")}
        </button>
      </Acts>
    </>
  );
}

// "Open with..." is Windows' own program chooser
const WIN = navigator.userAgent.includes("Windows");

function ViewC({ r }: { r: Row }) {
  const { t } = useTranslation();
  const [ask, setAsk] = useState<Ask>(null);
  const size = r.size ?? r.done;
  // the time it was downloading, not the time since the link was added (it may have waited for hours)
  const [secs, setSecs] = useState(0);
  useEffect(() => {
    void api.detail(r.id).then((d) => setSecs(d.secs ?? 0), () => {});
  }, [r.id]);
  // the progress view's rows with their final values: completing changes numbers, not the layout
  const meta = [host(r.url), scheme(r.url)].join(" · ");
  const close = () => void api.popupClose();
  // a file moved or deleted since: say so on the same line and offer Remove from list, instead of closing silently
  const run = (p: Promise<void>) =>
    void p.then(close, (e) =>
      errText(e) === "missing" ? setAsk({ text: t("toast.missing"), yes: t("act.remove"), go: () => void api.remove(r.id, false).finally(close) }) : setAsk({ text: errSay(e), yes: t("d.close"), go: close }),
    );
  // X-02: GDM does not open a file Windows could not mark as coming from the internet (job_open refuses it). The list
  // and the toasts offer only Open folder for it; this window offered Open buttons that always failed
  const noOpen = r.state !== "complete";
  const viaFolder = r.dangerous || noOpen;
  const open = () => (r.dangerous ? setAsk({ text: t("pop.danger", { ext: r.ext }), yes: t("pop.openAnyway"), go: () => run(api.open(r.id)) }) : run(api.open(r.id)));
  const folder = () => run(api.folder(r.id));
  useKeys(() => (viaFolder ? folder() : open()), () => (ask ? setAsk(null) : void api.popupClose()));
  const sha = r.sha256;
  return (
    <>
      <Head r={r} meta={meta} drag={r.state === "complete" ? () => void api.drag(r.id).catch(() => {}) : undefined} />
      <div className="prow end pfig">
        <div className="pbig">100%</div>
        <div className="meta pof">{bytes(size)}</div>
        <span className="sp" />
        {secs > 0 && (
          <div className="pcol right">
            <div className="pspd num">{speed(size / secs)}</div>
            <div className="meta">{t("pop.took", { t: dur(t, secs) })}</div>
          </div>
        )}
      </div>
      <span className="bar pbar done">
        <i style={{ width: "100%" }} />
      </span>
      {/* always shown (a file without a checksum made C shorter than other files): where it went comes first */}
      <div className="psafe">
        <div className="prow tight">
          <Icon n="folder-open" />
          <span className="clip1" data-tip-overflow data-tip={r.dir}>
            {t("pop.saveTo")} <b className="pdir">{r.dir}</b>
          </span>
        </div>
        {/* where it came from fills the band a file without a checksum or a scan left; the window keeps its one size */}
        {1 + (sha ? 1 : 0) + (r.protection === "protected" || r.state === "unprotected" ? 1 : 0) < 3 && (
        <div className="prow tight">
          <Icon n="link" />
          <span className="pnone">{t("d.url")}</span>
          <b className="clip1 pdir mono" data-tip-overflow data-tip={readable(r.url)}>
            {readable(r.url)}
          </b>
        </div>
        )}
        {sha && (
            <div className="prow tight">
              <Icon n="check-circle" />
              <span>{t("pop.checked", { h: sha.slice(0, 4) + "…" + sha.slice(-4) })}</span>
            </div>
          )}
          {r.protection === "protected" && (
            <div className="prow tight">
              <Icon n="shield-check" />
              <span>{t("pop.scanned")}</span>
            </div>
          )}
          {r.state === "unprotected" && (
            <div className="prow tight warn-l">
              <Icon n="warning" />
              <span>{t("st.unprotected")}</span>
            </div>
          )}
      </div>
      <Acts ask={ask} setAsk={setAsk}>
        <button type="button" className="fx btn btn-g" onClick={() => void api.popupClose()}>
          {t("d.close")}
        </button>
        <span className="sp" />
        {!viaFolder && WIN && (
          <button type="button" className="fx btn btn-s" onClick={() => run(api.open(r.id, true))}>
            {t("pop.openWith")}
          </button>
        )}
        <button type="button" className={"fx btn " + (viaFolder ? "btn-p fx-strong" : "btn-s")} onClick={folder}>
          <Icon n="folder-open" />
          {t("act.openFolder")}
          {viaFolder && <kbd>Enter</kbd>}
        </button>
        {!noOpen && (
          <button type="button" className={"fx btn " + (r.dangerous ? "btn-s" : "btn-p fx-strong")} onClick={open}>
            {t("act.open")}
            {!r.dangerous && <kbd>Enter</kbd>}
          </button>
        )}
      </Acts>
    </>
  );
}

function Gone() {
  const { t } = useTranslation();
  useKeys(() => {}, () => void api.popupClose());
  return (
    <>
      <p className="meta">{t("pop.gone")}</p>
      <div className="pacts">
        <span className="sp" />
        <button type="button" className="fx btn btn-s" onClick={() => void api.popupClose()}>
          {t("d.close")}
        </button>
      </div>
    </>
  );
}
