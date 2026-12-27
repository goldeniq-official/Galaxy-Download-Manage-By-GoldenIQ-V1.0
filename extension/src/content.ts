// SPDX-License-Identifier: RPL-1.5
// Content script: reports link clicks with the modifier held (C-04: Ctrl = force GDM, Alt = browser; MV3
// downloads events carry no modifier keys) and collects links for "download all links" (P1 #15).
// It never reads page content beyond <a href>, and sends nothing outside the extension.
const keyOf = (e: MouseEvent) => (e.altKey ? "alt" : e.ctrlKey ? "ctrl" : e.shiftKey ? "shift" : null);

// browsers no longer download FTP: GDM takes a clicked ftp:// link (IDM parity). Whether it will is asked when the
// pointer or focus reaches such a link, so a click GDM would not take (offline, catching paused, this site turned
// off, the bypass key) stays the browser's own and an FTP program set in Windows still opens.
const FTP = /^ftps?:\/\//i;
const ftpLink = (t: EventTarget | null) => {
  const a = (t as Element | null)?.closest?.("a[href]") as HTMLAnchorElement | null;
  return a && FTP.test(a.href) ? a : null;
};
let ftpOk: { on: boolean; bypass: string | null; at: number } | null = null;
const askFtp = (e: Event) => {
  if (!ftpLink(e.target) || (ftpOk && Date.now() - ftpOk.at < 5000)) return;
  void chrome.runtime
    .sendMessage({ t: "ftpok" })
    .then((r: { on?: boolean; bypass?: string } | undefined) => (ftpOk = { on: !!r?.on, bypass: r?.bypass ?? null, at: Date.now() }))
    .catch(() => {});
};
document.addEventListener("pointerover", askFtp, true);
document.addEventListener("focusin", askFtp, true);

document.addEventListener(
  "click",
  (e) => {
    if (!e.isTrusted) return; // a page script cannot fake a Ctrl/Alt click to steer the catch policy
    const f = ftpLink(e.target);
    if (f) {
      if (!ftpOk?.on || Date.now() - ftpOk.at > 60_000 || keyOf(e) === ftpOk.bypass) return;
      e.preventDefault();
      const href = f.href;
      // GDM quit since it said yes: the click goes back to the browser
      void chrome.runtime
        .sendMessage({ t: "ftp", url: href, key: keyOf(e) })
        .then((r: { taken?: boolean } | undefined) => r?.taken || location.assign(href))
        .catch(() => location.assign(href));
      return;
    }
    const a = (e.target as Element | null)?.closest?.("a[href]") as HTMLAnchorElement | null;
    if (!a || !/^https?:/i.test(a.href)) return;
    void chrome.runtime.sendMessage({ t: "click", url: a.href, key: keyOf(e) }).catch(() => {});
  },
  true,
);

chrome.runtime.onMessage.addListener((m, sender, reply) => {
  if (sender.id !== chrome.runtime.id || m?.t !== "collect") return;
  const sel = window.getSelection();
  const all = [...document.querySelectorAll<HTMLAnchorElement>("a[href]")];
  const pick = m.selection && sel && !sel.isCollapsed ? all.filter((a) => sel.containsNode(a, true)) : all;
  reply(pick.map((a) => a.href).filter((h) => /^(https?|ftps?):/i.test(h)));
});

// The "Download video" button over a playing video (IDM parity, owner 2026-12-14): on every site and in every frame
// (players are often iframes from another host) unless the user turned it off for the tab's site in the popup, or
// in GDM (Settings, video_hover). Nothing leaves the browser until the user clicks it. A <video> with a direct
// http(s) source sends that file; an MSE player (blob:, most video sites) sends the address of the frame that plays
// it, which GDM reads with yt-dlp. The button lives in a closed shadow root over the video's visible part; the page
// can still cover or imitate it, so it is only a trigger: GDM checks what arrives like any other link.
// A visible <audio> player (controls shown) gets "Download audio" the same way (IDM checks audio elements too); the
// button sits just above it, since an audio bar is too low to hold it.
// one look for the page buttons, in a closed shadow root; owner rule 8: no glow, no outline, hover is a fill change
function chip(tag: string, word: string) {
  const host = document.createElement(tag);
  const root = host.attachShadow({ mode: "closed" });
  const style = document.createElement("style");
  style.textContent = `:host { all: initial; position: fixed; z-index: 2147483647; display: none; }
    button { all: initial; display: flex; align-items: center; gap: 6px; padding: 7px 12px; border-radius: 12px; cursor: pointer;
      background: rgba(21, 23, 28, .92); color: #f1f3f7; font: 600 13px/1.2 system-ui, "Segoe UI", sans-serif; white-space: nowrap; }
    button:hover, button:focus-visible { background: #2563eb; }
    @media (prefers-reduced-motion: no-preference) { button { transition: background-color .15s ease-out; } }
    svg { width: 16px; height: 16px; flex: none; }`;
  const btn = document.createElement("button");
  btn.type = "button";
  const NS = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(NS, "svg");
  for (const [k, v] of Object.entries({ viewBox: "0 0 24 24", fill: "none", stroke: "currentColor", "stroke-width": "2.2", "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" })) svg.setAttribute(k, v);
  const path = document.createElementNS(NS, "path");
  path.setAttribute("d", "M12 4v11M7 10l5 5 5-5M5 20h14");
  svg.append(path);
  const label = document.createElement("span");
  label.textContent = chrome.i18n.getMessage(word);
  btn.append(svg, label);
  root.append(style, btn);
  return { host, btn, label };
}

