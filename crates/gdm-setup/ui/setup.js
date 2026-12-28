// SPDX-License-Identifier: RPL-1.5
// GDM Setup page. Talks to Setup only through window.ipc.postMessage({c: ...}); Setup answers with gdm({t: ...}).
// Every URL, path and browser stays on the Rust side: the page sends keys only.
"use strict";

const T = {
  km: {
    s1: "ដំឡើង", s2: "ភ្ជាប់ browser", s3: "ចាប់ផ្ដើម", by: "ឥតគិតថ្លៃ · GoldenIQ",
    welcomeT: "ដំឡើង Galaxy Download Manager", updateT: "ធ្វើបច្ចុប្បន្នភាព GDM ទៅ v{v}", againT: "GDM v{v} មានរួចហើយ", again: "ដំឡើងម្ដងទៀត",
    welcomeP: "កម្មវិធីទាញយកឯកសារ លឿន មានសុវត្ថិភាព និងឥតគិតថ្លៃសម្រាប់គ្រប់គ្នា។",
    f1: "ទាញលឿន ច្រើនខ្សែក្នុងពេលតែមួយ", f1s: "ផ្អាក បន្ត ហើយទាញបន្តពីកន្លែងដែលដាច់",
    f2: "ចាប់ download ពី browser", f2s: "Chrome, Edge, Firefox, Brave, Vivaldi, Opera",
    f3: "ឯកសារត្រូវបានផ្ទៀងផ្ទាត់", f3s: "ពិនិត្យដោយ Windows Security មុនពេលអ្នកបើក",
    where: "ដំឡើងក្នុង", noPayload: "ច្បាប់នេះគ្មានកម្មវិធីដំឡើងនៅខាងក្នុងទេ (build សម្រាប់អ្នកអភិវឌ្ឍ)។",
    license: "អាជ្ញាប័ណ្ណ", privacy: "ឯកជនភាព", cancel: "បោះបង់", install: "ដំឡើង", update: "ធ្វើបច្ចុប្បន្នភាព",
    runT: "កំពុងដំឡើង…", runP: "ចំណាយពេលតែប៉ុន្មានវិនាទីប៉ុណ្ណោះ។",
    runNote: "បើ GDM កំពុងបើក វានឹងបិទខ្លួនឯង ហើយ download ដែលកំពុងដំណើរការនឹងបន្តពេលបើកម្ដងទៀត។",
    doneT: "ដំឡើងរួចហើយ។ ឥឡូវភ្ជាប់ browser",
    doneP: "បន្ថែម extension ដើម្បីឲ្យ GDM ចាប់ download ជំនួស browser។",
    add: "បន្ថែម", sent: "បានបើក", soon: "ឆាប់ៗ", none: "រកមិនឃើញ browser ទេ។ ពេលក្រោយ អ្នកអាចបន្ថែមពី GDM › ការកំណត់ › Browser។",
    hint: "ចុច “បន្ថែម” ក្បែរ browser ដែលអ្នកប្រើ។ ជំហានបន្ទាប់នឹងបង្ហាញនៅទីនេះ។",
    store: ["នៅក្នុងទំព័រហាង ចុច “Add to {b}” ឬ “Get”", "ត្រឡប់មកទីនេះ ហើយចុច “បើក GDM”"],
    manual: ["ក្នុង {b} បិទភ្ជាប់ {p} លើ address bar (បានចម្លងរួច) ហើយចុច Enter", "បើក “Developer mode”", "អូស folder “extension” ដែល GDM បើកឲ្យ ទម្លាក់លើទំព័រនោះ", "ត្រឡប់មកទីនេះ ហើយចុច “បើក GDM”"],
    close: "បិទ", open: "បើក GDM",
    failOk: "មិនបានដំឡើង", failT: "ការដំឡើងមិនបានបញ្ចប់",
    failP: "គ្មានអ្វីផ្សេងត្រូវបានប្ដូរទេ។ សូមព្យាយាមម្ដងទៀត ឬប្រាប់យើងជាមួយសារខាងក្រោម។",
    help: "រាយការណ៍បញ្ហា", retry: "ព្យាយាមម្ដងទៀត", min: "បង្រួម", closeTip: "បិទ",
  },
  en: {
    s1: "Install", s2: "Connect browser", s3: "Start", by: "Free · GoldenIQ",
    welcomeT: "Install Galaxy Download Manager", updateT: "Update GDM to v{v}", againT: "GDM v{v} is already installed", again: "Reinstall",
    welcomeP: "A fast, safe download manager, free for everyone.",
    f1: "Fast, many connections at once", f1s: "Pause, resume, and pick up where a download broke",
    f2: "Catches downloads from your browser", f2s: "Chrome, Edge, Firefox, Brave, Vivaldi, Opera",
    f3: "Every file verified", f3s: "Checked by Windows Security before you open it",
    where: "Installs in", noPayload: "This copy has no installer inside (a developer build).",
    license: "License", privacy: "Privacy", cancel: "Cancel", install: "Install", update: "Update",
    runT: "Installing…", runP: "This takes only a few seconds.",
    runNote: "If GDM is open it closes itself; running downloads continue when it opens again.",
    doneT: "Installed. Now connect your browser",
    doneP: "Add the extension so GDM catches downloads instead of the browser.",
    add: "Add", sent: "Opened", soon: "Soon", none: "No browser found. You can add it later from GDM › Settings › Browsers.",
    hint: "Click “Add” next to a browser you use. The next steps appear here.",
    store: ["On the store page, click “Add to {b}” or “Get”", "Come back here and click “Open GDM”"],
    manual: ["In {b}, paste {p} into the address bar (already copied) and press Enter", "Turn on “Developer mode”", "Drag the “extension” folder GDM opened onto that page", "Come back here and click “Open GDM”"],
    close: "Close", open: "Open GDM",
    failOk: "Not installed", failT: "Setup could not finish",
    failP: "Nothing else was changed. Try again, or tell us with the message below.",
    help: "Report a problem", retry: "Try again", min: "Minimize", closeTip: "Close",
  },
};

