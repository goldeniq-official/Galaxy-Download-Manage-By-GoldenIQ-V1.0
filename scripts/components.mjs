// SPDX-License-Identifier: RPL-1.5
// Writes the unsigned components.json (ADR-4, M-05) for the video helpers from the current upstream releases:
// yt-dlp.exe (yt-dlp/yt-dlp) and ffmpeg.exe + ffprobe.exe from a dated BtbN FFmpeg-Builds win64 LGPL zip
// (never "latest": that file changes every day and its hash with it). Each file is downloaded once and hashed,
// the zip's executables too (as GDM checks them after unpacking). The release workflow signs the result with
// the release key, so GDM accepts it (components::verify).
// node scripts/components.mjs <out dir>    (GITHUB_TOKEN, when set, is sent to api.github.com only)
// ponytail: Windows x64 entries only (the only platform with a 1.0 video path tested end to end); add
// macOS / Linux entries with a `platform` field when those are tested.
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const out = process.argv[2] ?? ".";
const DAYS = 180; // GDM refuses an expired manifest: the release workflow (or the components workflow) writes a new one
const api = async (p) => {
  const r = await fetch(`https://api.github.com/${p}`, { headers: { accept: "application/vnd.github+json", ...(process.env.GITHUB_TOKEN ? { authorization: `Bearer ${process.env.GITHUB_TOKEN}` } : {}) } });
  if (!r.ok) throw new Error(`${p}: ${r.status}`);
  return r.json();
};
const work = fs.mkdtempSync(path.join(os.tmpdir(), "gdm-components-"));
// Windows' own bsdtar (reads .zip), as GDM itself unpacks with it; Git Bash's GNU tar takes "C:" for a host
const TAR = process.platform === "win32" ? path.join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe") : "tar";
const sha = (b) => createHash("sha256").update(b).digest("hex");
const get = async (url) => {
  const r = await fetch(url);
  if (!r.ok) throw new Error(`${url}: ${r.status}`);
  return Buffer.from(await r.arrayBuffer());
};

try {
  const yt = await api("repos/yt-dlp/yt-dlp/releases/latest");
  const ytUrl = `https://github.com/yt-dlp/yt-dlp/releases/download/${yt.tag_name}/yt-dlp.exe`;
  const ytb = await get(ytUrl);
  const ytsum = sha(ytb);

  // the newest dated autobuild with a release-branch (n7.1...) win64 LGPL zip
  const rels = await api("repos/BtbN/FFmpeg-Builds/releases?per_page=10");
  let asset;
  for (const r of rels.filter((r) => r.tag_name.startsWith("autobuild-"))) {
    asset = r.assets.find((a) => /^ffmpeg-n\d+\.\d+.*-win64-lgpl-\d+\.\d+\.zip$/.test(a.name));
    if (asset) break;
  }
  if (!asset) throw new Error("no dated win64-lgpl FFmpeg zip");
  const zb = await get(asset.browser_download_url);
  const zip = path.join(work, "ffmpeg.zip");
  fs.writeFileSync(zip, zb);
  const list = execFileSync(TAR, ["-tf", zip], { encoding: "utf8" }).split(/\r?\n/);
  const files = ["ffmpeg.exe", "ffprobe.exe"].map((name) => {
    const inner = list.find((l) => l.endsWith(`/bin/${name}`));
    if (!inner) throw new Error(`${name} not in ${asset.name}`);
    execFileSync(TAR, ["-xf", zip, "-C", work, inner]);
    return { name, path: inner, sha256: sha(fs.readFileSync(path.join(work, inner))) };
  });

  const m = {
    v: 1,
    expires: Math.floor(Date.now() / 1000) + DAYS * 86400,
    components: [
      { name: "yt-dlp", version: yt.tag_name, url: ytUrl, sha256: ytsum, size: ytb.length, files: [{ name: "yt-dlp.exe", sha256: ytsum }] },
      { name: "ffmpeg", version: asset.name.replace(/\.zip$/, ""), url: asset.browser_download_url, sha256: sha(zb), size: zb.length, files },
    ],
  };
  fs.mkdirSync(out, { recursive: true });
  fs.writeFileSync(path.join(out, "components.json"), JSON.stringify(m));
  console.log(`components.json: yt-dlp ${yt.tag_name}, ${asset.name} (${(zb.length / 1048576).toFixed(0)} MB), expires in ${DAYS} days`);
} finally {
  fs.rmSync(work, { recursive: true, force: true });
}
