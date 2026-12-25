// SPDX-License-Identifier: RPL-1.5
// The extension's catch decision and onCreated state machine, without a browser: background.ts runs in a node vm
// with a fake `chrome` (timers 100x faster). node tests/ext-catch.mjs
import fs from "node:fs";
import vm from "node:vm";
import { URLSearchParams } from "node:url";
import { TextEncoder } from "node:util";
import { btoa } from "node:buffer";
import { webcrypto } from "node:crypto";
import ts from "typescript";

const src = fs.readFileSync(
  new URL("../extension/src/background.ts", import.meta.url),
  "utf8",
);
const js = ts
  .transpileModule(src, {
    compilerOptions: {
      target: ts.ScriptTarget.ES2022,
      module: ts.ModuleKind.None,
    },
  })
  .outputText.replace(/^export \{\};\s*$/m, "");
let fails = 0;
const check = (ok, what) => {
  console.log(`${ok ? "PASS" : "FAIL"} ${what}`);
  if (!ok) fails++;
};
const tick = (ms = 30) => new Promise((r) => setTimeout(r, ms));
const POL = {
  enabled: true,
  exts: ["zip", "exe"],
  min_kb: 100,
  skip: [],
  force: "ctrl",
  bypass: "alt",
};

/** answer(msg, n) gives GDM's reply to the n-th message of that type (undefined = never answers) */
function world({
  answer = () => ({ ok: true }),
  session = {},
  local = {},
  pauseFails = false,
  resumeFails = false,
  resumeStuck = false,
  pol = POL,
  up = () => true,
} = {}) {
  const st = {}; // id -> state the fake browser reports
  const items = {};
  const log = [];
  const msgs = [];
  const ev = () => ({
    fns: [],
    addListener(f) {
      this.fns.push(f);
    },
  });
  const count = {};
  const ok = () => Promise.resolve();
  const chrome = {
    runtime: {
      id: "me",
      getManifest: () => ({ version: "1" }),
      sendNativeMessage: (_h, m) => {
        log.push(
          m.t === "handoff"
            ? `handoff:${m.hid}`
            : m.quiet
              ? `${m.t}:quiet`
              : m.t,
        );
        msgs.push(m);
        count[m.t] = (count[m.t] ?? 0) + 1;
        const r =
          m.t === "hello"
            ? up(m)
              ? { ok: true, catch: pol }
              : { ok: false, error: "offline" }
            : answer(m, count[m.t]);
        return r === undefined ? new Promise(() => {}) : Promise.resolve(r);
      },
      onMessage: ev(),
      onInstalled: ev(),
      onStartup: ev(),
    },
    storage: {
      local: {
        get: async () => ({ ...local }),
        set: async (v) => Object.assign(local, v),
      },
      session: {
        get: async () => ({ ...session }),
        set: async (v) => Object.assign(session, v),
      },
      onChanged: ev(),
    },
    action: { setBadgeText: (b) => (log.push(`badge:${b.text}`), ok()) },
    tabs: { query: async () => [], onRemoved: ev(), onUpdated: ev() },
    webRequest: {
      onBeforeRequest: ev(),
      onBeforeSendHeaders: ev(),
      onHeadersReceived: ev(),
      onErrorOccurred: ev(),
    },
    contextMenus: { onClicked: ev(), removeAll() {}, create() {} },
    cookies: { getAll: async () => [] },
    i18n: { getMessage: (k) => k },
    downloads: {
      onCreated: ev(),
      onDeterminingFilename: ev(),
      search: async ({ id }) => [
        { ...items[id], id, ...(st[id] ?? { state: "in_progress" }) },
      ],
      pause: (id) => (
        log.push(`pause:${id}`),
        pauseFails ? Promise.reject(new Error("done")) : ok()
      ),
      resume: (id) => (
        log.push(`resume:${id}`),
        (st[id] = resumeFails
          ? { state: "interrupted", canResume: false }
          : resumeStuck
            ? { state: "in_progress", paused: true }
            : { state: "in_progress" }),
        ok()
      ),
      cancel: (id) => (
        log.push(`cancel:${id}`),
        (st[id] = { state: "interrupted" }),
        ok()
      ),
      download: async (o) => (log.push(`download:${o.url}`), 99),
      erase: (q) => (log.push(`erase:${q.id}`), ok()),
    },
  };
  const ctx = vm.createContext({
    chrome,
    navigator: { userAgent: "UA" },
    crypto: webcrypto,
    URL,
    URLSearchParams,
    TextEncoder,
    btoa,
    console,
    setTimeout: (f, ms) => setTimeout(f, (ms ?? 0) / 100),
    BUILD: "chrome",
  });
  vm.runInContext(js, ctx);
  const click = (url, key = null) =>
    chrome.runtime.onMessage.fns[0]({ t: "click", url, key }, { id: "me" });
  const net = (url, method) =>
    chrome.webRequest.onBeforeRequest.fns[0]({
      tabId: 1,
      url,
      method,
      type: "main_frame",
      requestId: "r" + Math.random(),
    });
  // a form sent by the page: its body as Chromium gives it (formData or raw), then its Content-Type
  const form = (
    url,
    requestBody,
    ctype,
    initiator = "https://h.test",
    type = "main_frame",
  ) => {
    const requestId = "f" + Math.random();
    chrome.webRequest.onBeforeRequest.fns[0]({
      tabId: 1,
      url,
      method: "POST",
      type,
      requestId,
      requestBody,
      initiator,
    });
    chrome.webRequest.onBeforeSendHeaders.fns[0]({
      tabId: 1,
      url,
      method: "POST",
      requestId,
      requestHeaders: [{ name: "Content-Type", value: ctype }],
    });
    return requestId;
  };
  const create = (it) => chrome.downloads.onCreated.fns[0]((items[it.id] = it));
  // Chromium's question "what name?": the download cannot finish before the answer
  const name = (it) =>
    chrome.downloads.onDeterminingFilename.fns[0](it, () =>
      log.push(`named:${it.id}`),
    );
  return {
    ctx,
    log,
    msgs,
    session,
    local,
    click,
    net,
    form,
    create,
    name,
    items,
    chrome,
  };
}
const dl = (o) => ({
  id: 1,
  url: "https://h.test/f/a.zip",
  finalUrl: "",
  filename: "a.zip",
  referrer: "",
  mime: "application/zip",
  fileSize: 0,
  totalBytes: 0,
  state: "in_progress",
  incognito: false,
  ...o,
});

