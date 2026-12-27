// SPDX-License-Identifier: RPL-1.5
// Small primitives. State is shown by fill and colour only (owner rule 8, D6): no outline, ring or glow.
import { useEffect, useLayoutEffect, useRef, useState, type KeyboardEvent as RKE, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { PH } from "./icons";

/** Block a second click or Enter immediately, even before the busy state paints.
 * A delayed success must not close a newer dialog after the user has moved on. */
export function useSubmission() {
  const [busy, setBusy] = useState(false);
  const pending = useRef(false);
  const mounted = useRef(false);
  useLayoutEffect(() => {
    mounted.current = true;
    return () => { mounted.current = false; };
  }, []);
  const submit = async (work: () => Promise<void>, done: () => void, fail: (e: unknown) => void) => {
    if (pending.current) return;
    pending.current = true;
    setBusy(true);
    try {
      await work();
      if (mounted.current) done();
    } catch (e) {
      if (mounted.current) fail(e);
    } finally {
      pending.current = false;
      setBusy(false);
    }
  };
  return { busy, submit };
}

export function Icon({ n, lg, fill }: { n: string; lg?: boolean; fill?: boolean }) {
  const d = PH[fill && PH[n + "#fill"] ? n + "#fill" : n] ?? [];
  return (
    <svg className={"ico" + (lg ? " lg" : "")} viewBox="0 0 256 256" aria-hidden="true" focusable="false">
      {d.map((p, i) => (
        <path key={i} d={p} />
      ))}
    </svg>
  );
}

export function Toggle({ on, label, onChange, disabled }: { on: boolean; label: string; onChange: (v: boolean) => void; disabled?: boolean }) {
  return <button type="button" className="fx toggle" role="switch" aria-checked={on} aria-label={label} disabled={disabled} onClick={() => onChange(!on)} />;
}

/** a radio group: one Tab stop (the checked one), arrows/Home/End move and choose (WAI-ARIA radio group) */
export function Tabs<T extends string>({ value, items, label, onChange }: { value: T; items: [T, string][]; label: string; onChange: (v: T) => void }) {
  const at = Math.max(0, items.findIndex(([k]) => k === value));
  const box = useRef<HTMLDivElement>(null);
  const [cap, setCap] = useState<{ x: number; w: number } | null>(null);
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => {
      const b = el.children[at + 1] as HTMLElement | undefined; // [0] is the capsule
      if (b) setCap((c) => (c && c.x === b.offsetLeft && c.w === b.offsetWidth ? c : { x: b.offsetLeft, w: b.offsetWidth }));
    };
    measure();
    // labels change width when the language switches or the Khmer font arrives: the capsule stuck out past the bar
    const ro = new ResizeObserver(measure);
    for (const b of Array.from(el.children).slice(1)) ro.observe(b, { box: "border-box" });
    return () => ro.disconnect();
  }, [at, items.length, value]);
  const onKey = (e: RKE<HTMLDivElement>) => {
    const n = items.length;
    const i = e.key === "ArrowRight" || e.key === "ArrowDown" ? (at + 1) % n : e.key === "ArrowLeft" || e.key === "ArrowUp" ? (at - 1 + n) % n : e.key === "Home" ? 0 : e.key === "End" ? n - 1 : -1;
    if (i < 0) return;
    e.preventDefault();
    const group = e.currentTarget; // React clears currentTarget once the handler returns
    onChange(items[i][0]);
    requestAnimationFrame(() => (group.children[i + 1] as HTMLElement | undefined)?.focus());
  };
  return (
    <div ref={box} className="tabs" role="radiogroup" aria-label={label} onKeyDown={onKey}>
      <span className="tabs-cap" aria-hidden="true" style={cap ? { transform: `translateX(${cap.x}px)`, width: cap.w } : { opacity: 0 }} />
      {items.map(([k, text], i) => (
        <button key={k} type="button" className="fx tab" role="radio" aria-checked={value === k} tabIndex={i === at ? 0 : -1} onClick={() => onChange(k)}>
          {text}
        </button>
      ))}
    </div>
  );
}

function win() {
  try {
    return getCurrentWindow();
  } catch {
    return null; // the browser test build has no Tauri window
  }
}

/** show first: a window GDM showed without taking the keyboard counts as hidden in Tauri, and minimizing it hid it */
async function minimize() {
  const w = win();
  await w?.show();
  await w?.minimize();
}

/** GDM's own title bar: drag anywhere on it, double-click maximises (main window). The window buttons stay usable above
 *  every dialog and are not Tab stops, like a Windows title bar's (Win+arrows, Alt+F4). The download windows pass their
 *  own title and close action (close there means Cancel, Hide or Dismiss, never a plain window close). */