const MEDIA = "video, audio";
const isAudio = (v: HTMLMediaElement) => v.localName === "audio";
// an audio bar big enough for the button (the same size the button needs)
const shown = (v: HTMLMediaElement) => {
  const r = v.getBoundingClientRect();
  return r.width >= 200 && r.height >= 20;
};
const playable = (v: HTMLMediaElement) => /^(https?|blob):/i.test(v.currentSrc || v.src || v.querySelector("source")?.src || "");
void (async () => {
  if (!/^https?:/.test(location.href)) return;
  const top = await chrome.runtime.sendMessage({ t: "vhover" }).catch(() => null);
  if (!top?.on) return;
  // the toolbar icon counts players in the top page (a count, not proof that a download is possible)
  if (window.top === window) {
    let last = -1;
    const report = () => {
      const n = [...document.querySelectorAll<HTMLMediaElement>(MEDIA)].filter((v) => playable(v) && (!isAudio(v) || shown(v))).length; // a hidden <audio> is a page sound
      if (n !== last) void chrome.runtime.sendMessage({ t: "videos", n: (last = n) }).catch(() => {});
    };
    setInterval(report, 2000);
    report();
  }
  const { host, btn, label } = chip("gdm-video", "videoButton");
  let target: HTMLMediaElement | null = null;
  let hideAt = 0;
  const visible = (v: HTMLMediaElement) => {
    const r = v.getBoundingClientRect();
    const x1 = Math.max(r.left, 0), y1 = Math.max(r.top, 0), x2 = Math.min(r.right, innerWidth), y2 = Math.min(r.bottom, innerHeight);
    // no button on thumbnails and hover previews; an audio bar only needs to be shown (a hidden <audio> is 0x0)
    return x2 - x1 >= 200 && y2 - y1 >= (isAudio(v) ? 20 : 112) ? { x1, y1, x2, y2 } : null;
  };
  const place = () => {
    const r = target && target.isConnected ? visible(target) : null;
    if (!r) return void (host.style.display = "none");
    // in fullscreen only the fullscreen element is painted: the button goes inside it (not over a bare <video>)
    const fs = document.fullscreenElement;
    const parent = fs && fs !== target && fs.contains(target) ? fs : document.documentElement;
    if (host.parentNode !== parent) parent.appendChild(host);
    host.style.display = "block";
    const audio = isAudio(target!);
    const word = chrome.i18n.getMessage(audio ? "audioButton" : "videoButton");
    if (label.textContent !== word) label.textContent = word;
    if (audio) {
      // above the bar when there is room, else below it
      const h = btn.offsetHeight;
      host.style.left = `${Math.round(r.x2 - btn.offsetWidth)}px`;
      const y = r.y1 - h - 6 >= 0 ? r.y1 - h - 6 : r.y2 + 6;
      host.style.top = `${Math.max(0, Math.min(Math.round(y), innerHeight - h))}px`;
      return;
    }
    host.style.left = `${Math.round(r.x2 - btn.offsetWidth - 12)}px`;
    host.style.top = `${Math.round(r.y1 + 12)}px`;
  };
  // pointer over a video's box, even when the site's own controls lie on top of it (they take the mouse events)
  let pending = false;
  document.addEventListener(
    "pointermove",
    (e) => {
      // The composed path is cleared by the time the animation frame runs.
      if (e.composedPath().includes(host)) {
        hideAt = 0;
        return;
      }
      if (pending) return;
      pending = true;
      requestAnimationFrame(() => {
        pending = false;
        const hit = [...document.querySelectorAll<HTMLMediaElement>(MEDIA)].find((v) => {
          if (!playable(v)) return false;
          const r = visible(v);
          if (!r || e.clientX < r.x1 || e.clientX > r.x2 || e.clientY < r.y1 || e.clientY > r.y2) return false;
          const cs = getComputedStyle(v); // a hidden or transparent player (preloaded, ad slot) gets no button
          return cs.visibility !== "hidden" && Number(cs.opacity) > 0;
        });
        if (hit) {
          target = hit;
          hideAt = 0;
          place();
        } else if (target && !hideAt) hideAt = Date.now() + 1500;
      });
    },
    { passive: true, capture: true },
  );
  setInterval(() => {
    if (hideAt && Date.now() > hideAt) {
      hideAt = 0;
      target = null;
    }
    place();
  }, 250);
  addEventListener("scroll", place, { passive: true, capture: true });
  btn.addEventListener("click", (e) => {
    e.preventDefault();
    e.stopPropagation();
    if (!e.isTrusted || !target) return; // a page script cannot click it for the user
    const src = target.currentSrc || target.src;
    // the file itself, unless the tab shows just that file: then there is no page around it
    const media = /^https?:/i.test(src) && src !== location.href;
    void chrome.runtime.sendMessage({ t: "video", page: media ? src : location.href, media }).catch(() => {});
    hideAt = Date.now();
  });
})();