// ---- the browser's proxy for GDM (IDM's "get from browser") ----
{
  const p = world().ctx.proxyMsg;
  const eq = (a, b) => JSON.stringify(a) === JSON.stringify(b);
  check(
    eq(
      p({
        mode: "fixed_servers",
        rules: {
          singleProxy: { scheme: "http", host: "127.0.0.1", port: 8080 },
          bypassList: ["<local>", ".corp.example", "10.0.0.0/8", "http://x"],
        },
      }),
      {
        mode: "manual",
        http: "127.0.0.1:8080",
        socks: "",
        bypass: ["<local>", "*.corp.example"],
      },
    ),
    "fixed HTTP proxy: host:port, bypass in GDM's form (CIDR and scheme rules left out)",
  );
  check(
    eq(
      p({
        mode: "fixed_servers",
        rules: {
          proxyForHttp: { scheme: "http", host: "a", port: 1 },
          proxyForHttps: { scheme: "socks5", host: "::1" },
        },
      }),
      { mode: "manual", http: "", socks: "[::1]:1080", bypass: [] },
    ),
    "per-scheme rules: the HTTPS one wins; SOCKS5 default port, IPv6 in brackets",
  );
  check(
    p({ mode: "system" }).mode === "system",
    "the browser follows Windows: GDM's System",
  );
  check(
    p({ mode: "direct" }) === "direct" && p(undefined) === "direct",
    "no proxy: said so",
  );
  check(
    p({ mode: "pac_script", pacScript: { url: "http://x/p.pac" } }) === "pac" &&
      p({ mode: "auto_detect" }) === "pac",
    "a script decides: GDM is not given a guess",
  );
  check(
    p({
      mode: "fixed_servers",
      rules: { singleProxy: { scheme: "https", host: "p" } },
    }) === "unsupported",
    "HTTPS-to-proxy: GDM has no such route",
  );
  check(
    p({
      mode: "fixed_servers",
      rules: { singleProxy: { scheme: "http", host: "a b/c" } },
    }) === "unsupported",
    "a host with odd characters is refused",
  );
}

// ---- decide(): "" = catch, else the reason ----
{
  const w = world();
  const d = (o) => w.ctx.decide(dl(o));
  check(
    (await d({})) === "",
    "listed type, method never seen: treated as a GET and caught",
  );
  w.net("https://h.test/p", "POST");
  check(
    (await d({
      url: "https://h.test/p",
      finalUrl: "https://h.test/p",
      filename: "p.zip",
    })) === "post",
    "a POST that serves the file: left to the browser",
  );
  w.net("https://cdn.test/f.zip", "GET");
  check(
    (await d({
      url: "https://h.test/p",
      finalUrl: "https://cdn.test/f.zip",
    })) === "",
    "POST form redirected to a GET file: the final URL decides, caught",
  );
  // council 2026-12-23: a slow form answer outlives the worker; the restarted worker still knows it was a POST
  w.net("https://h.test/report", "POST");
  await tick();
  const w2 = world({ session: w.session });
  const d2 = (o) => w2.ctx.decide(dl(o));
  check(
    (await d2({
      url: "https://h.test/report",
      finalUrl: "https://h.test/report",
      filename: "r.zip",
    })) === "post",
    "POST seen before a worker restart: still left to the browser",
  );
  check(
    (await d2({ url: "https://h.test/f/b.zip", filename: "b.zip" })) === "",
    "nothing seen at all: still a GET link, caught",
  );
  w2.net("https://h.test/report", "GET");
  check(
    (await d2({
      url: "https://h.test/report",
      finalUrl: "https://h.test/report",
      filename: "r.zip",
    })) === "post",
    "the form's page opened again while its slow report is made: the report may be the form's, the browser keeps it",
  );
  w2.net("https://cdn.test/r.zip", "GET");
  check(
    (await d2({
      url: "https://h.test/report",
      finalUrl: "https://cdn.test/r.zip",
      filename: "r.zip",
    })) === "",
    "a form that led to another address, asked for with GET: caught",
  );
  check(
    Object.values(w.session.posts ?? {})
      .map((v) => v[0])
      .sort()
      .join() === "https://h.test/p,https://h.test/report" &&
      Object.values(w.session.posts).every(
        (v) => v.length === 2 && typeof v[1] === "number",
      ),
    "only addresses and times are kept: " + JSON.stringify(w.session.posts),
  );
  check(
    (await d({ filename: "blob", mime: "application/octet-stream" })) === "",
    "no extension + octet-stream, size unknown: caught",
  );
  check(
    (await d({
      filename: "blob",
      mime: "application/octet-stream",
      totalBytes: 50 * 1024,
    })) === "small",
    "no extension + octet-stream below the minimum: not caught",
  );
  check(
    (await d({ filename: "page", mime: "text/html" })) === "type",
    "no extension + text/html: not caught",
  );
  check(
    (await d({
      filename: "download.php",
      mime: "application/x-msdownload",
    })) === "",
    "script name + binary mime: caught",
  );
  check(
    (await d({ filename: "doc.pdf", mime: "application/pdf" })) === "type",
    "a known type not in the list: still not caught",
  );
  check(
    (await d({ filename: "x.zip", totalBytes: 10 })) === "small",
    "listed type below the minimum: not caught",
  );
  check(
    (await d({ url: "blob:https://h.test/1" })) === "local",
    "blob: left to the browser (shown)",
  );
  w.click("https://h.test/f/k.pdf", "ctrl");
  check(
    (await d({
      url: "https://h.test/f/k.pdf",
      filename: "k.pdf",
      mime: "application/pdf",
    })) === "",
    "Ctrl click forces an unlisted type",
  );
  w.click("https://h.test/f/alt.zip", "alt");
  check(
    (await d({ url: "https://h.test/f/alt.zip" })) === "bypass",
    "Alt click: browser",
  );
}

