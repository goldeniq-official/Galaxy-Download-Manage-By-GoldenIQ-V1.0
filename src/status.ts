// SPDX-License-Identifier: RPL-1.5
// Engine state -> one sentence + one action (docs/p1/plan-ux.md §2). Colour is never the only signal.
import type { TFunction } from "i18next";
import type { Live, Row } from "./api";

export type Tone = "" | "info" | "done" | "warn" | "err";
export type Action =
  | "open" | "openFolder" | "why" | "restart" | "fresh" | "continueRisk" | "resume" | "allow" | "retry" | "openBrowser" | "newName" | "pause" | "findVideo" | "useWindows";

export interface View {
  key: string;
  vars?: Record<string, string | number>;
  tone: Tone;
  action?: Action;
  second?: Action;
  bar?: number;
  barTone?: "warn" | "done";
  why?: string;
}

export const code = (r: Row) => (r.error_code ?? "").split(":")[0];
const detail = (r: Row) => (r.error_code ?? "").slice(code(r).length + 1);

export function privateHost(r: Row): string {
  const m = /([^\s"(]+) -> \S+ \(private/.exec(detail(r));
  return m ? m[1] : "";
}

const pct = (done: number, total: number) => (total > 0 ? Math.min(100, Math.floor((done / total) * 100)) : 0);

export function view(r: Row, live?: Live): View {
  const total = live?.total || r.size || 0;
  const done = live?.done ?? r.done;
  switch (r.state) {
    case "downloading":
    case "queued":
      if (live?.rec) return { key: "recording", tone: "", action: "pause" };
      if (!live && r.state === "queued") return { key: "queued", tone: "" };
      return total ? { key: "downloading", vars: { p: pct(done, total) }, tone: "", bar: pct(done, total), action: "pause" } : { key: "downloadingUnknown", tone: "", bar: 0, action: "pause" };
    case "finalizing":
      return { key: "finalizing", tone: "info", bar: 100 };
    case "complete":
      return { key: r.unverified ? "unverified" : "complete", tone: "done", action: r.dangerous ? "openFolder" : "open", second: "openFolder" };
    case "unprotected":
      return { key: "unprotected", tone: "warn", action: "openFolder", why: "unprotected" };
    case "blocked":
      return { key: "blocked", tone: "err", action: "why", why: "blocked" };
  }
  const c = code(r);
  const paused = r.state === "paused";
  const bar = total ? pct(done, total) : undefined;
  switch (c) {
    case "":
    case "User":
      return paused ? { key: "paused", tone: "warn", action: "resume", bar, barTone: "warn" } : { key: "failed", tone: "err", action: "retry" };
    case "Proxy": {
      const d = detail(r);
      const k = d.includes("proxy-auth") ? "proxyAuth" : d.includes("proxy-unreachable") ? "proxyUnreachable" : d.includes("proxy-unavailable") ? "proxyUnavailable" : "";
      return k ? { key: k, tone: "warn", action: "retry", bar, barTone: "warn" } : { key: "failed", tone: "err", action: "retry" };
    }
    case "ftp-login":
      return { key: "ftpLogin", tone: "warn", action: "retry", bar, barTone: "warn" };
    case "ftp-insecure-login":
      return { key: "ftpInsecure", tone: "err" };
    case "ftp-missing":
      return { key: "gone", tone: "err", action: "retry" };
    // a form's download (POST): GDM sent the form once and never sends it again; the page sends it anew
    case "post-again":
      return { key: "postAgain", tone: "warn", action: "openBrowser" };
    case "post-broken":
      return { key: "postBroken", tone: "err", action: "openBrowser" };
    // its address expired, and the page did not give a new one: the page itself says why
    case "login":
    case "site-refused":
    case "geo":
    case "gone":
    case "no-formats":
    case "ytdlp-outdated":
    case "live-empty":
    case "no-variant":
      return { key: "liveOver", tone: "warn", action: "retry", bar, barTone: "warn" };
    case "media-expired":
      return { key: "mediaExpired", tone: "warn", action: "openBrowser", bar, barTone: "warn" };
    case "media-manifest":
      return { key: "mediaManifest", tone: "err" };
    case "subtitle-bad":
    case "subtitle-http":
    case "subtitle-too-large":
      return { key: "subtitleBad", tone: "err", action: "retry", second: "findVideo" };
    case "Recovered":
      return { key: "recovered", tone: "warn", action: "resume", bar, barTone: "warn" };
    case "FileChanged":
    case "SizeChanged":
      return { key: "changed", tone: "warn", action: "restart", bar, barTone: "warn" };
    case "NeedsDecision":
      return detail(r).includes(".part")
        ? { key: "foreignPart", tone: "warn", action: "newName" }
        : { key: "askResume", tone: "warn", action: "fresh", second: "continueRisk", bar, barTone: "warn" };
    case "Fat32TooBig":
      return { key: "fat32", tone: "err" };
    case "DiskFull":
      return { key: "diskFull", tone: "err", action: "retry" };
    case "SizeExceeded":
      return { key: "sizeExceeded", tone: "warn", action: "retry" };
    case "Auth":
      // an intranet server asks for a Windows login (NTLM / Negotiate): given only when the user says so, per server
      return detail(r).includes("windows-login") ? { key: "windowsLogin", tone: "warn", action: "useWindows", bar, barTone: "warn" } : { key: "auth", tone: "warn", action: "openBrowser" };
    case "Gone":
      return { key: "gone", tone: "err", action: "openBrowser" };
    case "Html":
      return { key: "html", tone: "err", action: "openBrowser", second: "findVideo" };
    case "Forbidden":
      return privateHost(r) ? { key: "privateNet", vars: { host: privateHost(r) }, tone: "warn", action: "allow" } : { key: "insecure", tone: "err", action: "why", why: "insecure" };
    case "Tls":
      return { key: "tls", tone: "err", action: "why", why: "tls" };
    case "Timeout":
      return { key: "timeout", tone: "warn", action: "retry" };
    case "TooManyRetries":
      return { key: "retries", tone: "warn", action: "retry" };
    case "HashMismatch":
      return { key: "hashMismatch", tone: "err", action: "restart" };
    case "Reparse":
      return { key: "reparse", tone: "err" };
    case "BadContentRange":
    case "LongBody":
    case "Multipart":
      return { key: "badRange", tone: "err", action: "retry" };
    case "Blocked":
      return { key: "blocked", tone: "err", action: "why", why: "blocked" };
    default:
      return { key: "failed", tone: "err", action: "retry" };
  }
}

export const isActive = (r: Row) => r.state === "downloading" || r.state === "queued" || r.state === "finalizing";
export const isDone = (r: Row) => r.state === "complete" || r.state === "unprotected";

export function bytes(n: number | null | undefined): string {
  if (n == null) return "—";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  let v = n;
  while (v >= 1024 && i < u.length - 1) {
    v /= 1024;
    i++;
  }
  return `${i === 0 ? v : v.toFixed(v < 10 ? 1 : 0)} ${u[i]}`;
}

export const speed = (bps: number) => (bps > 0 ? `${bytes(bps)}/s` : "—");

/** a duration as people say it: 6 s, 4 min, 1 h 20 min (u.* in the locales) */
export function dur(t: TFunction, sec: number): string {
  const s = Math.max(1, Math.round(sec));
  if (s < 60) return t("u.s", { n: s });
  if (s < 3600) return t("u.min", { n: Math.round(s / 60) });
  return t("u.h", { h: Math.floor(s / 3600), m: Math.floor((s % 3600) / 60) });
}

export const eta = (t: TFunction, left: number, bps: number) => (bps > 0 && left > 0 ? dur(t, left / bps) : "·");

export const host = (u: string) => {
  try {
    return new URL(u).host;
  } catch {
    return "";
  }
};

/** the protocol as people know it: HTTPS, HTTP, FTPS, FTP */
export const scheme = (u: string) => (/^[a-z]+(?=:)/i.exec(u)?.[0] ?? "").toUpperCase();
