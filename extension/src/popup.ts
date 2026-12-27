// SPDX-License-Identifier: RPL-1.5
// Popup (P1 #17): connection state, catch on/off, "don't catch this site" (C-01), recent downloads.
// Everything is set with textContent: names come from the web (X-01).
const $ = (id: string) => document.getElementById(id)!;
const msg = (k: string) => chrome.i18n.getMessage(k);
document.documentElement.lang = chrome.i18n.getUILanguage().startsWith("km") ? "km" : "en";
$("title").textContent = msg("name");
$("lCatch").textContent = msg("catching");
$("lRecent").textContent = msg("recent");
$("keys").textContent = msg("keys");
$("catch").setAttribute("aria-label", msg("catching"));

void (async () => {
  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
  const host = tab?.url && /^https?:/.test(tab.url) ? new URL(tab.url).host : "";
  const s = await chrome.storage.local.get(["paused", "sites"]);
  const sites: string[] = Array.isArray(s.sites) ? s.sites : [];
  const tg = $("catch");
  tg.setAttribute("aria-checked", String(!s.paused));
  tg.onclick = async () => {
    const on = tg.getAttribute("aria-checked") !== "true";
    tg.setAttribute("aria-checked", String(on));
    await chrome.storage.local.set({ paused: !on });
  };
  $("private").textContent = msg("privateNote");
  $("private").hidden = !tab?.incognito;
  const site = $("site") as HTMLButtonElement;
  site.hidden = !host;
  site.textContent = sites.includes(host) ? `${msg("siteSkipped")}: ${host}` : `${msg("thisSite")}: ${host}`;
  site.onclick = async () => {
    const cur: string[] = ((await chrome.storage.local.get("sites")).sites as string[]) ?? [];
    const next = cur.includes(host) ? cur.filter((x) => x !== host) : [...cur, host].slice(-500);
    await chrome.storage.local.set({ sites: next });
    site.textContent = next.includes(host) ? `${msg("siteSkipped")}: ${host}` : `${msg("thisSite")}: ${host}`;
  };
  const r = await chrome.runtime.sendMessage({ t: "popup", tab: tab?.id, incognito: !!tab?.incognito }).catch(() => null);
  // the page video button (GDM allows it: Settings video_hover)
  const vrow = $("vrow");
  const vt = $("video");
  const vget = $("vget") as HTMLButtonElement;
  $("lVideo").textContent = msg("videoSite");
  vt.setAttribute("aria-label", msg("videoSite"));
  vget.textContent = msg("videoGet");
  // on for every site (owner 2026-12-14, IDM parity) until the user turns it off for this one
  const vs = await chrome.storage.local.get("videoOff");
  const voff: string[] = Array.isArray(vs.videoOff) ? vs.videoOff : [];
  const von = !voff.includes(host);
  vrow.hidden = !host || !r?.policy?.video;
  vt.setAttribute("aria-checked", String(von));
  vt.onclick = async () => {
    const cur: string[] = ((await chrome.storage.local.get("videoOff")).videoOff as string[]) ?? [];
    const on = cur.includes(host);
    await chrome.storage.local.set({ videoOff: on ? cur.filter((x) => x !== host) : [...cur, host].slice(-500) });
    vt.setAttribute("aria-checked", String(on));
    if (tab?.id != null) await chrome.tabs.reload(tab.id);
  };
  const count = tab?.id != null ? await chrome.action.getBadgeText({ tabId: tab.id }).catch(() => "") : "";
  vget.hidden = vrow.hidden || !von || !count;
  vget.onclick = async () => {
    await chrome.runtime.sendMessage({ t: "video", page: tab?.url, incognito: !!tab?.incognito }).catch(() => null);
    window.close();
  };
  // streams seen on the network (HLS / DASH / direct media): each one can go to GDM by itself (IDM parity)
  const sl = $("streams");
  const found = vrow.hidden || !von ? [] : ((r?.streams as { url: string; kind: string }[] | undefined) ?? []);
  for (const s of found.slice(0, 8)) {
    const b = document.createElement("button");
    b.className = "btn";
    let leaf = s.url;
    try {
      leaf = decodeURIComponent(new URL(s.url).pathname.split("/").pop() || s.url);
    } catch {
      /* keep the address */
    }
    b.textContent = `${msg("videoStream")} · ${s.kind.toUpperCase()} · ${leaf}`;
    b.title = b.textContent;
    b.onclick = async () => {
      await chrome.runtime.sendMessage({ t: "video", page: s.url, tab: tab?.id, media: true, incognito: !!tab?.incognito }).catch(() => null);
      window.close();
    };
    const li = document.createElement("li");
    li.append(b);
    sl.append(li);
  }
  sl.hidden = found.length === 0;
  const st = $("state");
  st.textContent = r?.connected ? msg("connected") : msg("offline");
  st.className = "st " + (r?.connected ? "ok" : "off");
  ($("help") as HTMLElement).hidden = !!r?.connected;
  const untrusted = r?.error === "untrusted";
  $("help").textContent = msg(untrusted ? "untrustedHelp" : "offlineHelp");
  const get = $("get") as HTMLButtonElement; // a store user may have the extension before GDM itself
  get.hidden = !!r?.connected || untrusted; // GDM is installed: getting it again would not help
  get.textContent = msg("getGdm");
  // the official download page: it picks the user's computer and always follows the latest GitHub release
  get.onclick = () => chrome.tabs.create({ url: "https://gdm.goldeniq.app/download" });
  // downloads the browser kept for a reason the user did not choose (never fail silently)
  const wl = $("went");
  const forms: string[] = ((await chrome.storage.local.get("formSites")).formSites as string[] | undefined) ?? [];
  const offered = new Set<string>();
  const formButton = (h: string) => {
    const li = document.createElement("li");
    li.className = "col";
    const b = document.createElement("button");
    b.className = "btn";
    b.textContent = chrome.i18n.getMessage("formsAllow", [h]);
    const note = document.createElement("span");
    note.className = "meta wrap";
    note.textContent = msg("formsAllowS");
    b.onclick = async () => {
      const cur = ((await chrome.storage.local.get("formSites")).formSites as string[] | undefined) ?? [];
      await chrome.storage.local.set({ formSites: [...cur.filter((x) => x !== h), h].slice(-200) });
      b.disabled = true;
      b.textContent = chrome.i18n.getMessage("formsAllowed", [h]);
    };
    li.append(b, note);
    return li;
  };
  for (const w of (r?.went as { name: string; why: string; at: number; host?: string }[] | undefined) ?? []) {
    const li = document.createElement("li");
    const a = document.createElement("span");
    const why = msg("why_" + w.why.replace("-", "_")) || w.why;
    a.textContent = chrome.i18n.getMessage("went", [w.name || "?", why]);
    a.title = a.textContent;
    const b = document.createElement("span");
    b.className = "meta";
    b.textContent = new Date(w.at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
    li.append(a, b);
    wl.append(li);
    // a form's download: GDM may take this site's form downloads from now on (it sends the form once more)
    if (w.why === "post" && w.host && !forms.includes(w.host) && !offered.has(w.host)) {
      offered.add(w.host);
      wl.append(formButton(w.host));
    }
  }
  wl.hidden = !wl.childElementCount;
  if (host && forms.includes(host)) {
    const stop = document.createElement("button");
    stop.className = "btn";
    stop.textContent = msg("formsOn");
    stop.onclick = async () => {
      const cur = ((await chrome.storage.local.get("formSites")).formSites as string[] | undefined) ?? [];
      await chrome.storage.local.set({ formSites: cur.filter((x) => x !== host) });
      stop.remove();
    };
    site.after(stop);
  }
  // IDM's "get from browser": this browser's own proxy (a VPN extension's too) becomes GDM's after [Use it] in GDM
  const px = $("proxy") as HTMLButtonElement;
  const pm = $("proxyMsg");
  px.hidden = !chrome.proxy?.settings || untrusted;
  px.textContent = msg("proxyUse");
  px.onclick = async () => {
    px.disabled = true;
    const a = await chrome.runtime.sendMessage({ t: "proxy" }).catch(() => null);
    pm.textContent = msg(a?.ok ? "proxySent" : "proxy_" + (a?.why ?? "offline"));
    pm.hidden = false;
    px.disabled = false;
  };
  const ul = $("recent");
  for (const it of (r?.status?.recent as { name: string; state: string }[] | undefined) ?? []) {
    const li = document.createElement("li");
    const a = document.createElement("span");
    a.textContent = it.name;
    a.title = it.name;
    const b = document.createElement("span");
    b.className = "meta";
    b.textContent = msg("st_" + it.state) || it.state;
    li.append(a, b);
    ul.append(li);
  }
})();
