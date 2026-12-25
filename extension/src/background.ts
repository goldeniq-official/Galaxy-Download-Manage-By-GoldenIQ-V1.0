// SPDX-License-Identifier: RPL-1.5
// GDM browser extension background (MV3 service worker on Chrome/Edge, background script on Firefox).
// It may only PROPOSE a download to GDM: url, referrer, suggested name, size, mime, the cookie of that url.
// No path, no hook, no auto-start (B-01, B-04). GDM decides and shows its Download Info dialog.
// B-05/B-06: the browser download is PAUSED first (a small file would otherwise finish in the browser while
// GDM is still asked), cancelled only after GDM acknowledged, and resumed in every other case. If the browser
// had already finished, GDM is told to drop its copy ("dup").
declare const BUILD: "chrome" | "firefox";
const HOST = "com.goldeniq.gdm";
const VER = chrome.runtime.getManifest().version;

// mode: "all" = every download that is a file, not a page; "list" = only `exts` (IDM's way; a GDM before v2 sends no mode)
interface Catch {
  enabled: boolean;
  mode?: "all" | "list";
  exts: string[];
  min_kb: number;
  skip: string[];
  force: string;
  bypass: string;
  video?: boolean;
}
let policy: Catch | null = null; // null = GDM not reachable: catch nothing
let lastHello = 0;
let lastError = ""; // "untrusted" = the pipe is served by a GDM that is not the installed one, "offline" = none

const within = <T>(p: Promise<T>, ms: number): Promise<T | null> =>
  Promise.race([p, new Promise<null>((r) => setTimeout(() => r(null), ms))]);
const send = (
  msg: object,
  ms = 3000,
): Promise<Record<string, unknown> | null> =>
  within(
    chrome.runtime
      .sendNativeMessage(HOST, msg)
      .catch(() => null) as Promise<Record<string, unknown> | null>,
    ms,
  );
/** the store updates the extension before the user updates GDM: a GDM older than 0.9.1 refuses the newer
 * fields (unknown fields reject the message, B-01), so it gets the message again without them */
const sendCompat = async (msg: Record<string, unknown>, ms = 3000) => {
  const r = await send(msg, ms);
  // a GDM too old to keep a private window apart gets nothing of it: the browser keeps the download
  if (r?.error !== "rejected" || !("ua" in msg) || msg.private) return r;
  const old = { ...msg };
  delete old.ua;
  if (old.t === "links") delete old.cookie;
  return send(old, ms);
};

let asking: Promise<Catch | null> | null = null;
let askingQuiet = false;
let quietAt = 0; // a quiet hello found no GDM: quiet ones wait 5 s, a download still asks (and starts GDM)
/** single flight: downloads that start while GDM is still starting all wait for that one answer.
 * quiet (E3): a page loading or the browser starting only asks; it never starts a GDM the user quit */
function hello(force = false, quiet = false): Promise<Catch | null> {
  if (asking)
    return quiet || !askingQuiet
      ? asking
      : asking.then((p) => p ?? hello(true));
  // a failure is retried soon: once the user opens GDM (or closes the wrong copy) the next download is caught
  const now = Date.now();
  if (
    !force &&
    (now - lastHello < (policy ? 60_000 : 5_000) ||
      (quiet && now - quietAt < 5_000))
  )
    return Promise.resolve(policy);
  askingQuiet = quiet;
  asking = ask(quiet).finally(() => {
    if (quiet && !policy) quietAt = Date.now();
    else lastHello = Date.now();
    asking = null;
  });
  return asking;
}

async function ask(quiet: boolean): Promise<Catch | null> {
  const browser =
    BUILD === "firefox"
      ? "firefox"
      : navigator.userAgent.includes("Edg/")
        ? "edge"
        : navigator.userAgent.includes("OPR/")
          ? "opera"
          : "chrome";
  // the bridge may have to start GDM first (up to 15 s); the browser download runs on meanwhile
  let r = await send(
    { t: "hello", browser, ver: VER, ...(quiet ? { quiet } : {}) },
    20_000,
  );
  if (quiet && r?.error === "rejected")
    r = await send({ t: "hello", browser, ver: VER }, 20_000); // a GDM before E3
  // GDM is quit and nobody asked for it: not an error to show (the next download starts it)
  if (quiet && !r?.ok && r?.error !== "untrusted") return (policy = null);
  policy = r && r.ok ? (r.catch as Catch) : null;
  lastError = policy ? "" : typeof r?.error === "string" ? r.error : "offline";
  await chrome.storage.local.set({ connected: !!policy });
  await badges();
  return policy;
}

/** never fail silently (owner 2026-11-14): "!" while downloads are not caught, "↓" after one went to the browser */
async function badges() {
  void chrome.action
    .setBadgeText({ text: lastError ? "!" : notice ? "↓" : "" })
    .catch(() => {});
  // every open tab: a tab's own text (kept by the browser across worker restarts) would hide the global one
  for (const t of await chrome.tabs
    .query({})
    .catch(() => [] as chrome.tabs.Tab[]))
    if (t.id != null) badge(t.id);
}

// ---- evidence that a URL is a plain GET (C-02) and which modifier the user held (C-04) ----
// `method` comes only from the network (webRequest); a click on <a href> is weaker evidence of a GET and never
// overrides an observed method (a click handler may submit a POST to the same URL)
type Ev = {
  method?: string;
  click?: boolean;
  key?: string | null;
  at: number;
  gets?: Map<string, boolean>;
};
const seen = new Map<string, Ev>();
function note(url: string, v: Omit<Ev, "at">) {
  const now = Date.now();
  for (const [k, x] of seen) if (now - x.at > 30_000) seen.delete(k);
  if (seen.size > 2000) seen.clear();
  seen.set(url, { ...seen.get(url), ...v, at: now });
}
// A form's answer can take longer than the 30 s above (a report made on the server), and the worker may be stopped
// in between: memory is then empty and the download looked like a plain GET, so GDM took it and asked again with
// GET (the user lost the file). Every non-GET request is also kept in storage.session (this browser session only,
// its id, URL and time, nothing of the form) for 10 min, or until its answer is seen to be a page or a redirect
// (`answered`); one queue so writes never overwrite each other (council 2026-12-23, 2026-12-24)
const POST_TTL = 10 * 60_000;
let postQ: Promise<unknown> = Promise.resolve();
type Posts = Record<string, [url: string, at: number]>;
const openPosts = async (): Promise<Posts> => {
  const got: unknown = (await chrome.storage.session.get("posts")).posts;
  return Object.fromEntries(
    Object.entries(got ?? {}).filter(
      ([, v]) => Array.isArray(v) && Date.now() - v[1] <= POST_TTL,
    ),
  ) as Posts;
};
/** the non-GET requests to `url` whose answer is not known yet: their ids and times */
const openFor = async (url: string) => {
  await postQ;
  return Object.entries(await openPosts().catch(() => ({}) as Posts))
    .filter(([, p]) => p[0] === url)
    .map(([rid, p]) => ({ rid, at: p[1] }));
};
/** a non-GET request was sent to `url`, or (no url) its answer is known: no other download of it will come */
function rememberPost(rid: string, url?: string) {
  postQ = postQ
    .then(async () => {
      const posts = await openPosts();
      if (url) posts[rid] = [url, Date.now()];
      else if (!(rid in posts)) return;
      else delete posts[rid];
      const keep = Object.entries(posts)
        .sort((a, b) => b[1][1] - a[1][1])
        .slice(0, 1000);
      await chrome.storage.session.set({ posts: Object.fromEntries(keep) });
    })
    .catch(() => {});
}
// `gets`: the GETs for an address that no page has answered yet (their ids; true = a file answered it): with a form to
// the same address, which of them the file answers is then unknown (fail closed: the browser keeps it)
chrome.webRequest.onBeforeRequest.addListener(
  (d) => {
    if (d.tabId >= 0)
      note(
        d.url,
        d.method === "GET"
          ? {
              method: d.method,
              gets: new Map(seen.get(d.url)?.gets).set(d.requestId, false),
            }
          : { method: d.method },
      );
    if (d.tabId >= 0 && d.method !== "GET") rememberPost(d.requestId, d.url);
    if (d.tabId >= 0 && d.method === "POST") keepForm(d);
    return undefined;
  },
  {
    urls: ["http://*/*", "https://*/*"],
    types: ["main_frame", "sub_frame", "other"],
  },
  ["requestBody"],
);
chrome.webRequest.onBeforeSendHeaders.addListener(
  (d) => {
    if (d.method !== "POST") return undefined;
    const f = [...forms.values()].flat().find((x) => x.rid === d.requestId);
    if (f)
      f.ctype = d.requestHeaders
        ?.find((h) => h.name.toLowerCase() === "content-type")
        ?.value?.slice(0, 128);
    return undefined;
  },
  { urls: ["http://*/*", "https://*/*"], types: ["main_frame", "sub_frame"] },
  ["requestHeaders"],
);