// ---- catch mode "all" (the default since v2): every file, never a page ----
{
  const w = world({ pol: { ...POL, mode: "all" } });
  const d = (o) => w.ctx.decide(dl(o));
  for (const [f, mime] of [
    [
      "report.docx",
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    ],
    ["photo.png", "image/png"],
    ["linux.torrent", "application/x-bittorrent"],
    ["model.gguf", "application/octet-stream"],
    ["w.safetensors", ""],
    ["nb.ipynb", "application/x-ipynb+json"],
    ["data.csv", "text/csv"],
  ])
    check(
      (await d({ filename: f, mime })) === "",
      `every file: unlisted ${f} caught`,
    );
  check(
    (await d({ filename: "blob", mime: "application/octet-stream" })) === "",
    "no extension + octet-stream: caught",
  );
  check(
    (await d({ filename: "download.php", mime: "application/zip" })) === "",
    "script name + a file type: caught",
  );
  for (const [f, mime] of [
    ["page.html", "text/html"],
    ["page", "text/html; charset=utf-8"],
    ["download.php", "text/html"],
    ["app.js", "text/javascript"],
    ["site.css", "text/css"],
    ["api", "application/json"],
    ["feed", "application/rss+xml"],
    ["x.xhtml", "application/xhtml+xml"],
    ["data.json", ""],
    ["x.zip", "text/html"],
  ])
    check(
      (await d({ filename: f, mime })) === "type",
      `a page or page resource is not caught: ${f} (${mime || "no mime"})`,
    );
  check(
    (await d({
      filename: "big.iso",
      mime: "application/octet-stream",
      totalBytes: 50 * 1024,
    })) === "small",
    "below the minimum size: not caught",
  );
  check(
    (await d({ url: "data:application/zip;base64,AA", filename: "a.zip" })) ===
      "local",
    "data: left to the browser",
  );
  check(
    (await d({
      url: "blob:https://h.test/1",
      filename: "a.png",
      mime: "image/png",
    })) === "local",
    "blob: left to the browser",
  );
  check(
    (await d({ incognito: true })) === (await d({})),
    "a private window the user let the extension into: caught like any other (IDM)",
  );
  // M-07 (Chrome build): YouTube, its embedded player, short links and media hosts never reach GDM
  for (const u of [
    "https://r3---sn-x.googlevideo.com/videoplayback?id=1",
    "https://www.youtube.com/x.zip",
    "https://youtu.be/abc",
    "https://www.youtube-nocookie.com/embed/x",
  ])
    check(
      (await d({ url: u, filename: "v.mp4", mime: "video/mp4" })) === "other",
      `M-07: ${new URL(u).host} left to the browser`,
    );
  check(
    (await d({
      url: "https://cdn.h.test/v.mp4",
      referrer: "https://www.youtube.com/watch?v=1",
      filename: "v.mp4",
      mime: "video/mp4",
    })) === "other",
    "M-07: a file whose page is YouTube left to the browser",
  );
  check(
    (await d({
      url: "https://notyoutube.com/v.mp4",
      filename: "v.mp4",
      mime: "video/mp4",
    })) === "",
    "M-07 matches hosts, not look-alikes: notyoutube.com caught",
  );
  w.click("https://h.test/f/alt.png", "alt");
  check(
    (await d({
      url: "https://h.test/f/alt.png",
      filename: "alt.png",
      mime: "image/png",
    })) === "bypass",
    "bypass key: browser",
  );
  w.click("https://h.test/f/page.html", "ctrl");
  check(
    (await d({
      url: "https://h.test/f/page.html",
      filename: "page.html",
      mime: "text/html",
    })) === "",
    "force key catches even a page",
  );
  const ws = world({ pol: { ...POL, mode: "all", skip: ["h.test/f/*"] } });
  check(
    (await ws.ctx.decide(dl({ filename: "a.png", mime: "image/png" }))) ===
      "skip",
    "GDM's excepted site: not caught",
  );
  const wl = world({ pol: { ...POL, mode: "list" } });
  check(
    (await wl.ctx.decide(dl({ filename: "a.png", mime: "image/png" }))) ===
      "type",
    "mode list keeps IDM's listed-types-only behaviour",
  );
}
{
  const w = world({ pol: { ...POL, mode: "all" } });
  await w.ctx.hello();
  await w.create(
    dl({
      id: 2,
      url: "https://h.test/f/photo.png",
      filename: "/dl/photo.png",
      mime: "image/png",
    }),
  );
  await w.create(
    dl({
      id: 3,
      url: "https://h.test/p.html",
      filename: "/dl/p.html",
      mime: "text/html",
    }),
  );
  await w.create(
    dl({ id: 4, url: "https://h.test/view.html?f=x", filename: "", mime: "" }),
  );
  check(
    w.log.includes("pause:2") && w.log.some((x) => x.startsWith("handoff")),
    `mode all: an unlisted image is paused and handed to GDM (${w.log.join(" ")})`,
  );
  check(
    !w.log.includes("pause:3"),
    "mode all: the browser's own .html name is left without a pause",
  );
  check(
    w.log.includes("pause:4"),
    "mode all: before the browser names it, a URL ending in .html is not judged",
  );
}

// ---- onCreated ----
{
  const w = world();
  await w.create(dl({}));
  const L = w.log;
  check(
    L[0] === "pause:1" &&
      L.indexOf("pause:1") < L.findIndex((x) => x.startsWith("handoff")),
    `paused before GDM is asked (${L.join(" ")})`,
  );
  check(
    L.includes("cancel:1") && L.includes("erase:1") && !L.includes("resume:1"),
    "GDM acked: cancelled and erased, never resumed",
  );
  check(
    JSON.stringify(w.session.handled) === "[1]" &&
      JSON.stringify(w.session.holding) === "[]",
    "handled kept in storage.session, nothing left held",
  );
  await w.create(dl({}));
  check(
    L.filter((x) => x === "pause:1").length === 1,
    "the same id is never handled twice",
  );

  const w2 = world({ session: { ...w.session } });
  await w2.create(dl({}));
  check(
    w2.log.every((x) => !x.startsWith("pause") && !x.startsWith("handoff")),
    "a restarted worker does not handle it again",
  );
}
{
  const w = world({
    answer: (m) =>
      m.t === "handoff" ? { ok: false, error: "nope" } : { ok: true },
  });
  await w.create(dl({}));
  check(
    w.log.includes("resume:1") &&
      w.session.went?.[0]?.why === "refused" &&
      w.log.includes("badge:↓"),
    "GDM refused: resumed, reason listed, badge set",
  );
}
{
  const w = world({
    answer: (m, n) =>
      m.t === "handoff" ? (n === 1 ? undefined : { ok: true }) : { ok: true },
  });
  await w.create(dl({}));
  const hs = w.log.filter((x) => x.startsWith("handoff"));
  const h2 = w.log.lastIndexOf(hs[1]);
  check(
    hs.length === 2 &&
      hs[0] === hs[1] &&
      w.log.lastIndexOf("hello", h2) > w.log.indexOf(hs[0]),
    `no answer: fresh hello, retried once with the same hid (${w.log.join(" ")})`,
  );
  check(
    w.log.includes("cancel:1") && !w.log.includes("resume:1"),
    "retry acked: browser copy cancelled",
  );
}
{
  const w = world({
    answer: (m) => (m.t === "handoff" ? undefined : { ok: true }),
  });
  await w.create(dl({}));
  check(
    w.log.filter((x) => x.startsWith("handoff")).length === 2 &&
      w.log.includes("resume:1") &&
      w.log.includes("dup") &&
      w.session.went?.[0]?.why === "noanswer",
    "never answered: resumed, dup sent, reason listed",
  );
}
{
  const w = world({ pauseFails: true });
  await w.create(dl({}));
  check(
    !w.log.some((x) => x.startsWith("handoff")) &&
      w.session.went?.[0]?.why === "done",
    "already finished (pause fails): left to the browser, reason listed",
  );
}
{
  const w = world();
  w.click("https://h.test/f/a.zip", "alt");
  await w.create(dl({}));
  check(
    !w.log.some((x) => x.startsWith("pause")) && !w.session.went?.length,
    "Alt click: never paused, not listed (the user's choice)",
  );
}
{
  const w = world();
  await w.ctx.hello(); // a fresh policy is known
  await w.create(dl({ id: 2, totalBytes: 10 }));
  await w.create(
    dl({
      id: 3,
      url: "https://h.test/f/doc.pdf",
      filename: "/dl/doc.pdf",
      mime: "application/pdf",
    }),
  );
  await w.create(
    dl({ id: 4, url: "https://h.test/get.php?f=1", filename: "", mime: "" }),
  );
  await w.create(
    dl({
      id: 5,
      url: "https://h.test/view.html?f=x.zip",
      filename: "",
      mime: "",
    }),
  );
  check(
    !w.log.includes("pause:2") &&
      !w.log.includes("pause:3") &&
      !w.session.went?.length,
    `fresh policy: small or unlisted type left to the browser without a pause, silently (${w.log.join(" ")})`,
  );
  check(
    w.log.includes("pause:4"),
    "a script name may still be a file: paused and GDM asked",
  );
  check(
    w.log.includes("pause:5"),
    "no browser name yet: a URL ending in .html may be a zip, so it is paused, not judged by the URL",
  );
}
{
  const w = world({
    resumeFails: true,
    answer: (m) => (m.t === "handoff" ? { ok: false } : { ok: true }),
  });
  await w.create(dl({}));
  check(
    w.log.includes("download:https://h.test/f/a.zip") &&
      w.session.went?.[0]?.why === "restarted",
    `resume failed on a GET: restarted in the browser, listed (${w.log.join(" ")})`,
  );
  await w.create(dl({ id: 99 }));
  check(
    !w.log.includes("pause:99") && w.session.went.length === 1,
    "the restarted download is left to the browser silently",
  );
}
{
  const w = world({
    resumeStuck: true,
    answer: (m) => (m.t === "handoff" ? { ok: false } : { ok: true }),
  });
  await w.create(dl({}));
  check(
    w.log.includes("download:https://h.test/f/a.zip") &&
      w.session.went?.[0]?.why === "restarted",
    `resume left it paused: restarted in the browser, never stranded (${w.log.join(" ")})`,
  );
}
{
  let w;
  w = world({
    resumeFails: true,
    answer: (m) =>
      m.t === "handoff"
        ? (w.net("https://h.test/f/a.zip", "POST"), { ok: false })
        : { ok: true },
  });
  await w.create(dl({}));
  check(
    !w.log.some((x) => x.startsWith("download")) &&
      w.session.went?.[0]?.why === "lost-resume",
    "resume failed on a POST: never replayed, the user is told (lost-resume)",
  );
}
{
  const w = world({ session: { holding: [7] } });
  await tick();
  check(
    w.log.includes("resume:7") && JSON.stringify(w.session.holding) === "[]",
    "a worker that died holding a download resumes it on start",
  );
}