const ICONS = {
  minus: '<path d="M5 12h14"/>',
  x: '<path d="M18 6 6 18"/><path d="m6 6 12 12"/>',
  zap: '<path d="M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z"/>',
  puzzle: '<path d="M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z"/>',
  shield: '<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/><path d="m9 12 2 2 4-4"/>',
  folder: '<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>',
  download: '<path d="M12 15V3"/><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><path d="m7 10 5 5 5-5"/>',
  check: '<path d="M20 6 9 17l-5-5"/>',
  alert: '<path d="m21.73 18-8-14a2 2 0 0 0-3.48 0l-8 14A2 2 0 0 0 4 21h16a2 2 0 0 0 1.73-3"/><path d="M12 9v4"/><path d="M12 17h.01"/>',
};

const $ = (s) => document.querySelector(s);
const post = (c, x = {}) => window.ipc.postMessage(JSON.stringify({ c, ...x }));
const S = { lang: "km", page: "welcome", version: "", dir: "", upgrade: false, browsers: [], payload: true, sent: new Set(), busy: false, guide: null };

function icon(el) {
  el.setAttribute("viewBox", "0 0 24 24");
  el.setAttribute("aria-hidden", "true");
  el.innerHTML = ICONS[el.dataset.i] ?? ""; // fixed strings above, never data
}
function tr(k, v = {}) {
  return (T[S.lang][k] ?? k).replace(/\{(\w+)\}/g, (_, n) => v[n] ?? "");
}
// {b: browser key, p: its extensions page, "" = the store}. Brave, Vivaldi and Opera use Chrome's store ("Add to Chrome").
function steps({ b, p }) {
  const name = p ? S.browsers.find((x) => x.key === b)?.name : b === "firefox" ? "Firefox" : b === "edge" ? "Edge" : "Chrome";
  return T[S.lang][p ? "manual" : "store"].map((text, n) => {
    const li = document.createElement("li");
    const num = document.createElement("i");
    num.textContent = String(n + 1);
    const span = document.createElement("span");
    const [before, after] = text.replace("{b}", name ?? "browser").split("{p}");
    span.append(before);
    if (after !== undefined) {
      const code = document.createElement("code");
      code.textContent = p;
      span.append(code, after);
    }
    li.append(num, span);
    return li;
  });
}