export function TitleBar({ title = "Galaxy Download Manager", ver, min = true, max = true, onClose }: { title?: string; ver?: string; min?: boolean; max?: boolean; onClose?: () => void }) {
  const { t } = useTranslation();
  return (
    <header className="hdr" data-tauri-drag-region>
      <img src="/gdm-icon-256.png" alt="" width={22} height={22} />
      <b data-tip-overflow data-tip={ver ? `${title} ${ver}` : title}>
        {title}
        {ver && <span className="ver"> {ver}</span>}
      </b>
      <span className="sp" data-tauri-drag-region />
      <div className="wctl">
        {min && (
          <button type="button" tabIndex={-1} aria-label={t("win.min")} data-tip={t("win.min")} data-tip-side="bottom" onClick={() => void minimize()}>
            <Icon n="minus" />
          </button>
        )}
        {max && (
          <button type="button" tabIndex={-1} aria-label={t("win.max")} data-tip={t("win.max")} data-tip-side="bottom" onClick={() => void win()?.toggleMaximize()}>
            <Icon n="square" />
          </button>
        )}
        <button type="button" tabIndex={-1} className="close" aria-label={t("d.close")} data-tip={t("d.close")} data-tip-side="bottom" onClick={() => (onClose ? onClose() : void win()?.close())}>
          <Icon n="x" />
        </button>
      </div>
    </header>
  );
}

/** one fixed line for an error: never wraps, never moves what is below; the full text is the tooltip */
export function ErrLine({ msg }: { msg?: string | false | null }) {
  return (
    <p className="err-line clip1" role="alert" data-tip-overflow data-tip={msg || undefined}>
      {msg || ""}
    </p>
  );
}

// A capture can arrive over Settings. Only the most recently opened dialog
// should take keys, including when a step removes the focused button.
const dialogs: HTMLElement[] = [];
function stops(dialog: HTMLElement) {
  return [...dialog.querySelectorAll<HTMLElement>("input, select, textarea, button, [tabindex]")]
    .filter((el) => el.tabIndex >= 0 && !el.dataset.sentinel && !el.matches(":disabled") && el.getClientRects().length);
}

/** modal with focus moved in on open and returned on close (P1 #22), Esc closes */
export function Modal({ label, onClose, children, wide, tall, cls }: { label: string; onClose: () => void; children: ReactNode; wide?: boolean; tall?: boolean; cls?: string }) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const dialog = ref.current!;
    const back = document.activeElement as HTMLElement | null;
    const app = document.getElementById("shell");
    const previous = dialogs.at(-1);
    previous?.parentElement?.setAttribute("inert", "");
    dialogs.push(dialog);
    app?.setAttribute("inert", "");
    stops(dialog)[0]?.focus({ preventScroll: true });
    return () => {
      const top = dialogs.at(-1) === dialog;
      dialogs.splice(dialogs.indexOf(dialog), 1);
      if (!top) return;
      const next = dialogs.at(-1);
      if (next) next.parentElement?.removeAttribute("inert");
      else app?.removeAttribute("inert");
      if (back?.isConnected && !dialog.contains(back)) back.focus({ preventScroll: true });
      else if (next) stops(next)[0]?.focus();
    };
  }, []);
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      const dialog = ref.current;
      if (!dialog || dialog !== dialogs.at(-1) || e.defaultPrevented || e.isComposing || document.querySelector(".menu")) return;
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      } else if (e.key === "Tab" && !dialog.contains(document.activeElement)) {
        e.preventDefault();
        stops(dialog).at(e.shiftKey ? -1 : 0)?.focus();
      }
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [onClose]);
  // Tab past either end wraps inside the dialog (two sentinels)
  const wrap = (last: boolean) => {
    if (ref.current) stops(ref.current).at(last ? -1 : 0)?.focus();
  };
  return (
    <div className="scrim">
      <div ref={ref} className={"modal" + (wide ? " wide" : "") + (tall ? " tall" : "") + (cls ? " " + cls : "")} role="dialog" aria-modal="true" aria-label={label}>
        <span tabIndex={0} data-sentinel="1" onFocus={() => wrap(true)} />
        {children}
        <span tabIndex={0} data-sentinel="1" onFocus={() => wrap(false)} />
      </div>
    </div>
  );
}

export const ftClass = (cat: string) => ({ compressed: "zip", video: "vid", music: "aud", documents: "doc", programs: "app", images: "img" })[cat] ?? "app";
export const ftIcon = (cat: string) =>
  ({ compressed: "file-zip", video: "file-video", music: "file-audio", documents: "file-doc", programs: "app-window", images: "file-image" })[cat] ?? "file-doc";