{
  // a small file on a fast line must not finish before GDM decides (Edge, worker asleep: 15 of 15 were lost)
  let reply;
  const w = world({
    answer: (m) =>
      m.t === "handoff" ? new Promise((r) => (reply = r)) : { ok: true },
  });
  const done = w.create(dl({ filename: "" }));
  const held = w.name(dl({ filename: "a.zip" }));
  await tick();
  check(
    held === true && reply && !w.log.includes("named:1"),
    `the name is held while GDM decides, and GDM gets it (${w.log.join(" ")})`,
  );
  reply({ ok: true });
  await done;
  check(
    w.log.indexOf("cancel:1") > 0 &&
      w.log.indexOf("cancel:1") < w.log.indexOf("named:1"),
    `GDM has it: cancelled before the name is let go (${w.log.join(" ")})`,
  );
}
{
  const w = world();
  w.click("https://h.test/f/a.zip", "alt");
  const done = w.create(dl({ filename: "" }));
  w.name(dl({}));
  await done;
  await tick();
  check(
    w.log.includes("named:1") && w.name(dl({})) === undefined,
    "left to the browser: the name is answered at once, and never held again",
  );
}
{
  const w = world({ session: { holding: [7, 8] } });
  w.items[7] = dl({ id: 7, filename: "" });
  w.items[8] = dl({ id: 8, url: "https://h.test/f/b.zip" });
  await tick(60);
  check(
    w.log.filter((x) => x.startsWith("download:")).join() ===
      "download:https://h.test/f/a.zip" &&
      w.log.includes("cancel:7") &&
      !w.log.includes("cancel:8"),
    `a worker that died holding a name: that download starts again, a named one just goes on (${w.log.join(" ")})`,
  );
}
{
  const w = world({
    session: {
      holding: [7],
      posts: { r1: ["https://h.test/f/a.zip", Date.now()] },
    },
  });
  w.items[7] = dl({ id: 7, filename: "" });
  await tick(60);
  check(
    !w.log.some((x) => x.startsWith("download:") || x === "cancel:7") &&
      w.session.went?.[0]?.why === "lost-resume",
    `a worker that died holding a form's answer: never asked again with GET, the user is told (${w.log.join(" ")})`,
  );
}
{
  const w = world({ session: { holding: [7], heldForms: [7] } }); // the form's address has left storage.session posts
  w.items[7] = dl({ id: 7, filename: "" });
  await tick(60);
  check(
    !w.log.some((x) => x.startsWith("download:")) &&
      w.session.went?.[0]?.why === "lost-resume",
    "a held form's answer is known as one by its id, even when its address is no longer remembered",
  );
}

// E3: a page loading (video/selection button) or the browser starting asks quietly: the bridge does not start a
// GDM the user quit. A download still asks plainly (and so starts it), even right after a quiet "offline".
{
  const w = world({ up: (m) => !m.quiet });
  const on = await new Promise((r) =>
    w.chrome.runtime.onMessage.fns.forEach((f) =>
      f(
        { t: "vhover" },
        { id: "me", tab: { id: 1, url: "https://h.test/" } },
        r,
      ),
    ),
  );
  check(
    w.log[0] === "hello:quiet" &&
      on.on === false &&
      !w.log.some((x) => x.startsWith("badge:!")),
    `E3: a page load asks quietly, no "!" while GDM is quit (${w.log.join(" ")})`,
  );
  check(
    (await w.ctx.decide(dl({}))) === "" && w.log.includes("hello"),
    `E3: a download right after asks plainly and is caught (${w.log.join(" ")})`,
  );
  const v = world({ up: () => false });
  await new Promise((r) =>
    v.chrome.runtime.onMessage.fns.forEach((f) =>
      f(
        { t: "vhover" },
        { id: "me", tab: { id: 1, url: "https://h.test/" } },
        r,
      ),
    ),
  );
  await new Promise((r) =>
    v.chrome.runtime.onMessage.fns.forEach((f) =>
      f(
        { t: "vhover" },
        { id: "me", tab: { id: 1, url: "https://h.test/" } },
        r,
      ),
    ),
  );
  check(
    v.log.filter((x) => x === "hello:quiet").length === 1,
    `E3: quiet asks wait 5 s after "offline" (${v.log.join(" ")})`,
  );
  const o = world({ up: (m) => !m.quiet, answer: () => ({ ok: true }) });
  o.chrome.runtime.sendNativeMessage = ((f) => (h, m) =>
    m.quiet ? Promise.resolve({ ok: false, error: "rejected" }) : f(h, m))(
    o.chrome.runtime.sendNativeMessage,
  );
  check(
    !!(await o.ctx.hello(true, true)),
    "E3: a GDM before E3 refuses the field: asked again without it",
  );
}

// E5: a stream seen before the worker slept is still listed in the popup after it wakes
{
  const session = {};
  const w = world({ session });
  w.chrome.webRequest.onBeforeRequest.fns.forEach((f) =>
    f({
      tabId: 3,
      type: "media",
      method: "GET",
      url: "https://cdn.test/v/master.m3u8",
      documentUrl: "https://h.test/watch",
    }),
  );
  await tick();
  const v = world({ session });
  const r = await new Promise((res) =>
    v.chrome.runtime.onMessage.fns.forEach((f) =>
      f({ t: "popup", tab: 3 }, { id: "me" }, res),
    ),
  );
  check(
    r.streams?.[0]?.url === "https://cdn.test/v/master.m3u8",
    `E5: streams survive a worker restart (${JSON.stringify(r.streams)})`,
  );
}