function render() {
  document.documentElement.lang = S.lang;
  document.querySelectorAll("[data-t]").forEach((el) => (el.textContent = tr(el.dataset.t)));
  document.querySelectorAll("#lang [data-l]").forEach((b) => b.setAttribute("aria-selected", String(b.dataset.l === S.lang)));
  $("#ver").textContent = S.version ? `v${S.version}` : "";
  $("#dir").textContent = S.dir;
  $("#dir").title = S.dir;
  if (S.installed) {
    const same = S.installed === S.version;
    $("#p-welcome h1").textContent = tr(same ? "againT" : "updateT", { v: S.version });
    $("#go span").textContent = tr(same ? "again" : "update");
  }
  $("#min").setAttribute("aria-label", tr("min"));
  $("#x").setAttribute("aria-label", tr("closeTip"));
  $("#x").disabled = S.page === "run";
  $("#nopayload").hidden = S.payload;
  $("#go").disabled = !S.payload;
  $("#hint").hidden = !!S.guide || !S.browsers.some((b) => !b.soon);
  $("#how").hidden = !S.guide;
  $("#how").replaceChildren(...(S.guide ? steps(S.guide) : []));
  const step = { welcome: 1, run: 1, fail: 1, done: 2 }[S.page];
  document.querySelectorAll("#steps li").forEach((li) => {
    const n = Number(li.dataset.s);
    li.className = n === step ? "on" : n < step ? "past" : "";
    li.querySelector("i").textContent = n < step ? "✓" : String(n);
  });
  const list = $("#browsers");
  const focus = list.contains(document.activeElement) ? document.activeElement.dataset.browser : null;
  list.replaceChildren();
  if (!S.browsers.length) {
    const p = document.createElement("p");
    p.className = "none";
    p.textContent = tr("none");
    list.append(p);
  }
  for (const b of S.browsers) {
    const row = document.createElement("div");
    row.className = "brow" + (S.guide?.b === b.key ? " now" : "");
    const name = document.createElement("b");
    name.textContent = b.name;
    name.title = b.name;
    const btn = document.createElement("button");
    btn.type = "button";
    btn.dataset.browser = b.key;
    btn.className = "fx btn btn-s" + (S.sent.has(b.key) ? " sent" : "");
    btn.textContent = tr(b.soon ? "soon" : S.sent.has(b.key) ? "sent" : "add");
    btn.disabled = !!b.soon;
    btn.onclick = () => {
      post("store", { b: b.key });
      S.sent.add(b.key);
      render();
    };
    row.append(name, btn);
    list.append(row);
    if (focus === b.key) btn.focus({ preventScroll: true });
  }
}

function show(page) {
  S.page = page;
  for (const p of ["welcome", "run", "done", "fail"]) $(`#p-${p}`).hidden = p !== page;
  render();
  // keyboard users keep their place on the new page; a mouse user gets no focus fill they did not ask for
  const f = { welcome: "#go", done: "#open", fail: "#retry" }[page];
  if (f && S.keys) $(f).focus({ preventScroll: true });
}

function install() {
  if (S.busy || !S.payload) return;
  S.busy = true;
  show("run");
  post("install");
}

window.gdm = (m) => {
  if (m.t === "hello") {
    Object.assign(S, { version: m.version, lang: m.lang, dir: m.dir, installed: m.installed, browsers: m.browsers, payload: m.payload });
    show("welcome");
  } else if (m.t === "guide") {
    // page: no store item yet, so Setup started the browser and showed the folder; the user pastes the page
    S.guide = { b: m.b, p: m.page };
    render();
    $("#how").scrollIntoView({ block: "nearest", behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "instant" : "smooth" });
  } else if (m.t === "done") {
    S.busy = false;
    show("done");
  } else if (m.t === "failed") {
    S.busy = false;
    $("#err").textContent = m.error;
    show("fail");
  }
};

document.querySelectorAll("svg[data-i]").forEach(icon);
document.querySelectorAll("#lang [data-l]").forEach((b) => (b.onclick = () => ((S.lang = b.dataset.l), render())));
document.querySelectorAll("[data-act=close]").forEach((b) => (b.onclick = () => post("close")));
document.querySelectorAll("[data-k]").forEach((b) => (b.onclick = () => post("link", { k: b.dataset.k })));
$("#x").onclick = () => post("close");
$("#min").onclick = () => post("min");
$("#go").onclick = install;
$("#retry").onclick = install;
$("#open").onclick = () => post("launch");
// the frameless window moves by its empty areas (never from a control)
document.addEventListener("mousedown", (e) => {
  if (e.button === 0 && e.target instanceof Element && e.target.closest("[data-drag]") && !e.target.closest("button")) post("drag");
});
document.addEventListener("mousedown", () => (S.keys = false), true);
document.addEventListener("keydown", (e) => {
  S.keys = true;
  if (e.key === "Escape" && S.page !== "run") post("close");
});
render();
post("ready");