// "Download N links" next to the mouse when a selection holds links (IDM parity: IDM's content script reports the
// mouse-up that ends a selection, with the mouse position, and shows its panel there). Its click sends the selected
// links like the right-click "Download all links" on a selection: GDM lists them for the user to confirm. Shown only
// while GDM is connected and catching on this site (the background decides, and decides again on the click).
void (async () => {
  if (!/^https?:/.test(location.href)) return;
  const sel = chip("gdm-links", "linksButton");
  let urls: string[] = [];
  const hide = () => {
    sel.host.style.display = "none";
    urls = [];
  };
  const picked = () => {
    const s = window.getSelection();
    if (!s || s.isCollapsed) return [];
    const all = [...document.querySelectorAll<HTMLAnchorElement>("a[href]")].filter((a) => s.containsNode(a, true));
    return [...new Set(all.map((a) => a.href).filter((h) => /^(https?|ftps?):/i.test(h)))];
  };
  document.addEventListener(
    "mouseup",
    (e) => {
      if (!e.isTrusted || e.button !== 0 || e.composedPath().includes(sel.host)) return;
      setTimeout(async () => {
        // after the mouse-up's own work the selection is final
        const got = picked();
        if (!got.length) return hide();
        const ok = await chrome.runtime.sendMessage({ t: "selok" }).catch(() => null);
        if (!ok?.on) return hide();
        urls = got;
        sel.label.textContent = chrome.i18n.getMessage("linksButton", [String(got.length)]);
        if (sel.host.parentNode !== document.documentElement) document.documentElement.appendChild(sel.host);
        sel.host.style.display = "block";
        // below-right of the mouse, inside the window; above it when there is no room below
        const w = sel.btn.offsetWidth, h = sel.btn.offsetHeight;
        sel.host.style.left = `${Math.round(Math.max(4, Math.min(e.clientX + 8, innerWidth - w - 4)))}px`;
        sel.host.style.top = `${Math.round(e.clientY + 12 + h <= innerHeight - 4 ? e.clientY + 12 : Math.max(4, e.clientY - h - 12))}px`;
      }, 0);
    },
    true,
  );
  document.addEventListener("selectionchange", () => {
    if (urls.length && window.getSelection()?.isCollapsed) hide();
  });
  addEventListener("scroll", hide, { passive: true, capture: true });
  document.addEventListener("keydown", (e) => e.key === "Escape" && hide(), true);
  // pressing the button must not clear the selection first (that would hide it before the click)
  sel.btn.addEventListener("mousedown", (e) => e.preventDefault());
  sel.btn.addEventListener("click", (e) => {
    e.preventDefault();
    e.stopPropagation();
    if (!e.isTrusted || !urls.length) return; // a page script cannot click it for the user
    void chrome.runtime.sendMessage({ t: "sel", urls }).catch(() => {});
    hide();
  });
})();