// V1: what the popup lists from the network (IDM parity: a stream is known by its Content-Type, not only its name)
{
  const w = world();
  const c = (
    url,
    mime,
    size = null,
    status = 200,
    method = "GET",
    min = 1024,
  ) => w.ctx.classify(url, status, method, mime, size, min);
  const MB = 1024 * 1024;
  check(
    c("https://cdn.test/play?id=7", "application/vnd.apple.mpegurl") === "m3u8",
    "V1: HLS with no extension, known by its type",
  );
  check(
    c("https://cdn.test/play?id=7", "Application/X-MpegURL; charset=UTF-8") ===
      "m3u8",
    "V1: type with parameters and capitals",
  );
  check(
    c("https://cdn.test/watch", "application/dash+xml", 300) === "mpd",
    "V1: a tiny DASH manifest is listed (any size)",
  );
  check(
    c(
      "https://cdn.test/play?id=7",
      "application/vnd.apple.mpegurl",
      null,
      404,
    ) === "",
    "V1: an error answer is not listed",
  );
  check(
    c(
      "https://cdn.test/play?id=7",
      "application/vnd.apple.mpegurl",
      null,
      200,
      "POST",
    ) === "",
    "V1: a POST is not listed",
  );
  for (const [u, mime] of [
    ["https://cdn.test/s/seg-12.ts", "video/mp2t"],
    ["https://cdn.test/s/chunk-3.m4s", "video/iso.segment"],
    ["https://cdn.test/s/init.mp4", "video/mp4"],
    ["https://cdn.test/s/segment_42.mp4", "video/mp4"],
    ["https://cdn.test/v.mp4?range=0-9999", "video/mp4"],
    ["https://cdn.test/play?id=1&segment=42", "video/mp4"],
  ])
    check(
      c(u, mime, 5 * MB) === "",
      `V1: a stream segment is never listed (${u})`,
    );
  check(
    c("https://cdn.test/v/movie.mp4", "video/mp4", 100 * MB, 206) === "mp4",
    "V1: a direct video above the minimum",
  );
  check(
    c("https://cdn.test/v/preview.mp4", "video/mp4", 200 * 1024) === "",
    "V1: a small preview clip is not listed",
  );
  check(
    c("https://cdn.test/v/movie.mp4", "", null) === "mp4",
    "V1: a video named by its path with no length (streamed) is still listed",
  );
  check(
    c("https://cdn.test/v/movie.mp4", "text/html", 50 * MB) === "",
    "V1: a page served at a .mp4 address (a login page) is not listed",
  );
  check(
    c("https://cdn.test/v/movie.mp4", "image/gif", 50 * MB) === "",
    "V1: a picture at a .mp4 address is not listed",
  );
  check(
    c("https://cdn.test/file?id=9", "video/webm", 30 * MB) === "webm",
    "V1: a video with no extension, known by its type and size",
  );
  check(
    c("https://cdn.test/file?id=9", "video/webm", null) === "",
    "V1: a video known only by its type needs its size",
  );
  check(
    c("https://cdn.test/file?id=9", "application/octet-stream", 30 * MB) === "",
    "V1: an unnamed octet-stream is not taken for a video",
  );
  check(
    c("https://cdn.test/a/song.mp3", "audio/mpeg", 4 * MB) === "mp3" &&
      c("https://cdn.test/a/beep.mp3", "audio/mpeg", 20 * 1024) === "",
    "V1: audio from the minimum up, page sounds are not",
  );
  check(
    c("https://cdn.test/a/song.mp3", "audio/mpeg", null) === "",
    "V1: audio of unknown size is not listed",
  );
  check(
    c("https://cdn.test/a/song.mp3", "audio/mpeg", null, 200, "GET", 0) ===
      "mp3",
    "V1: minimum 0: unknown size is listed",
  );
  check(
    c("https://cdn.test/x", "constructor", 5 * MB) === "" &&
      c("https://cdn.test/x", "__proto__", 5 * MB) === "",
    "V1: a Content-Type naming an Object property is not a type",
  );
  const h = (o) => (n) => o[n] ?? "";
  check(
    w.ctx.wholeSize(
      206,
      h({
        "content-range": "bytes 0-65535/104857600",
        "content-length": "65536",
      }),
    ) === 104857600,
    "V1: a range answer's size is the whole file, not the part",
  );
  check(
    w.ctx.wholeSize(206, h({ "content-range": "bytes 0-65535/*" })) === null &&
      w.ctx.wholeSize(200, h({})) === null,
    "V1: unknown sizes stay unknown",
  );
}
{
  // the same through the listeners, as the popup sees it
  const w = world();
  const hdr = (url, mime, size, status = 200) =>
    w.chrome.webRequest.onHeadersReceived.fns[0]({
      tabId: 5,
      type: "media",
      method: "GET",
      url,
      statusCode: status,
      initiator: "https://h.test",
      responseHeaders: [
        { name: "Content-Type", value: mime },
        ...(size != null
          ? [{ name: "Content-Length", value: String(size) }]
          : []),
      ],
    });
  const req = (url, method = "GET") =>
    w.chrome.webRequest.onBeforeRequest.fns[1]({
      tabId: 5,
      type: "xmlhttprequest",
      method,
      url,
      initiator: "https://h.test",
    });
  w.chrome.webRequest.onBeforeRequest.fns[1]({
    tabId: 5,
    type: "main_frame",
    method: "GET",
    url: "https://h.test/watch",
  });
  for (let i = 0; i < 100; i++)
    hdr(`https://cdn.test/s/seg-${i}.ts`, "video/mp2t", 2e6);
  for (let i = 0; i < 25; i++)
    hdr(`https://cdn.test/clip${i}.mp4`, "video/mp4", 5e6);
  hdr("https://cdn.test/play?id=7", "application/vnd.apple.mpegurl", 900);
  req("https://cdn.test/post.m3u8", "POST");
  req("https://cdn.test/v/MASTER.M3U8"); // a full list: a playlist named in capitals takes a single file's place too
  req("https://cdn.test/play?id=7"); // asked for again: listed once
  hdr("https://cdn.test/play?id=7", "application/vnd.apple.mpegurl", 900);
  w.chrome.webRequest.onHeadersReceived.fns[0]({
    tabId: 5,
    type: "media",
    method: "GET",
    url: "https://cdn.test/old.m3u8x",
    statusCode: 200,
    documentLifecycle: "pending_deletion",
    responseHeaders: [{ name: "content-type", value: "application/x-mpegurl" }],
  });
  const r = await new Promise((res) =>
    w.chrome.runtime.onMessage.fns.forEach((f) =>
      f({ t: "popup", tab: 5 }, { id: "me" }, res),
    ),
  );
  const kinds = (r.streams ?? []).map((s) => s.kind);
  check(
    kinds.length === 20 && !kinds.includes("ts"),
    `V1: 100 segments list nothing; 20 entries at most (${kinds.length})`,
  );
  check(
    r.streams.filter(
      (s) => s.url === "https://cdn.test/play?id=7" && s.kind === "m3u8",
    ).length === 1,
    "V1: a playlist found when the list is full takes an old single file's place, once",
  );
  check(
    r.streams.some((s) => s.url.endsWith("/MASTER.M3U8") && s.kind === "m3u8"),
    "V1: MASTER.M3U8 is a playlist (any case)",
  );
  check(
    !r.streams.some((s) => /post\.m3u8|old\.m3u8x/.test(s.url)),
    "V1: a POST and a late answer to the page being left are not listed",
  );
}