/** a smart folder's own icon (older settings have none: the one for its id) */
export const catIcon = (c: { id: string; icon?: string }) => c.icon || (c.id === "general" ? "folder" : ftIcon(c.id));
/** the tile colour follows the icon; the plain folder and Other are neutral */
export const catTone = (c: { id: string; icon?: string }) =>
  ({ "file-zip": "zip", "file-video": "vid", "file-audio": "aud", "file-image": "img", "file-doc": "doc", hash: "doc", globe: "doc", link: "doc", "app-window": "app", "download-simple": "app" })[catIcon(c)] ?? "gen";

export interface MenuItem { label: string; onClick?: () => void; checked?: boolean; disabled?: boolean; sub?: MenuGroup[] }
export interface MenuGroup { label?: string; items: MenuItem[] }

/** popup menu (toolbar, Tasks, row context menu): fixed at x,y inside the window, arrows move, Esc/Tab/outside click close */
export function Menu({ label, x, y, groups, onClose }: { label: string; x: number; y: number; groups: MenuGroup[]; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState({ left: x, top: y });
  // a "More" item swaps the menu's items for its own in place (one level, like a submenu that never leaves the window)
  const [sub, setSub] = useState<MenuGroup[] | null>(null);
  const shown = sub ?? groups;
  // the opener, kept once (StrictMode runs effects twice): Esc, Tab and a chosen item give focus back to it
  const back = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    const el = ref.current!;
    const place = () => {
      const r = el.getBoundingClientRect();
      const left = Math.max(8, Math.min(x, innerWidth - r.width - 8));
      const top = Math.max(48, Math.min(y, innerHeight - r.height - 8));
      setPos((p) => p.left === left && p.top === top ? p : { left, top });
    };
    place();
    const observer = new ResizeObserver(place);
    observer.observe(el);
    window.addEventListener("resize", place);
    if (!el.contains(document.activeElement)) back.current = document.activeElement as HTMLElement | null;
    const first = el.querySelector<HTMLElement>("[role^=menuitem]:not([disabled])");
    (first ?? el).focus({ preventScroll: true });
    el.scrollTop = 0;
    return () => {
      observer.disconnect();
      window.removeEventListener("resize", place);
    };
  }, [x, y, sub]);
  const close = (refocus: boolean) => {
    if (refocus) back.current?.focus?.();
    onClose();
  };
  const onKey = (e: RKE) => {
    const items = [...ref.current!.querySelectorAll<HTMLElement>("[role^=menuitem]:not([disabled])")];
    const i = items.indexOf(document.activeElement as HTMLElement);
    if (e.key === "ArrowDown") items[(i + 1) % items.length]?.focus();
    else if (e.key === "ArrowUp") items[(i - 1 + items.length) % items.length]?.focus();
    else if (e.key === "Home") items[0]?.focus();
    else if (e.key === "End") items[items.length - 1]?.focus();
    else if (e.key === "ArrowRight" && (document.activeElement as HTMLElement | null)?.dataset.sub) (document.activeElement as HTMLElement).click();
    else if (e.key === "ArrowLeft" && sub) setSub(null);
    else if (e.key === "Escape" || e.key === "Tab") close(true);
    else return;
    e.preventDefault();
    e.stopPropagation(); // Escape in a download's folder menu must never cancel the download
  };
  const item = (it: MenuItem, k: number) => (
    <button
      key={k}
      type="button"
      tabIndex={-1}
      className="fx mi"
      role={it.checked == null ? "menuitem" : "menuitemcheckbox"}
      aria-checked={it.checked}
      aria-haspopup={it.sub ? "menu" : undefined}
      data-sub={it.sub ? "1" : undefined}
      disabled={it.disabled}
      onClick={() => (it.sub ? setSub(it.sub) : (close(true), it.onClick?.()))}
    >
      <i aria-hidden="true">{it.checked && <Icon n="check" />}</i>
      <span>{it.label}</span>
      {it.sub && <Icon n="caret-right" />}
    </button>
  );
  return createPortal(
    <>
      <div className="mscrim" onPointerDown={() => close(false)} onContextMenu={(e) => (e.preventDefault(), close(false))} />
      <div ref={ref} className="menu" tabIndex={-1} role="menu" aria-label={label} style={pos} onKeyDown={onKey} onBlur={(e) => !ref.current?.contains(e.relatedTarget) && close(false)}>
        {shown.map((g, gi) =>
          g.label ? (
            <div key={gi} role="group" aria-label={g.label}>
              <div className="mhead" aria-hidden="true">
                {g.label}
              </div>
              {g.items.map(item)}
            </div>
          ) : (
            g.items.map((it, k) => item(it, gi * 100 + k))
          ),
        )}
      </div>
    </>,
    document.body,
  );
}