// ---- forms (IDM parity: a download that is a form's answer). Their bytes live in this worker's memory only, for
// 30 s (a form may hold a token or a password): a worker restart forgets them and the browser keeps the download.
// Only urlencoded and text/plain forms, exactly as the browser sent them or rebuilt from their fields; a form with a
// file (multipart) never leaves the browser.
type Form = {
  at: number;
  rid: string;
  ctype?: string;
  body?: Uint8Array;
  from?: string;
};
const forms = new Map<string, Form[]>();
const MAX_FORM = 512 * 1024;
const FORM_TTL = 30_000;
function keepForm(d: chrome.webRequest.OnBeforeRequestDetails) {
  const now = Date.now();
  let total = 0;
  for (const [k, l] of forms) {
    const keep = l.filter((x) => now - x.at <= FORM_TTL);
    if (keep.length) forms.set(k, keep);
    else forms.delete(k);
    total += keep.reduce((n, x) => n + (x.body?.length ?? 0), 0);
  }
  // a page's own form only: a form in a frame may be another site's page around it (SameSite). It is kept without
  // its bytes, as another form whose file may come from this address
  const rb = d.type === "main_frame" ? d.requestBody : undefined;
  let body: Uint8Array | undefined;
  const fd = rb?.formData;
  if (
    fd &&
    !rb.raw &&
    Object.values(fd).every((vs) => vs.every((v) => typeof v === "string"))
  ) {
    const q = new URLSearchParams();
    for (const [k, vs] of Object.entries(fd))
      for (const v of vs) q.append(k, v as string);
    body = new TextEncoder().encode(q.toString());
  } else if (
    rb?.raw &&
    rb.raw.every((p: chrome.webRequest.UploadData) => p.bytes && !p.file)
  ) {
    const parts = rb.raw.map(
      (p: chrome.webRequest.UploadData) =>
        new Uint8Array(p.bytes as ArrayBuffer),
    );
    body = new Uint8Array(
      parts.reduce((n: number, p: Uint8Array) => n + p.length, 0),
    );
    let o = 0;
    for (const p of parts) {
      body.set(p, o);
      o += p.length;
    }
  }
  // too big, or this worker already holds 8 MiB of forms: kept as a form without bytes (the browser keeps it)
  if (body && (body.length > MAX_FORM || total + body.length > 8 << 20))
    body = undefined;
  const l = forms.get(d.url) ?? [];
  // the page that sent it (Chromium: initiator, Firefox: originUrl)
  const from =
    (d as { initiator?: string }).initiator ??
    (d as { originUrl?: string }).originUrl;
  l.push({ at: now, rid: d.requestId, body, from });
  forms.set(d.url, l.slice(-5));
}
/** scheme, host and port; "" for none, an opaque one ("null") or a bad address */
const originOf = (u?: string) => {
  try {
    const o = u ? new URL(u).origin : "";
    return /^https?:\/\//.test(o) ? o : "";
  } catch {
    return "";
  }
};
const formType = (ct?: string) =>
  /^(application\/x-www-form-urlencoded|text\/plain)\s*(;|$)/i.test(ct ?? "");
/** the one form this download answers, on a site the user lets GDM take form downloads from; null = the browser
 * keeps it (another form or a link to the same address meanwhile, no bytes, a file in it, not allowed) */
async function formFor(
  item: chrome.downloads.DownloadItem,
): Promise<Form | null> {
  if ((item.finalUrl || item.url) !== item.url) return null; // a redirected form (307/308): GDM follows none
  const now = Date.now();
  const l = (forms.get(item.url) ?? []).filter((x) => now - x.at <= FORM_TTL);
  const ev = seen.get(item.url);
  if (
    l.length !== 1 ||
    ev?.gets?.size ||
    !l[0].body ||
    !formType(l[0].ctype)
  )
    return null;
  // an older form to this address (in a frame, a slow report) may still wait for its file: this one may be that
  const open = await openFor(item.url);
  if (open.length !== 1 || open[0].rid !== l[0].rid) return null;
  // only a form the site's own page sent: GDM sends the site's cookies, which the browser may have kept from a form
  // another site posted here (SameSite); unknown sender = the browser keeps it
  const own = originOf(item.url);
  if (!own || originOf(l[0].from) !== own) return null;
  const sites =
    ((await chrome.storage.local.get("formSites")).formSites as
      | string[]
      | undefined) ?? [];
  if (!sites.includes(hostOf(item.url))) return null;
  forms.delete(item.url); // one download per form
  return l[0];
}
const b64 = (b: Uint8Array) => {
  let s = "";
  for (let i = 0; i < b.length; i += 0x8000)
    s += String.fromCharCode(...b.subarray(i, i + 0x8000));
  return btoa(s);
};
chrome.runtime.onMessage.addListener((m, sender) => {
  if (sender.id !== chrome.runtime.id || !m || typeof m.url !== "string")
    return;
  if (m.t === "click")
    note(m.url, { key: typeof m.key === "string" ? m.key : null, click: true });
});

function glob(pat: string, s: string) {
  const re = new RegExp(
    "^" +
      pat
        .toLowerCase()
        .replace(/[.+?^${}()|[\]\\]/g, "\\$&")
        .replace(/\*/g, ".*") +
      "$",
  );
  return re.test(s.toLowerCase());
}
// the type a download is caught by = gdm-core name::type_extension (same vectors: tests/e2e/ext-handoff.mjs and
// crates/gdm-core/tests/n01_n02_names.rs): split volumes take their archive's type (.7z.001 -> 7z, .r00 -> rar,
// .z01 -> zip); up to 16 chars (msixbundle)
const extOf = (name: string) => {
  const n = name.toLowerCase();
  const fin = n.match(/[^.]\.([a-z0-9]{1,16})$/)?.[1] ?? "";
  if (/^[rs]\d\d$/.test(fin)) return "rar";
  if (/^z\d\d$/.test(fin)) return "zip";
  return n.match(/[^.]\.([a-z0-9]{1,4})\.\d{3}$/)?.[1] ?? fin;
};
const decode = (s: string) => {
  try {
    return decodeURIComponent(s);
  } catch {
    return s; // a malformed %-escape (e.g. "%E0.zip") must not throw out of onCreated
  }
};
const nameOf = (item: chrome.downloads.DownloadItem) =>
  item.filename
    ? item.filename.split(/[\\/]/).pop()!
    : decode(
        new URL(item.finalUrl || item.url).pathname.split("/").pop() || "",
      );
const hostOf = (u?: string) => {
  try {
    return u && /^https?:/i.test(u) ? new URL(u).host : "";
  } catch {
    return "";
  }
};

async function localSkip(): Promise<{ paused: boolean; sites: string[] }> {
  const s = await chrome.storage.local.get(["paused", "sites"]);
  return { paused: !!s.paused, sites: Array.isArray(s.sites) ? s.sites : [] };
}