// V2: a stream goes to GDM with the page that plays it, that page's title and the browser's User-Agent
{
  const S = "https://cdn.test/v/master.m3u8";
  const go = async (
    over = {},
    msg = {},
    sender = {},
    title = "Lesson 1\n\u{1F600}\uD83D | Site",
  ) => {
    const w = world(over);
    w.chrome.tabs.get = async (id) => ({
      id,
      title,
      url: "https://h.test/watch?v=1",
    });
    w.chrome.cookies.getAll = async ({ url }) =>
      url === S ? [{ name: "k", value: "1" }] : [];
    w.chrome.webRequest.onBeforeRequest.fns[1]({
      tabId: 5,
      type: "main_frame",
      method: "GET",
      url: "https://h.test/watch?v=1",
    });
    w.chrome.webRequest.onBeforeRequest.fns[1]({
      tabId: 5,
      type: "xmlhttprequest",
      method: "GET",
      url: S,
      initiator: over.frame ?? "https://h.test",
    });
    w.chrome.runtime.onMessage.fns.forEach((f) =>
      f(
        { t: "video", page: S, tab: 5, media: true, ...msg },
        { id: "me", ...sender },
        () => {},
      ),
    );
    await tick();
    return w.msgs.filter((m) => m.t === "video");
  };
  let [v] = await go();
  check(
    v.referrer === "https://h.test/watch?v=1" && v.cookie === "k=1" && !!v.ua,
    `V2: the stream's page, cookie and User-Agent (${JSON.stringify(v)})`,
  );
  check(
    v.title === "Lesson 1 \u{1F600} | Site",
    `V2: the title in whole letters, no line breaks (${JSON.stringify(v.title)})`,
  );
  [v] = await go({ frame: "https://player.test" });
  check(
    v.referrer === "https://player.test/",
    `V2: an embedded player's own site, not the page around it (${v.referrer})`,
  );
  [v] = await go({ frame: "null" });
  check(
    v.referrer === "https://h.test/watch?v=1",
    "V2: a sandboxed frame has no site of its own: the tab's page",
  );
  [v] = await go({}, { page: "https://h.test/watch?v=1", media: undefined });
  check(
    !("referrer" in v) && !("title" in v),
    "V2: a page itself goes without them: yt-dlp knows its title",
  );
  [v] = await go(
    { pol: { ...POL, video: true } },
    { tab: undefined, page: "https://cdn.test/a.mp4" },
    {
      url: "https://h.test/watch?v=1",
      tab: { id: 5, url: "https://h.test/watch?v=1", title: "Clip" },
    },
  );
  check(
    v?.referrer === "https://h.test/watch?v=1" && v?.title === "Clip",
    `V2: the button over a plain <video src>: its page and title (${JSON.stringify(v)})`,
  );
  check(!("private" in v), "V2: a usual window's video carries no mark");
  const refuse = { answer: (m) => (m.t === "video" ? { ok: false, error: "rejected" } : { ok: true }) };
  const pv = await go(refuse, { incognito: true });
  check(
    pv.length === 1 && pv[0].private === true,
    `V2: a private window's video says so, and never goes without the mark (${pv.length})`,
  );
  const old = await go({
    answer: (m) =>
      m.t === "video" && ("ua" in m || "referrer" in m)
        ? { ok: false, error: "rejected" }
        : { ok: true },
  });
  check(
    old.length === 2 && Object.keys(old[1]).sort().join() === "cookie,page,t",
    `V2: an older GDM still gets what it knows (${JSON.stringify(old.at(-1))})`,
  );
}

// ---- downloads that are a form's answer (IDM parity): GDM sends the form once, only on a site the user allowed ----
{
  const U = "https://h.test/export";
  const fd = { q: ["a b&c", "2"], z: ["ខ្មែរ"] };
  const urlenc = "application/x-www-form-urlencoded";
  const postDl = (o) => dl({ url: U, finalUrl: U, filename: "r.zip", ...o });
  const taken = (m, n) =>
    m.t === "handoffpost"
      ? { ok: true, state: "waiting" }
      : m.t === "poststate"
        ? { ok: true, state: n < 2 ? "waiting" : "taken" }
        : { ok: true };

  let w = world({ answer: taken });
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({}));
  check(
    !w.log.includes("handoffpost") &&
      !w.log.includes("pause:1") &&
      w.session.went?.[0]?.why === "post" &&
      w.session.went[0].host === "h.test",
    `a site not allowed: the browser keeps the form's file, named with its site for the popup (${w.log.join(" ")})`,
  );

  w = world({ answer: taken, local: { formSites: ["h.test"] } });
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({}));
  const hp = w.msgs.find((m) => m.t === "handoffpost");
  check(
    !!hp &&
      Buffer.from(hp.body, "base64").toString() ===
        new URLSearchParams([
          ["q", "a b&c"],
          ["q", "2"],
          ["z", "ខ្មែរ"],
        ]).toString() &&
      hp.ctype === urlenc,
    "allowed: the form's fields go to GDM as the browser encodes them",
  );
  check(
    w.log.filter((x) => x === "handoffpost").length === 1 &&
      w.log.indexOf("cancel:1") > w.log.lastIndexOf("poststate"),
    `the browser's copy is cancelled only after GDM says "taken" (${w.log.join(" ")})`,
  );

  w = world({
    answer: (m) =>
      m.t === "handoffpost"
        ? { ok: true, state: "waiting" }
        : m.t === "poststate"
          ? { ok: true, state: "refused", why: "post-refused: http 403" }
          : { ok: true },
    local: { formSites: ["h.test"] },
  });
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({}));
  check(
    w.log.includes("resume:1") &&
      !w.log.includes("cancel:1") &&
      w.log.includes("dup") &&
      w.session.went?.[0]?.why === "post-refused",
    `GDM's send refused (an expired token): the browser's copy goes on (${w.log.join(" ")})`,
  );

  w = world({
    answer: (m) => (m.t === "handoffpost" ? undefined : { ok: true }),
    local: { formSites: ["h.test"] },
  });
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({}));
  check(
    w.log.filter((x) => x === "handoffpost").length === 1 &&
      w.log.includes("resume:1") &&
      w.log.includes("dup"),
    `no answer: never sent a second time, the browser keeps it (${w.log.join(" ")})`,
  );

  w = world({ answer: taken, local: { formSites: ["h.test"] } });
  w.form(
    U,
    {
      raw: [
        { bytes: new TextEncoder().encode("--b\r\n").buffer },
        { file: "C:\\x\\secret.txt" },
      ],
    },
    "multipart/form-data; boundary=b",
  );
  await w.create(postDl({}));
  check(
    !w.log.includes("handoffpost") && w.session.went?.[0]?.why === "post",
    "a form with a file (multipart): never leaves the browser",
  );

  w = world({ answer: taken, local: { formSites: ["h.test"] } });
  w.form(U, { formData: fd }, urlenc);
  w.net(U, "GET");
  await w.create(postDl({}));
  check(
    !w.log.includes("handoffpost") &&
      !w.log.some((x) => x.startsWith("handoff:")) &&
      w.session.went?.[0]?.why === "post",
    "a link to the same address after the form: neither sent as a form nor taken as a link",
  );

  w = world({ answer: taken, local: { formSites: ["h.test"] } });
  w.form(U, { formData: fd }, urlenc);
  w.form(U, { formData: { q: ["other"] } }, urlenc);
  await w.create(postDl({}));
  check(
    !w.log.includes("handoffpost") && w.session.went?.[0]?.why === "post",
    "two forms to one address: which one is this? the browser keeps it",
  );

  w = world({ answer: taken, local: { formSites: ["h.test"] } });
  w.form(
    U,
    { formData: { q: ["other"] } },
    urlenc,
    "https://h.test",
    "sub_frame",
  );
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({}));
  check(
    !w.log.includes("handoffpost") && w.session.went?.[0]?.why === "post",
    "a form in a frame to the same address: the kept form (maybe a private window's) is not sent for it",
  );

  w = world({
    resumeFails: true,
    answer: (m) => (m.t === "handoffpost" ? { ok: false } : { ok: true }),
    local: { formSites: ["h.test"] },
  });
  w.form(U, { formData: fd }, urlenc);
  w.net("https://h.test/", "GET");
  await w.create(postDl({}));
  check(
    !w.log.some((x) => x.startsWith("download:")) &&
      w.session.went?.[0]?.why === "lost-resume",
    `a form's file neither side can go on with: never asked for with GET, the user is told (${w.log.join(" ")})`,
  );

  w = world({
    resumeFails: true,
    answer: taken,
    local: { formSites: ["h.test"] },
  });
  w.chrome.downloads.cancel = (id) => (
    w.log.push(`cancel:${id}`),
    Promise.reject(new Error("no"))
  );
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({}));
  check(
    !w.log.some((x) => x.startsWith("download:") || x === "dup"),
    `GDM has the form's file, the browser can neither drop nor go on with its own: GDM's stays (${w.log.join(" ")})`,
  );

  w = world({ answer: taken, local: { formSites: ["h.test"] } });
  w.chrome.downloads.cancel = (id) => (
    w.log.push(`cancel:${id}`),
    (w.chrome.downloads.search = async () => []),
    Promise.reject(new Error("no such download"))
  );
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({}));
  check(
    w.log.includes("handoffpost") && !w.log.includes("dup"),
    `the browser's copy was removed from its list meanwhile: GDM's stays (${w.log.join(" ")})`,
  );

  w = world({ answer: taken, local: { formSites: ["h.test"] } });
  w.net(U, "GET");
  await w.create(dl({ id: 1, url: U, finalUrl: U }));
  await tick(2);
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({ id: 2 }));
  check(
    w.log.includes("handoffpost"),
    `a link's file came, then a form to the same address: the form's file goes to GDM (${w.log.join(" ")})`,
  );

  // two links to one address: the second one's file comes first, then the first fails (council 2026-12-25)
  w = world({ answer: taken, local: { formSites: ["h.test"] } });
  {
    const get = { tabId: 1, method: "GET", url: U, type: "main_frame" };
    for (const requestId of ["a", "b"])
      w.chrome.webRequest.onBeforeRequest.fns[0]({ ...get, requestId });
    for (const f of w.chrome.webRequest.onHeadersReceived.fns)
      f({
        ...get,
        requestId: "b",
        statusCode: 200,
        responseHeaders: [{ name: "Content-Type", value: "application/zip" }],
      });
    await w.create(dl({ id: 1, url: U, finalUrl: U }));
    for (const f of w.chrome.webRequest.onErrorOccurred.fns)
      f({ ...get, requestId: "a", error: "net::ERR_CONNECTION_RESET" });
  }
  await tick(2);
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({ id: 2 }));
  check(
    w.log.includes("handoffpost"),
    `two links, the second's file came and the first failed, then a form: the form's file goes to GDM (${w.log.join(" ")})`,
  );

  // links to the form's address before the form, and how many of them a page has answered
  for (const [links, pages] of [
    [1, 0],
    [2, 1],
    [1, 1],
  ]) {
    w = world({ answer: taken, local: { formSites: ["h.test"] } });
    const get = { tabId: 1, method: "GET", url: U, type: "main_frame" };
    for (let i = 0; i < links; i++)
      w.chrome.webRequest.onBeforeRequest.fns[0]({ ...get, requestId: `g${i}` });
    for (let i = 0; i < pages; i++)
      for (const f of w.chrome.webRequest.onHeadersReceived.fns)
        f({
          ...get,
          requestId: `g${i}`,
          statusCode: 200,
          responseHeaders: [{ name: "Content-Type", value: "text/html" }],
        });
    await tick(2);
    w.form(U, { formData: fd }, urlenc);
    await w.create(postDl({ id: 1 }));
    w.net(U, "GET");
    const all = links === pages;
    check(
      w.log.includes("handoffpost") === all &&
        ((await w.ctx.decide(postDl({ id: 2 }))) === "post") !== all,
      all
        ? "a form on its own page (the page came first): its file goes to GDM and the form is over"
        : `${links} links, ${pages} answered with a page, then a form to the same address: the first file may be a link's, the form still waits for its own`,
    );
  }

  w = world({ answer: taken });
  w.form(U, { formData: fd }, urlenc);
  await tick(2);
  w.net(U, "GET");
  await w.create(postDl({ id: 1 }));
  check(
    (await w.ctx.decide(postDl({ id: 2 }))) === "post",
    "a file came after a form and a link to one address: the form may still wait for its own",
  );

  w = world({ answer: taken, local: { formSites: ["h.test"], paused: true } });
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({ id: 1 }));
  w.local.paused = false;
  await tick(2);
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({ id: 2 }));
  check(
    w.log.filter((x) => x === "handoffpost").length === 1,
    `catching paused for one report, on for the next: that one goes to GDM (${w.log.join(" ")})`,
  );

  w = world({ answer: taken, local: { formSites: ["h.test"] } });
  for (const id of [1, 2, 3]) {
    if (id === 3)
      w.chrome.webRequest.onErrorOccurred.fns[0]({
        tabId: 1,
        method: "POST",
        error: "net::ERR_CONNECTION_RESET",
        requestId: w.form(U, { formData: fd }, urlenc),
      });
    w.form(U, { formData: fd }, urlenc);
    await w.create(postDl({ id }));
  }
  check(
    w.log.filter((x) => x === "handoffpost").length === 3,
    `the same report made three times, once after a failed try: each one goes to GDM (${w.log.join(" ")})`,
  );
  w.net(U, "GET");
  check(
    (await w.ctx.decide(postDl({ id: 4 }))) === "",
    "the form's file has come: a link to that address is a link again",
  );

  w = world({
    answer: taken,
    local: { formSites: ["h.test"] },
    session: { posts: { old: [U, Date.now() - 60_000] } },
  });
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({}));
  check(
    !w.log.includes("handoffpost") && w.session.went?.[0]?.why === "post",
    "an older form to that address still waits for its file: the newer one is not sent for it",
  );

  w = world({ answer: taken, local: { formSites: ["h.test"] } });
  w.form(
    U,
    { raw: [{ bytes: new TextEncoder().encode("t=y\r\n").buffer }] },
    "text/plain",
  );
  await w.create(postDl({}));
  const tp = w.msgs.find((m) => m.t === "handoffpost");
  check(
    !!tp && Buffer.from(tp.body, "base64").toString() === "t=y\r\n",
    "a text/plain form: its exact bytes",
  );

  w = world({ answer: taken, local: { formSites: ["h.test"] } });
  w.form(U, { formData: fd }, urlenc);
  await w.create(postDl({ id: 2 }));
  await w.create(postDl({ id: 3 }));
  check(
    w.log.filter((x) => x === "handoffpost").length === 1,
    "one form, one send: a second download of that address finds no form",
  );

  for (const [from, what, type] of [
    ["https://evil.test", "another site"],
    ["", "an unknown page"],
    ["null", "an opaque page"],
    ["http://h.test", "the site's http page (another origin)"],
    [
      "https://h.test",
      "a frame (another site's page may hold it)",
      "sub_frame",
    ],
  ]) {
    w = world({ answer: taken, local: { formSites: ["h.test"] } });
    w.form(U, { formData: fd }, urlenc, from, type);
    await w.create(postDl({}));
    check(
      !w.log.includes("handoffpost") && w.session.went?.[0]?.why === "post",
      `a form ${what} posted to an allowed site: the browser keeps it (GDM would send cookies the browser may have kept back)`,
    );
  }
}