const fresh = (e?: Ev) => (e && Date.now() - e.at <= 30_000 ? e : undefined); // stale evidence never steers a later download
const keyOf = (item: chrome.downloads.DownloadItem) =>
  fresh(seen.get(item.url))?.key ??
  fresh(seen.get(item.finalUrl || item.url))?.key;
// the final URL first: a POST form that redirects (303) to a GET file is a GET by the time the file comes;
// then a non-GET kept across a worker restart (rememberPost); nothing seen at all = a plain GET (a link)
async function methodOf(item: chrome.downloads.DownloadItem): Promise<string> {
  const url = item.finalUrl || item.url;
  // a slow report: the page opened again (a GET of the same address) before its form's file came
  if ((await openFor(url)).length) return "POST";
  const ev = fresh(seen.get(url)) ?? fresh(seen.get(item.url));
  return ev?.method ?? ((await openFor(item.url)).length ? "POST" : "GET");
}

/** why a download is left to the browser, from local facts only (no GDM round trip): "" = ask GDM.
 * Reasons in SILENT are the user's own choices; the others are shown in the popup (owner: never fail silently). */
async function early(
  item: chrome.downloads.DownloadItem,
  bypass = policy?.bypass ?? "alt",
): Promise<string> {
  // a private window's download is here only when the user let the extension run there (the browser asks for that by
  // hand); it is then caught like any other (IDM parity)
  if (item.byExtensionId) return "other";
  const url = item.finalUrl || item.url;
  if (!/^https?:/i.test(url)) return "local"; // blob:, data:, file:
  if (onYouTube(url) || onYouTube(item.referrer)) return "other"; // M-07: the browser keeps it
  const { paused, sites } = await localSkip();
  if (paused) return "paused";
  // "don't catch on this site" is set from the popup for the PAGE's host; the file itself often comes from a
  // CDN host (github.com -> objects.githubusercontent.com), so both hosts count
  if (
    sites.includes(hostOf(url)) ||
    (hostOf(item.referrer) && sites.includes(hostOf(item.referrer)))
  )
    return "site";
  const key = keyOf(item);
  if (key && key === bypass) return "bypass";
  return (await methodOf(item)) === "GET" ? "" : "post"; // POST/PUT: never replayed by GDM
}
/** the policy rules that need no GDM round trip and no file name from the browser. "" = may be caught */
function cheap(
  item: chrome.downloads.DownloadItem,
  p: Catch,
  early = false,
): string {
  if (
    p.skip.some((s) =>
      glob(s, (item.finalUrl || item.url).replace(/^https?:\/\//i, "")),
    )
  )
    return "skip";
  const key = keyOf(item);
  if (key && key === p.force) return "";
  const size = item.fileSize > 0 ? item.fileSize : item.totalBytes;
  if (size > 0 && size < p.min_kb * 1024) return "small";
  // before the pause only the browser's own name counts: a URL ending in .html may still be served as a zip
  if (early && !item.filename) return "";
  const ext = extOf(nameOf(item));
  if (p.mode === "all")
    return item.filename && PAGE_EXT.test(ext) ? "type" : "";
  return ext && !SCRIPT.test(ext) && !p.exts.includes(ext) ? "type" : "";
}
const SILENT = new Set([
  "other",
  "paused",
  "site",
  "bypass",
  "disabled",
  "skip",
  "small",
  "type",
]);
const TEXT =
  /^(text\/|application\/(json|xml|javascript|ecmascript|xhtml\+xml)|[^;]*\+(json|xml)\b)/i;
// a server script name says nothing about the file it returns (download.php -> a zip)
const SCRIPT = /^(php|aspx?|ashx|jsp|cgi|pl|do|action)$/;
// catch mode "all": a page or a page's own resource (a web API answer) is not a file the user downloads; a
// "+json"/"+xml" type is a file when its name says what it is (a notebook .ipynb, a map .kml)
const PAGE =
  /^(text\/(html|css|javascript|ecmascript|xml|json)|application\/(xhtml\+xml|javascript|ecmascript|x-javascript|json|xml))\s*(;|$)/i;
const API = /^(text|application)\/[^;]*\+(json|xml)\s*(;|$)/i;
const PAGE_EXT = /^(html?|xhtml|shtml|css|m?js|json|xml)$/;

/** C-01/C-02/C-04/C-05: catch only what the user clicked, with a GET, of the size, and a file (mode all) or a listed type. "" = catch */
async function decide(
  item: chrome.downloads.DownloadItem,
  form = false,
): Promise<string> {
  const p = await hello();
  if (!p) return "offline";
  if (!p.enabled) return "disabled";
  const pre = await early(item, p.bypass);
  if (pre && !(form && pre === "post")) return pre;
  const c = cheap(item, p);
  if (c) return c;
  const key = keyOf(item);
  if (key && key === p.force) return "";
  const size = item.fileSize > 0 ? item.fileSize : item.totalBytes;
  const ext = extOf(nameOf(item));
  const mime = item.mime || "";
  if (p.mode === "all")
    return PAGE.test(mime) ||
      (API.test(mime) && (!ext || SCRIPT.test(ext))) ||
      (!mime && PAGE_EXT.test(ext))
      ? "type"
      : "";
  if (p.exts.includes(ext)) return size > 0 || !TEXT.test(mime) ? "" : "type";
  // no type in the name (or a script's): an octet-stream or other binary answer is a file, a page is not
  return (!ext || SCRIPT.test(ext)) && mime && !TEXT.test(mime) ? "" : "type";
}

/** whose cookies: a store's id, undefined = the browser's usual one, null = a private window whose store is not known */
type Store = string | null | undefined;

/** the cookie store of a tab or a download. A private window never gets the usual store's cookies: when its own
 * store cannot be told for certain (its last tab was closed), it gets none */
async function storeOf(
  x: { incognito?: boolean; cookieStoreId?: string } | undefined,
): Promise<Store> {
  // Firefox names it (containers, "firefox-private")
  if (x?.cookieStoreId)
    return x.incognito && !/private/.test(x.cookieStoreId)
      ? null
      : x.cookieStoreId;
  if (!x?.incognito) return undefined;
  try {
    const [stores, tabs] = await Promise.all([
      chrome.cookies.getAllCookieStores(),
      chrome.tabs.query({}),
    ]);
    const priv = new Map(tabs.map((t) => [t.id, t.incognito]));
    // a store all of whose tabs are private
    const own = stores.filter(
      (s) => s.tabIds.length > 0 && s.tabIds.every((id) => priv.get(id)),
    );
    return own.length === 1 ? own[0].id : null;
  } catch {
    return null;
  }
}

async function cookieFor(
  url: string,
  storeId?: Store,
): Promise<string | undefined> {
  if (storeId === null) return undefined;
  try {
    // Firefox containers: the cookie of the download's own container, not the default one
    const cs = await chrome.cookies.getAll(
      storeId ? { url, storeId } : { url },
    );
    const s = cs.map((c) => `${c.name}=${c.value}`).join("; ");
    return s && s.length <= 32 * 1024 ? s : undefined;
  } catch {
    return undefined;
  }
}

// Chromium asks for the file name before a download may finish, and waits for the answer. Holding that answer until
// GDM has decided means no file, however small or fast, finishes in the browser first. Pausing alone loses that
// race: Edge kept a 3 MB file whose click had to wake the worker (Sandbox QA 2026-12-15). Firefox has no such event.
const naming = new Map<
  number,
  { item: chrome.downloads.DownloadItem; go: () => void }
>();
const settled = new Set<number>();
chrome.downloads.onDeterminingFilename?.addListener((item, suggest) => {
  if (settled.has(item.id)) return; // decided already: the browser names it
  naming.set(item.id, { item, go: () => suggest() });
  return true; // suggest() comes later
});
function settle(id: number) {
  settled.add(id);
  try {
    naming.get(id)?.go();
  } catch {
    /* the download was cancelled meanwhile */
  }
  naming.delete(id);
}

/** Chromium fills `filename` a moment after onCreated; the final URL of a CDN redirect often has no extension,
 * so the real name (Content-Disposition / save name) is needed to apply the type rule (found in the G6 Edge test) */
async function withName(
  item: chrome.downloads.DownloadItem,
): Promise<chrome.downloads.DownloadItem> {
  for (
    let i = 0;
    i < 20 && !item.filename && item.state === "in_progress";
    i++
  ) {
    const asked = naming.get(item.id)?.item;
    if (asked?.filename) return asked; // while it waits for our answer, search() has no name yet
    await new Promise((r) => setTimeout(r, 100));
    item = (await chrome.downloads.search({ id: item.id }))[0] ?? item;
  }
  return item;
}

// ---- state kept across worker restarts (storage.session: this browser session only, ids and file names only) ----
// handled: B-05, a restarted worker never sends the same download twice. holding: downloads this worker paused
// and has not settled yet; a worker that died while holding one resumes it on start (never lose both).
// went: the last 10 downloads left to the browser for a reason that was not the user's own choice.
type Went = {
  name: string;
  why: string;
  at: number;
  host?: string;
  /** a private window's: shown only in the popup of one */
  private?: boolean;
};
const handled = new Set<number>();
const holding = new Set<number>();
const heldForms = new Set<number>(); // those of `holding` that answer a form: never asked for again with a GET
let went: Went[] = [];
let notice = false;
const session = chrome.storage.session;
const loaded = session
  .get(["handled", "holding", "heldForms", "went", "notice"])
  .then(async (s) => {
    for (const id of Array.isArray(s.handled) ? (s.handled as number[]) : [])
      handled.add(id);
    went = Array.isArray(s.went) ? (s.went as Went[]) : [];
    notice = !!s.notice;
    const formIds = Array.isArray(s.heldForms) ? (s.heldForms as number[]) : [];
    for (const id of Array.isArray(s.holding) ? (s.holding as number[]) : []) {
      await chrome.downloads.resume(id).catch(() => {});
      void orphan(id, formIds.includes(id));
    }
    await session.set({ holding: [], heldForms: [] });
  })
  .catch(() => {});
const save = () =>
  session
    .set({
      handled: [...handled].slice(-500),
      holding: [...holding],
      heldForms: [...heldForms],
      went,
      notice,
    })
    .catch(() => {});

const restarting = new Set<string>(); // URLs this worker restarts in the browser: their new download is not caught

/** resume what we paused. A server without Range support can fail the resume: then the browser starts it again
 * (a GET only; a POST cannot be repeated, so the user is told). Returns the reason to show, "" = resumed */
async function unpause(item: chrome.downloads.DownloadItem): Promise<string> {
  await chrome.downloads.resume(item.id).catch(() => {});
  for (let i = 0; i < 10; i++) {
    await new Promise((r) => setTimeout(r, 300)); // a failed resume shows as "interrupted" a moment later
    const [now] = await chrome.downloads
      .search({ id: item.id })
      .catch(() => [] as chrome.downloads.DownloadItem[]);
    if (!now || now.state === "complete") return "";
    if (now.state === "in_progress" && !now.paused) return "";
    if (now.state === "interrupted" && !now.canResume) break;
    await chrome.downloads.resume(item.id).catch(() => {}); // still paused, or interrupted but resumable
  }
  // never left paused or interrupted in the browser: start it again (GET only) or tell the user
  if (heldForms.has(item.id) || (await methodOf(item)) !== "GET")
    return "lost-resume";
  return startAgain(item);
}
/** the worker that held this download's name (see `naming`) died: nobody will answer for it, so it would wait for
 * ever. A GET starts again; a form's answer cannot be asked for again (a GET there is another page), so the user
 * is told to send the form again */
async function orphan(id: number, form: boolean) {
  await new Promise((r) => setTimeout(r, 1000)); // a download that is not waiting has its name by then
  const [now] = await chrome.downloads
    .search({ id })
    .catch(() => [] as chrome.downloads.DownloadItem[]);
  if (now?.state !== "in_progress" || now.filename) return;
  if (!form && !now.incognito && (await methodOf(now)) === "GET")
    await startAgain(now);
  else await leave(now, "lost-resume", false);
}
async function startAgain(
  item: chrome.downloads.DownloadItem,
): Promise<string> {
  // downloads.download() starts in the usual window, with its cookies: never for a private window's file
  if (item.incognito) return "lost-resume";
  await chrome.downloads.cancel(item.id).catch(() => {});
  const url = item.finalUrl || item.url;
  restarting.add(url);
  try {
    handled.add(await chrome.downloads.download({ url }));
    return "restarted";
  } catch {
    restarting.delete(url);
    return "lost-resume";
  }
}

/** the browser keeps this download: unpause it if we paused it, and say why unless the user chose it */
async function leave(
  item: chrome.downloads.DownloadItem,
  why: string,
  paused: boolean,
): Promise<string> {
  if (paused) why = (await unpause(item)) || why;
  holding.delete(item.id);
  heldForms.delete(item.id); // after unpause: it asks
  if (why && !SILENT.has(why)) {
    // a form's download names its site: the popup offers to let GDM take that site's form downloads
    went = [
      {
        name: nameOf(item).slice(0, 200),
        why,
        at: Date.now(),
        ...(why === "post" ? { host: hostOf(item.url) } : {}),
        ...(item.incognito ? { private: true } : {}),
      },
      ...went,
    ].slice(0, 10);
    notice = true;
    void badges();
  }
  await save();
  return why;
}

const HOLD = 20_000; // the file is safe while paused, so GDM gets longer than the old 3 s to answer

chrome.downloads.onCreated.addListener((created) =>
  caught(created).finally(() => settle(created.id)),
);
async function caught(created: chrome.downloads.DownloadItem) {
  await loaded;
  if (restarting.delete(created.url)) handled.add(created.id); // our own restart after a failed resume
  if (handled.has(created.id)) return void save();
  handled.add(created.id);
  // pausing a download GDM will not take is a risk for nothing (a server without Range support may not resume
  // it), so a fresh policy's cheap rules run first; with no fresh policy it is paused and GDM is asked
  const p = policy && Date.now() - lastHello < 60_000 ? policy : null;
  const first = await early(created);
  const form = first === "post" ? await formFor(created) : null;
  // no form waits for this address: the file answers one of its links, which then waits no more (the one whose
  // answer was a file; two links may be answered in any order)
  const gets = seen.get(created.finalUrl || created.url)?.gets;
  if (gets?.size && !(await openFor(created.finalUrl || created.url)).length)
    gets.delete(([...gets].find(([, file]) => file) ?? [...gets][0])[0]);
  if (["post", "paused", "site", "bypass"].includes(first)) {
    // this is that form's file: the next form or link to the address is a new one (several forms open, or a GET
    // too: unknown which one it answers)
    const url = created.finalUrl || created.url;
    const open = await openFor(url);
    if (open.length === 1 && !seen.get(url)?.gets?.size) answered(open[0].rid);
  }
  const pre =
    (form ? "" : first) ||
    (p ? (p.enabled ? cheap(created, p, true) : "disabled") : "");
  if (pre) return leave(created, pre, false);
  // pause BEFORE anything waits on GDM: a small file must not finish in the browser meanwhile
  try {
    await chrome.downloads.pause(created.id);
  } catch {
    return leave(created, "done", false); // already finished (or not pausable): the browser has it
  }
  holding.add(created.id);
  if (form) heldForms.add(created.id);
  await save();
  const item = await withName(created);
  const why = await decide(item, !!form);
  if (why) return leave(item, why, true);
  if (form) return takeForm(item, form);
  const hid = crypto.randomUUID();
  const url = item.finalUrl || item.url;
  const storeId = await storeOf(item);
  const priv = item.incognito ? { private: true } : {};
  const msg = {
    t: "handoff",
    hid,
    url,
    referrer: /^https?:/.test(item.referrer) ? item.referrer : null,
    name: nameOf(item) || null,
    size: item.totalBytes > 0 ? item.totalBytes : null,
    mime: item.mime || null,
    cookie: (await cookieFor(url, storeId)) ?? null,
    ua: navigator.userAgent,
    ...priv,
  };
  const end = Date.now() + HOLD;
  let r = await sendCompat(msg, 8000);
  // no answer: GDM may have quit or restarted since the cached hello. Ask afresh and send the SAME hid again:
  // GDM answers a repeated hid with the job it already made, so a slow first answer never makes two jobs
  if (!r && (await within(hello(true), Math.max(0, end - Date.now()))))
    r = await sendCompat(msg, Math.max(1000, end - Date.now()));
  if (!r) {
    // B-06: the browser downloads after all. A late GDM may still have made the job: withdraw it
    // (the pipe is serial, so this dup is served after that handoff)
    void send({ t: "dup", hid }, 10_000);
    return leave(item, "noanswer", true);
  }
  if (!r.ok) return leave(item, "refused", true);
  return handOver(item, hid);
}

/** a form's download (IDM parity, a site the user allowed): GDM sends the form once itself. The browser's copy
 * stays paused until GDM says its own copy is on disk ("taken"); refused, no answer or too slow: the browser keeps
 * it and GDM drops its row. The message is never sent twice (a second send could repeat what the form does). */
async function takeForm(item: chrome.downloads.DownloadItem, form: Form) {
  const end = Date.now() + HOLD;
  const hid = crypto.randomUUID();
  const url = item.url;
  const storeId = await storeOf(item);
  const priv = item.incognito ? { private: true } : {};
  const msg = {
    t: "handoffpost",
    hid,
    url,
    referrer: /^https?:/.test(item.referrer) ? item.referrer : null,
    name: nameOf(item) || null,
    size: item.totalBytes > 0 ? item.totalBytes : null,
    mime: item.mime || null,
    cookie: (await cookieFor(url, storeId)) ?? null,
    ua: navigator.userAgent,
    ...priv,
    ctype: form.ctype,
    body: b64(form.body!),
  };
  form.body!.fill(0);
  const r = await send(msg, Math.max(1000, end - Date.now()));
  if (!r) {
    void send({ t: "dup", hid }, 10_000);
    return leave(item, "noanswer", true);
  }
  if (!r.ok)
    return leave(item, r.error === "rejected" ? "post" : "refused", true); // a GDM without form downloads
  let st = r.state;
  while (st === "waiting" && Date.now() < end) {
    await new Promise((ok) => setTimeout(ok, 400));
    const s = await send({ t: "poststate", hid }, 3000);
    if (s?.ok) st = s.state;
  }
  if (st !== "taken") {
    void send({ t: "dup", hid }, 10_000); // too slow: GDM's copy goes, the browser's stays
    return leave(item, st === "refused" ? "post-refused" : "noanswer", true);
  }
  return handOver(item, hid);
}

/** GDM has the download: the browser's copy is cancelled, unless the browser had really finished it already */
async function handOver(item: chrome.downloads.DownloadItem, hid: string) {
  let cancelled = true;
  try {
    await chrome.downloads.cancel(item.id);
  } catch {
    cancelled = false;
  }
  const [now] = await chrome.downloads
    .search({ id: item.id })
    .catch(() => [] as chrome.downloads.DownloadItem[]);
  // GDM keeps the job unless the browser really finished (or still runs) its own copy: never lose both. A download
  // the browser no longer knows (removed from its list) proves no copy
  if (
    now?.state === "complete" ||
    (!cancelled && now && now.state !== "interrupted")
  ) {
    // the browser cannot go on with its copy either: then GDM keeps the one it has
    if ((await leave(item, "", now.state !== "complete")) !== "lost-resume")
      await send({ t: "dup", hid });
    return;
  }
  holding.delete(item.id);
  heldForms.delete(item.id);
  await save();
  await chrome.downloads.erase({ id: item.id }).catch(() => {}); // history cleanup only
}

// ---- context menu (P1 #15) ----
function menus() {
  chrome.contextMenus.removeAll(() => {
    // IDM parity: "Download with IDM" is also on a video or audio element (its own address, srcUrl); a blob: or
    // data: source cannot be fetched again, so the patterns leave it out
    // ftp:// links too (IDM parity; browsers no longer open them). A browser that refuses the ftp pattern still
    // gets the menu for http(s)
    const link = (p: string[]) =>
      chrome.contextMenus.create(
        {
          id: "gdm-link",
          title: chrome.i18n.getMessage("menuLink"),
          contexts: ["link", "video", "audio"],
          targetUrlPatterns: p,
        },
        () => void chrome.runtime.lastError,
      );
    try {
      link(["http://*/*", "https://*/*", "ftp://*/*"]);
    } catch {
      link(["http://*/*", "https://*/*"]);
    }
    chrome.contextMenus.create({
      id: "gdm-all",
      title: chrome.i18n.getMessage("menuAll"),
      contexts: ["page", "selection"],
    });
  });
}
// hello at once: GDM's Settings › Browsers says "Connected" right after install and after each browser start
const ready = () => {
  menus();
  void hello(true, true);
};
chrome.runtime.onInstalled.addListener(ready);
chrome.runtime.onStartup.addListener(ready);
// M-07: every Chrome path refuses YouTube, its embedded player (youtube-nocookie.com), short links (youtu.be) and
// its media hosts (googlevideo.com); youtube.com alone let an embedded player and youtu.be links through
const onYouTube = (u?: string | null) =>
  BUILD === "chrome" &&
  !!u &&
  /^https?:\/\/([^/?#]+\.)?(youtube\.com|youtube-nocookie\.com|youtu\.be|googlevideo\.com)(:\d+)?([/?#]|$)/i.test(
    u,
  );

chrome.contextMenus.onClicked.addListener(async (info, tab) => {
  if (onYouTube(tab?.url)) return;
  // the frame the user clicked in is the referrer a file host checks (a download widget in an iframe), else the tab
  const referrer =
    [info.frameUrl, tab?.url].find((u) => !!u && /^https?:/i.test(u)) ?? null;
  let urls: string[] = [];
  // a video's own address; a blob:/data: video inside a link (a hover preview) gives the link instead of nothing
  const media =
    (info.mediaType === "video" || info.mediaType === "audio") &&
    /^https?:/i.test(info.srcUrl ?? "");
  const one = media ? info.srcUrl : info.linkUrl;
  if (info.menuItemId === "gdm-link" && one) urls = [one];
  else if (info.menuItemId === "gdm-all" && tab?.id != null) {
    // only the clicked frame answers: every frame runs the content script and the first answer won (an ad iframe)
    const got: unknown = await chrome.tabs
      .sendMessage(
        tab.id,
        { t: "collect", selection: !!info.selectionText },
        { frameId: info.frameId ?? 0 },
      )
      .catch(() => []);
    urls = Array.isArray(got) ? got : [];
  }
  await sendLinks(
    pageLinks(urls),
    referrer,
    await storeOf(tab),
    tab?.incognito,
  );
});

/** links that came from a page: http(s) or ftp(s), bounded, no duplicates, never YouTube (M-07) */
const pageLinks = (urls: unknown[]) =>
  [
    ...new Set(
      urls.filter(
        (u): u is string =>
          typeof u === "string" &&
          /^(https?|ftps?):/i.test(u) &&
          u.length <= 8192 &&
          !onYouTube(u),
      ),
    ),
  ].slice(0, 500);

/** links go with the browser's session like a caught download (IDM parity: a logged-in link must not give a
 * login page): one message per origin and cookie (a cookie may be for one folder only); split so no message nears
 * MAX_MSG */
async function sendLinks(
  urls: string[],
  referrer: string | null,
  storeId?: Store,
  priv?: boolean,
) {
  const groups = new Map<string, { cookie: string | null; list: string[] }>();
  // an FTP server never gets the browser's cookies
  const cookies = await Promise.all(
    urls.map((u) => (/^https?:/i.test(u) ? cookieFor(u, storeId) : undefined)),
  );
  urls.forEach((u, i) => {
    const cookie = cookies[i] ?? null;
    const k = `${new URL(u).origin} ${cookie}`;
    if (!groups.has(k)) groups.set(k, { cookie, list: [] });
    groups.get(k)!.list.push(u);
  });
  for (const { cookie, list } of groups.values()) {
    let chunk: string[] = [];
    let bytes = 0;
    const flush = async () => {
      if (chunk.length)
        await sendCompat({
          t: "links",
          urls: chunk,
          referrer,
          cookie,
          ua: navigator.userAgent,
          ...(priv ? { private: true } : {}),
        });
      chunk = [];
      bytes = 0;
    };
    for (const u of list) {
      if (bytes + u.length > 150_000) await flush();
      chunk.push(u);
      bytes += u.length + 3;
    }
    await flush();
  }
}

// ---- page video button + streams seen on the network (IDM parity: HLS / DASH / direct media / audio) ----
// On every site except those the user turned off in the popup, never on YouTube in the Chrome build (M-07).
// A detected stream is offered in the popup; choosing it sends its address to GDM like the page's video button
// (with the browser's cookie for that address only), and GDM reads it with yt-dlp.
// A manifest named by its path is offered as soon as it is asked for (tiny, always worth listing); everything else
// waits for the response headers (`classify`), where its type and size are known.
const MANIFEST = /\.(m3u8|mpd)$/i;
const VIDEO = /\.(mp4|webm|m4v|mov)$/i;
const AUDIO = /\.(mp3|m4a|aac|ogg|oga|opus|flac|wav)$/i;
// IDM parity: a playlist served from an address with no extension (/play?id=1) is known by its Content-Type (RFC 8216 §4)
const MANIFEST_MIME: Record<string, string> = {
  "application/vnd.apple.mpegurl": "m3u8",
  "application/x-mpegurl": "m3u8",
  "application/mpegurl": "m3u8",
  "audio/mpegurl": "m3u8",
  "audio/x-mpegurl": "m3u8",
  "application/dash+xml": "mpd",
};
const DIRECT_MIME: Record<string, string> = {
  "video/mp4": "mp4",
  "video/webm": "webm",
  "video/quicktime": "mov",
  "video/x-m4v": "m4v",
  "video/ogg": "ogv",
  "video/x-matroska": "mkv",
  "video/mpeg": "mpeg",
  "audio/mpeg": "mp3",
  "audio/mp3": "mp3",
  "audio/mp4": "m4a",
  "audio/x-m4a": "m4a",
  "audio/aac": "aac",
  "audio/x-aac": "aac",
  "audio/ogg": "ogg",
  "audio/opus": "opus",
  "audio/flac": "flac",
  "audio/x-flac": "flac",
  "audio/wav": "wav",
  "audio/x-wav": "wav",
  "audio/wave": "wav",
  "audio/webm": "webm",
};
// the pieces of a stream a player fetches one by one (hundreds per video): never a file the user wants on its own
const SEGMENT_MIME = /^(video\/mp2t|(video|audio|application)\/iso\.segment)$/;
const SEGMENT =
  /\.(ts|m2ts|m4s|cmf[vatm]|m4f)$|(^|\/)(init|seg|segment|chunk|frag|fragment)[-_.]?\d*\.(mp4|webm|m4a|aac)$/i;
const SEGMENT_Q = /[?&](seg|segment|chunk|frag|fragment|range|bytes|sq)=/i;
/** a response on the network -> the kind to list in the popup, "" = not a video or audio the user would download.
 * size: the whole file's size from the headers, null = unknown. A direct file is listed from min_kb up (GDM's own
 * "smaller files are not caught" size), so a page's clicks, beeps and preview clips are not; with an unknown size,
 * only a video named by its path is (a server that streams it without a length). */
/** chrome.proxy's setting -> what GDM can use: a fixed HTTP or SOCKS5 proxy (+ bypass in GDM's list form) or the
 *  Windows setting; anything else is a reason: "direct" (no proxy), "pac" (a script decides), "unsupported" */
function proxyMsg(
  v: unknown,
): { mode: string; http: string; socks: string; bypass: string[] } | string {
  const c = (v ?? {}) as { mode?: string; rules?: Record<string, unknown> };
  if (c.mode === "system")
    return { mode: "system", http: "", socks: "", bypass: [] };
  if (!c.mode || c.mode === "direct") return "direct";
  if (c.mode !== "fixed_servers") return "pac";
  const r = (c.rules ?? {}) as { bypassList?: unknown; [k: string]: unknown };
  const one = (r.singleProxy ??
    r.proxyForHttps ??
    r.proxyForHttp ??
    r.fallbackProxy) as
    | { scheme?: string; host?: unknown; port?: unknown }
    | undefined;
  if (
    !one ||
    typeof one.host !== "string" ||
    !/^[A-Za-z0-9.\-:]{1,253}$/.test(one.host)
  )
    return "unsupported";
  const scheme = one.scheme ?? "http";
  if (scheme !== "http" && scheme !== "socks5") return "unsupported"; // https/socks4/quic: GDM's relay has no such route
  const port =
    typeof one.port === "number" && one.port > 0 && one.port < 65536
      ? one.port
      : scheme === "socks5"
        ? 1080
        : 80;
  const hp = `${one.host.includes(":") ? `[${one.host}]` : one.host}:${port}`;
  const bypass = (Array.isArray(r.bypassList) ? r.bypassList : [])
    .filter((b): b is string => typeof b === "string")
    .map((b) => (b.startsWith(".") ? "*" + b : b))
    .filter((b) => /^[A-Za-z0-9.\-:[\]*<>_]{1,253}$/.test(b)) // CIDR (a/16) and scheme rules: GDM's list has no such form
    .slice(0, 100);
  return {
    mode: "manual",
    http: scheme === "http" ? hp : "",
    socks: scheme === "socks5" ? hp : "",
    bypass,
  };
}

function classify(
  url: string,
  status: number,
  method: string,
  mime: string,
  size: number | null,
  minKb: number,
): string {
  if (method !== "GET" || (status !== 200 && status !== 206)) return "";
  let path = "",
    query = "";
  try {
    ({ pathname: path, search: query } = new URL(url));
  } catch {
    return "";
  }
  mime = mime.split(";", 1)[0].trim().toLowerCase();
  // own keys only: the server writes this header ("constructor" must not find Object's own)
  const own = (o: Record<string, string>) =>
    Object.prototype.hasOwnProperty.call(o, mime) ? o[mime] : "";
  if (own(MANIFEST_MIME)) return own(MANIFEST_MIME);
  if (SEGMENT_MIME.test(mime) || SEGMENT.test(path) || SEGMENT_Q.test(query))
    return "";
  const byPath = path.match(VIDEO)?.[1] ?? path.match(AUDIO)?.[1];
  // a path says what it is only when the answer does not contradict it (a login page or a picture at /movie.mp4)
  const generic =
    !mime ||
    mime === "application/octet-stream" ||
    mime === "binary/octet-stream";
  const kind =
    byPath &&
    (generic || mime.startsWith("video/") || mime.startsWith("audio/"))
      ? byPath.toLowerCase()
      : !byPath
        ? own(DIRECT_MIME)
        : "";
  if (!kind) return "";
  if (size != null) return size >= minKb * 1024 ? kind : "";
  return minKb === 0 || (byPath && VIDEO.test(path)) ? kind : "";
}
/** the whole file's size: a player asks by range (206), so it is after the "/" of Content-Range, never the part's length */
function wholeSize(status: number, h: (n: string) => string): number | null {
  const raw =
    status === 206
      ? /^bytes\s+\d+-\d+\/(\d+)\s*$/i.exec(h("content-range"))?.[1]
      : status === 200
        ? h("content-length").trim()
        : undefined;
  return raw && /^\d+$/.test(raw) && Number.isSafeInteger(Number(raw))
    ? Number(raw)
    : null;
}
/** the page a media file is played on, as a Referer names it: Chrome tells only the frame's origin (`initiator`), so
 *  the tab's own address stands for a player in the page itself; GDM shortens it for another site as a browser does */
function playedOn(page: string, frame: string): string | undefined {
  try {
    const f = new URL(/^https?:/i.test(frame) ? frame : page);
    const p = /^https?:/i.test(page) ? new URL(page) : f;
    const u = p.origin === f.origin ? p : f;
    return /^https?:$/.test(u.protocol) && u.href.length <= 8192
      ? u.href
      : undefined;
  } catch {
    return undefined;
  }
}
/** a tab's title as a file name: whole letters, no control characters (GDM refuses them), at most 250 */
const titleOf = (t: unknown) =>
  typeof t === "string"
    ? [
        ...t
          .replace(/\p{Cs}/gu, "")
          .replace(/\p{Cc}+/gu, " ")
          .trim(),
      ]
        .slice(0, 250)
        .join("")
    : "";
type Stream = { url: string; kind: string; from?: string };
const streams = new Map<number, Stream[]>();
// kept in storage.session (E5): a paused video lets the worker sleep, and the tab's badge still says "1"
const saveStreams = () =>
  session.set({ streams: Object.fromEntries(streams) }).catch(() => {});
const streamsLoaded = session
  .get("streams")
  .then((s) => {
    for (const [k, v] of Object.entries(
      (s.streams ?? {}) as Record<string, Stream[]>,
    ))
      if (!streams.has(+k) && Array.isArray(v)) streams.set(+k, v);
  })
  .catch(() => {});
const players = new Map<number, number>();
const top = new Map<number, string>(); // tab -> the page it shows
// the video button and stream detection are on everywhere (owner 2026-12-14, IDM parity) except the sites the user
// turned off in the popup ("videoOff"; the old opt-in list "videoSites" is no longer read)
let videoOff = new Set<string>();
const loadVideoOff = () =>
  chrome.storage.local
    .get("videoOff")
    .then(
      (v) =>
        (videoOff = new Set(
          Array.isArray(v.videoOff) ? (v.videoOff as string[]) : [],
        )),
    );
const videoReady = loadVideoOff();
chrome.storage.onChanged.addListener((c) => {
  if (c.videoOff) void loadVideoOff();
});
const videoOn = (page: string) =>
  !videoOff.has(hostOf(page)) && !onYouTube(page);
const badge = (tabId: number) => {
  const n = (players.get(tabId) ?? 0) + (streams.get(tabId)?.length ?? 0);
  // a tab's text overrides the global one: the not-connected "!" wins over a stream count
  const text = lastError
    ? "!"
    : n > 0
      ? String(Math.min(n, 99))
      : notice
        ? "↓"
        : "";
  void chrome.action.setBadgeText({ tabId, text }).catch(() => {});
};
chrome.webRequest.onBeforeRequest.addListener(
  (d) => {
    if (d.tabId < 0) return undefined;
    if (d.type === "main_frame") {
      if (streams.delete(d.tabId)) void saveStreams(); // a new page: its streams start over
      badge(d.tabId);
      top.set(d.tabId, d.url); // each redirect hop fires again: the last one is the page the tab shows
      return undefined;
    }
    if (d.method !== "GET" || leaving(d)) return undefined;
    let path = "";
    try {
      path = new URL(d.url).pathname;
    } catch {
      return undefined;
    }
    const m = path.match(MANIFEST);
    if (m) offer(d.tabId, d.url, m[1], ...pageOf(d));
    return undefined;
  },
  {
    urls: ["http://*/*", "https://*/*"],
    types: ["main_frame", "media", "xmlhttprequest", "other"],
  },
);
// the site is the TAB's page (what the user turned on in the popup), not the frame that asked: players are often
// iframes from another host (a news site embedding a CDN player). The frame is the fallback after a worker restart.
const pageOf = (d: { tabId: number; initiator?: string }): [string, string] => {
  const frame =
    (d as { documentUrl?: string }).documentUrl ?? d.initiator ?? "";
  return [top.get(d.tabId) ?? frame, frame];
};
// a late answer to the page the tab is leaving (Chrome tells): its media must not join the next page's list
const leaving = (d: object) =>
  (d as { documentLifecycle?: string }).documentLifecycle ===
  "pending_deletion";
function offer(
  tabId: number,
  url: string,
  kind: string,
  page: string,
  frame: string,
) {
  kind = kind.toLowerCase(); // MASTER.M3U8
  if (!videoOn(page) || onYouTube(frame) || onYouTube(url) || url.length > 8192)
    return;
  const list = streams.get(tabId) ?? [];
  if (list.some((s) => s.url === url)) return;
  // full: a playlist (the whole video, every quality) takes the place of the oldest single file
  const manifest = kind === "m3u8" || kind === "mpd";
  const old =
    list.length >= 20 && manifest
      ? list.findIndex((s) => s.kind !== "m3u8" && s.kind !== "mpd")
      : -1;
  if (old >= 0) list.splice(old, 1);
  if (list.length >= 20) return;
  const from = playedOn(page, frame);
  list.push({ url, kind, ...(from ? { from } : {}) });
  streams.set(tabId, list);
  void saveStreams();
  badge(tabId);
}
chrome.webRequest.onHeadersReceived.addListener(
  (d) => {
    if (d.tabId < 0 || leaving(d)) return undefined;
    const h = (n: string) =>
      d.responseHeaders?.find((x) => x.name.toLowerCase() === n)?.value ?? "";
    const kind = classify(
      d.url,
      d.statusCode,
      d.method,
      h("content-type"),
      wholeSize(d.statusCode, h),
      policy?.min_kb ?? 1024,
    );
    if (kind) offer(d.tabId, d.url, kind, ...pageOf(d));
    return undefined;
  },
  {
    urls: ["http://*/*", "https://*/*"],
    types: ["media", "xmlhttprequest", "other"],
  },
  ["responseHeaders"],
);
// a form answered with a page, sent on to another address with GET, or failed: no download is its answer any more
function answered(rid: string) {
  rememberPost(rid);
  for (const [k, l] of forms)
    forms.set(
      k,
      l.filter((x) => x.rid !== rid),
    );
}
chrome.webRequest.onErrorOccurred.addListener(
  (d) => {
    // "aborted" is also what a browser may call a page load that became a download
    if (d.tabId < 0 || /ABORT/i.test(d.error)) return;
    if (d.method === "GET") seen.get(d.url)?.gets?.delete(d.requestId);
    else answered(d.requestId);
  },
  {
    urls: ["http://*/*", "https://*/*"],
    types: ["main_frame", "sub_frame", "other"],
  },
);
chrome.webRequest.onHeadersReceived.addListener(
  (d) => {
    if (d.tabId < 0) return undefined;
    const h = (n: string) =>
      d.responseHeaders?.find((x) => x.name.toLowerCase() === n)?.value ?? "";
    const sentOn = d.statusCode >= 300 && d.statusCode < 400; // 307 and 308 send the form again: not done
    const page =
      !sentOn &&
      /^(text\/html|application\/xhtml\+xml)\b/i.test(h("content-type")) &&
      !/attachment/i.test(h("content-disposition"));
    if (d.method === "GET") {
      const gets = seen.get(d.url)?.gets;
      if (page || sentOn) gets?.delete(d.requestId);
      else if (gets?.has(d.requestId)) gets.set(d.requestId, true);
      return undefined;
    }
    if (!page && ![301, 302, 303].includes(d.statusCode)) return undefined;
    answered(d.requestId);
    return undefined;
  },
  {
    urls: ["http://*/*", "https://*/*"],
    types: ["main_frame", "sub_frame", "other"],
  },
  ["responseHeaders"],
);
chrome.tabs.onRemoved.addListener((id) => {
  if (streams.delete(id)) void saveStreams();
  players.delete(id);
  top.delete(id);
});
chrome.tabs.onUpdated.addListener((id, info) => {
  if (info.url) top.set(id, info.url);
});

chrome.runtime.onMessage.addListener((m, sender, reply) => {
  if (sender.id !== chrome.runtime.id) return;
  if (m?.t === "vhover") {
    // a frame asks whether to show the video button: GDM connected and allowing it, and not turned off for the
    // TAB's site (an embedded player follows the page it is on)
    const page =
      (sender.tab?.id != null ? top.get(sender.tab.id) : undefined) ??
      sender.tab?.url ??
      sender.url ??
      "";
    void Promise.all([hello(false, true), videoReady]).then(
      ([p]) =>
        reply({ on: !!p?.video && /^https?:/i.test(page) && videoOn(page) }),
      () => reply({ on: false }),
    );
    return true;
  }
  if (m?.t === "selok" || m?.t === "sel") {
    // the selection button: GDM connected, catching not paused, this site not turned off ("don't catch on this
    // site"), not YouTube; asked when the button would show and again on its click
    const page = sender.tab?.url ?? sender.url ?? "";
    const allowed = Promise.all([
      hello(false, m.t === "selok"),
      localSkip(),
    ]).then(
      ([p, { paused, sites }]) =>
        !!p &&
        !paused &&
        /^https?:/i.test(page) &&
        !sites.includes(hostOf(page)) &&
        !onYouTube(page),
    );
    if (m.t === "selok") {
      void allowed.then(
        (on) => reply({ on }),
        () => reply({ on: false }),
      );
      return true;
    }
    if (Array.isArray(m.urls)) {
      void allowed.then(async (on) => {
        const ref =
          sender.url && /^https?:/i.test(sender.url) ? sender.url : page; // the selection's own frame
        if (on)
          await sendLinks(
            pageLinks(m.urls as unknown[]),
            ref,
            await storeOf(sender.tab),
            sender.tab?.incognito,
          );
      });
    }
  }
  // a click on an ftp:// link: taken under the selection button's rules (and catching on); the bypass key leaves it
  // to the browser. "ftpok" is asked before the click, "ftp" is the click.
  const ftpPage = sender.tab?.url ?? sender.url ?? "";
  const ftpOn = () =>
    Promise.all([hello(false, true), localSkip()]).then(
      ([p, { paused, sites }]) => ({
        p,
        on:
          !!p &&
          p.enabled &&
          !paused &&
          /^https?:/i.test(ftpPage) &&
          !sites.includes(hostOf(ftpPage)) &&
          !onYouTube(ftpPage),
      }),
    );
  if (m?.t === "ftpok") {
    void ftpOn().then(
      ({ p, on }) => reply({ on, bypass: p?.bypass ?? null }),
      () => reply({ on: false }),
    );
    return true;
  }
  if (
    m?.t === "ftp" &&
    typeof m.url === "string" &&
    /^ftps?:\/\//i.test(m.url) &&
    m.url.length <= 8192
  ) {
    const page = ftpPage;
    void ftpOn()
      .then(async ({ p, on: allowed }) => {
        const on = allowed && !(m.key && m.key === p?.bypass);
        // taken = GDM said yes (an older GDM refuses ftp links: the browser keeps the click). No cookie for FTP.
        const ref =
          sender.url && /^https?:/i.test(sender.url) ? sender.url : page;
        const r = on
          ? await sendCompat({
              t: "links",
              urls: [m.url],
              referrer: ref,
              cookie: null,
              ua: navigator.userAgent,
            })
          : null;
        reply({
          taken: !!r?.ok && Number(r.count ?? 0) + Number(r.known ?? 0) > 0,
        });
      })
      .catch(() => reply({ taken: false }));
    return true;
  }
  if (m?.t === "videos" && sender.tab?.id != null && typeof m.n === "number") {
    players.set(sender.tab.id, m.n);
    badge(sender.tab.id);
  }
  // popup "Use this browser's proxy in GDM" (IDM's "get from browser"): only the popup (no tab) may ask; GDM shows
  // what it got and applies it only on the user's [Use it] there
  if (m?.t === "proxy" && !sender.tab && sender.id === chrome.runtime.id) {
    void (async () => {
      const got = await chrome.proxy?.settings.get({}).catch(() => null);
      const p = proxyMsg(got?.value);
      if (typeof p === "string") return reply({ why: p });
      const r = await send({ t: "proxy", ...p });
      reply(r?.ok ? { ok: true } : { why: "offline" });
    })();
    return true;
  }
  if (
    m?.t === "video" &&
    typeof m.page === "string" &&
    /^https?:/i.test(m.page) &&
    m.page.length <= 8192 &&
    !onYouTube(m.page)
  ) {
    // GDM opens its own quality flow (yt-dlp in the app, D10); the page's own cookie lets members-only and
    // age-checked videos work. A GDM older than v2 refuses the field, so it gets the message without it
    const page = m.page as string;
    void (async () => {
      // from a page's button (not the popup's stream list): the switch may have been turned off since that page
      // asked (another tab of the site, or GDM's Settings), so ask again here where every click passes
      if (sender.tab?.id != null) {
        const tabPage = top.get(sender.tab.id) ?? sender.tab.url ?? "";
        const [p] = await Promise.all([hello(), videoReady]);
        if (!p?.video || !videoOn(tabPage)) return;
      }
      const priv = (sender.tab ?? m).incognito === true;
      const got = await cookieFor(
        page,
        // the popup has no tab of its own: it says whether its window is private
        await storeOf(sender.tab ?? { incognito: m.incognito === true }),
      );
      const cookie = got && got.length <= 16 * 1024 ? { cookie: got } : {};
      // a stream or a media file, not a page: the page that plays it goes along (its server may refuse it without),
      // and that page's title names the file (IDM parity), where the address only says "master.m3u8"
      const tab =
        sender.tab ??
        (typeof m.tab === "number"
          ? await chrome.tabs.get(m.tab).catch(() => undefined)
          : undefined);
      await streamsLoaded; // the worker may have slept since the popup listed it
      const from = sender.tab
        ? playedOn(sender.tab.url ?? "", sender.url ?? "")
        : (streams.get(m.tab) ?? []).find((s) => s.url === page)?.from;
      const title = titleOf(tab?.title);
      const media =
        m.media === true
          ? { ...(from ? { referrer: from } : {}), ...(title ? { title } : {}) }
          : {};
      const r = await send({
        t: "video",
        page,
        ...cookie,
        ...media,
        ua: navigator.userAgent,
        ...(priv ? { private: true } : {}),
      });
      // an older GDM refuses what it does not know (a private window's never goes without its mark)
      if (
        !priv &&
        r?.error === "rejected" &&
        (await send({ t: "video", page, ...cookie }))?.error === "rejected" &&
        cookie.cookie
      )
        await send({ t: "video", page });
    })();
  }
});

// ---- popup ----
chrome.runtime.onMessage.addListener((m, sender, reply) => {
  if (sender.id !== chrome.runtime.id || m?.t !== "popup") return;
  void (async () => {
    const p = await hello(true);
    const st = p ? await send({ t: "status" }) : null;
    await Promise.all([loaded, streamsLoaded]);
    notice = false; // seen: the popup lists them
    void save();
    void badges();
    reply({
      connected: !!p,
      error: lastError,
      policy: p,
      status: st,
      went: went.filter((w) => !w.private || m.incognito === true),
      streams: typeof m.tab === "number" ? (streams.get(m.tab) ?? []) : [],
    });
  })();
  return true;
});