// ---- a form answered with a page or a redirect is done: the same address asked for with GET is a link again ----
for (const [what, statusCode, headers, caught] of [
  ["a page", 200, { "Content-Type": "text/html; charset=utf-8" }, true],
  ["a redirect", 303, {}, true],
  [
    "a redirect that repeats the form",
    307,
    { "content-type": "text/html" },
    false,
  ],
  [
    "an .html file to save",
    200,
    {
      "content-type": "text/html",
      "content-disposition": "attachment; filename=r.html",
    },
    false,
  ],
  ["a file", 200, { "content-type": "application/zip" }, false],
]) {
  const w = world();
  const F = "https://h.test/f/a.zip";
  const d = {
    tabId: 1,
    url: F,
    method: "POST",
    type: "main_frame",
    requestId: "p1",
  };
  w.chrome.webRequest.onBeforeRequest.fns[0](d);
  const responseHeaders = Object.entries(headers).map(([name, value]) => ({
    name,
    value,
  }));
  for (const f of w.chrome.webRequest.onHeadersReceived.fns)
    f({ ...d, statusCode, responseHeaders });
  w.net(F, "GET");
  const r = await w.ctx.decide(dl({}));
  check(
    r === (caught ? "" : "post"),
    `a form answered with ${what}, then a GET of that address: ${caught ? "caught" : "the browser keeps it"} (${r})`,
  );
}

// ---- "download all links": each link with the cookies the browser would send to it ----
{
  const w = world({ answer: () => ({ ok: true }) });
  w.chrome.cookies.getAll = async ({ url }) =>
    url.includes("/private/") ? [{ name: "k", value: "1" }] : [];
  const urls = [
    "https://h.test/public/a.zip",
    "https://h.test/private/b.zip",
    "https://h.test/public/c.zip",
    ...Array.from({ length: 21 }, (_, i) => `https://h${i}.test/private/x.zip`),
  ];
  await w.ctx.sendLinks(urls, null);
  const m = w.msgs.filter((x) => x.t === "links");
  const of = (u) =>
    m
      .filter((x) => x.urls.includes(u))
      .map((x) => x.cookie)
      .join();
  check(
    m.flatMap((x) => x.urls).length === urls.length &&
      of(urls[0]) === "" &&
      of(urls[2]) === "" &&
      urls.filter((u) => u.includes("/private/")).every((u) => of(u) === "k=1"),
    `a folder's login goes with that folder's links only, however many sites (${JSON.stringify(m.slice(0, 2))})`,
  );
}

// ---- private windows: only their own cookies, never the usual ones ----
{
  const jar = { 0: "usual", 1: "private" };
  const run = async (stores, tabs, extra = {}) => {
    const w = world({ answer: () => ({ ok: true, id: "j", started: true }) });
    w.chrome.cookies.getAll = async ({ storeId }) => [
      { name: "sid", value: jar[storeId ?? "0"] },
    ];
    w.chrome.cookies.getAllCookieStores = stores;
    w.chrome.tabs.query = async () => tabs;
    w.click("https://h.test/f/a.zip");
    await w.create(
      dl({ id: 7, incognito: true, totalBytes: 5e6, fileSize: 5e6, ...extra }),
    );
    await tick(200);
    const h = w.msgs.find((m) => m.t === "handoff");
    return h ? h.cookie : "no handoff";
  };
  const T = [
    { id: 1, incognito: false },
    { id: 2, incognito: true },
  ];
  const two = async () => [
    { id: "0", tabIds: [1] },
    { id: "1", tabIds: [2] },
  ];
  const usual = await run(two, T, { incognito: false });
  check(usual === "sid=usual", `a usual window: its cookies (${usual})`);
  const priv = await run(two, T);
  check(priv === "sid=private", `a private window: its own cookies (${priv})`);
  const none = [
    ["its last tab is closed", async () => [{ id: "0", tabIds: [1] }], [T[0]]],
    ["a store with both kinds of tabs", async () => [{ id: "0", tabIds: [1, 2] }], T],
    ["the browser does not say", async () => Promise.reject(new Error("x")), T],
  ];
  for (const [what, stores, tabs] of none) {
    const c = await run(stores, tabs);
    check(c === null, `a private window, ${what}: no cookies (${c})`);
  }
  // GDM is told, so that it keeps the two apart; one that cannot (older) gets nothing of a private window
  const send = async (o, answer) => {
    const w = world({ answer, resumeFails: !!o.resumeFails });
    w.chrome.cookies.getAllCookieStores = two;
    w.chrome.tabs.query = async () => T;
    w.click("https://h.test/f/a.zip");
    await w.create(dl({ id: 7, totalBytes: 5e6, fileSize: 5e6, ...o }));
    await tick(300);
    const went = (incognito) =>
      new Promise((ok) => {
        for (const f of w.chrome.runtime.onMessage.fns)
          f({ t: "popup", incognito }, { id: "me" }, (r) => ok(r.went.length));
      });
    return { w, went };
  };
  const yes = () => ({ ok: true, id: "j", started: true });
  const mark = async (incognito) =>
    (await send({ incognito }, yes)).w.msgs.find((m) => m.t === "handoff")
      .private;
  check(
    (await mark(true)) === true && (await mark(false)) === undefined,
    "a private window's handoff says so; a usual one's is as before",
  );
  const refused = await send({ incognito: true }, () => ({
    ok: false,
    error: "rejected",
  }));
  check(
    refused.w.msgs.filter((m) => m.t === "handoff").length === 1,
    "an older GDM that refuses the mark is not asked again without it",
  );
  check(
    (await refused.went(true)) === 1 && (await refused.went(false)) === 0,
    "a private window's kept download is named in a private window's popup only",
  );
  const lost = await send({ incognito: true, resumeFails: true }, () => ({
    ok: false,
    error: "refused",
  }));
  check(
    !lost.w.log.some((l) => l.startsWith("download:")),
    `never started again in the usual window (${lost.w.log})`,
  );
  const ff = await run(two, T, { cookieStoreId: "firefox-default" });
  check(ff === null, `Firefox, private, a store that is not private: none (${ff})`);
}

console.log(fails ? `${fails} FAILED` : "ALL PASS");
process.exit(fails ? 1 : 0);
