// SPDX-License-Identifier: RPL-1.5
// Writes crates/gdm-core/src/filetypes.rs: the built-in extension -> smart folder table and the MIME -> extension
// table, from two pinned public datasets (THIRD-PARTY-NOTICES.md): mime-db 1.54.0 (MIT) and GitHub Linguist
// 9.8.2 languages.yml (MIT). Run: node scripts/gen-filetypes.mjs   (needs the network; the output is checked in)
import fs from "node:fs";

const MIME_DB = "https://cdn.jsdelivr.net/npm/mime-db@1.54.0/db.json";
const LINGUIST = "https://raw.githubusercontent.com/github-linguist/linguist/v9.8.2/lib/linguist/languages.yml";
const ok = (e) => /^[a-z0-9]{1,16}$/.test(e);

const PROGRAMS = /msdownload|msi$|x-msi|executable|portable-executable|installer|package-archive|java-archive|diskimage|debian-package|redhat-package|x-rpm|iso9660|x-sh$|x-csh$|msdos-program|ms-application|appinstaller|appx|msix|x-elf|mach-binary|sharedlib|ms-shortcut|x-bat|x-ms-wim|x-chrome-extension|x-xpinstall|x-apple-installer|snap|flatpak|x-ms-dos-executable/;
const ARCHIVE = /zip|rar|7z|x-tar|gtar|bzip|gzip|x-xz|zstd|lzh|lha|lzx|arj|x-ace|cpio|stuffit|compress|archive|lzma|lz4|lzip|x-shar|x-alz|x-egg|x-arc$|x-zoo|x-cab|vnd.ms-cab/;
const DOCS =
  /pdf|msword|ms-excel|ms-powerpoint|officedocument|opendocument|epub|ebook|mobipocket|rtf|postscript|latex|x-tex|onenote|xpsdocument|oxps|wordperfect|abiword|ms-works|mspublisher|visio|x-cbr|x-cbz|x-cb7|x-cbt|comicbook|djvu|iwork|apple.pages|apple.numbers|apple.keynote|hwp|lotus|sun.xml|stardivision|kword|kspread|kpresenter|kde\.k|gnumeric|fictionbook|x-dvi|texinfo|troff|htmlhelp|x-chm|json|xml|yaml|toml|csv|markdown|ipynb|x-research-info|x-bibtex|scribus|x-mspublisher|x-ms-reader|x-tika|vnd.ms-outlook|x-tgif|spreadsheet|presentation|document|ms-project|x-ms-xbap|x-iwork/;

function mimeCat(m) {
  const [top, sub = ""] = m.split("/");
  if (top === "image") return "images";
  if (top === "audio") return "music";
  if (top === "video") return "video";
  if (top === "text") return "documents";
  if (top !== "application" || sub === "octet-stream") return null;
  if (PROGRAMS.test(sub)) return "programs";
  if (ARCHIVE.test(sub)) return "compressed";
  if (DOCS.test(sub)) return "documents";
  return null;
}

// the last word on names the datasets disagree on, or that a person downloading them would look for elsewhere
const OVERRIDE = {
  programs:
    "exe msi msp msm mst msix msixbundle appx appxbundle appinstaller application appref dll sys drv ocx cpl scr com bat cmd ps1 psm1 psd1 psc1 ps1xml vbs vbe js jse wsf wsh ws wsc hta pif lnk url reg inf msc jar jnlp gadget xbap scf shb shs diagcab so dylib deb rpm apk xapk apks apkm aab ipa dmg pkg mpkg appimage snap flatpak flatpakref run iso img bin esd wim vhd vhdx vmdk vdi qcow2 ova ovf crx xpi vsix nupkg whl gem",
  compressed: "zip rar 7z gz tgz bz2 tbz tbz2 xz txz zst tzst lz lz4 lzma tar cab arj lzh lha ace alz egg sit sitx zpaq pea arc zoo cpio shar",
  documents: "pdf djvu djv chm xps oxps epub mobi azw azw3 kfx fb2 cbz cbr cb7 cbt txt md csv tsv json xml yaml yml toml ini log srt vtt ass ssa sub ipynb tex bib",
  images: "jpg jpeg jpe jfif png apng gif webp bmp dib tif tiff svg svgz ico cur heic heif avif jxl jp2 j2k psd psb xcf ai eps raw dng cr2 cr3 crw nef nrw arw srf sr2 orf rw2 raf pef srw x3f erf kdc mrw 3fr iiq tga pcx ppm pgm pbm pnm exr hdr",
  music: "mp3 wav wma aac m4a ogg oga flac opus ape wv aif aiff mid midi amr ac3 dts mka m4b m4r tta dsf dff caf au snd",
  video: "mp4 m4v mkv webm avi mov qt wmv flv f4v mpg mpeg mpe m2v ts m2ts mts vob 3gp 3g2 ogv rm rmvb asf divx mxf wtv",
};

const fetchText = async (u) => {
  const r = await fetch(u);
  if (!r.ok) throw new Error(`${u}: ${r.status}`);
  return r.text();
};
const db = JSON.parse(await fetchText(MIME_DB));
const cat = new Map();
const mimeExt = new Map();
for (const [m, v] of Object.entries(db)) {
  const exts = (v.extensions ?? []).map((e) => e.toLowerCase()).filter(ok);
  if (exts.length && m !== "application/octet-stream" && !mimeExt.has(m)) mimeExt.set(m, exts[0]);
  const c = mimeCat(m);
  // an IANA-registered type wins a clash over a vendor or x- one
  if (c) for (const e of exts) if (!cat.has(e) || v.source === "iana") cat.set(e, c);
}

// Linguist: source code, markup, data and prose files, read as documents; media and archive types it lists stay as mime-db says
let entry = [];
const flush = () => {
  for (const e of entry) if (!cat.has(e)) cat.set(e, "documents");
  entry = [];
};
let inExt = false;
for (const l of (await fetchText(LINGUIST)).split(/\r?\n/)) {
  if (/^\S.*:\s*$/.test(l) && !l.startsWith("#")) {
    flush();
    inExt = false;
  } else if (/^  extensions:/.test(l)) inExt = true;
  else if (inExt && /^  - /.test(l)) {
    const e = l.match(/^  - "\.([^"]+)"/)?.[1]?.toLowerCase();
    if (e && ok(e)) entry.push(e);
  } else if (/^  \S/.test(l)) inExt = false;
}
flush();

for (const [c, list] of Object.entries(OVERRIDE)) for (const e of list.split(" ")) cat.set(e, c);

const byName = (a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0);
const rows = [...cat].sort(byName);
const mimes = [...mimeExt].sort(byName);
const counts = rows.reduce((o, [, c]) => ((o[c] = (o[c] ?? 0) + 1), o), {});
const out = `// SPDX-License-Identifier: RPL-1.5
// @generated by scripts/gen-filetypes.mjs from mime-db 1.54.0 (MIT, (c) Jonathan Ong, Douglas Christopher Wilson) and
// GitHub Linguist 9.8.2 languages.yml (MIT, (c) GitHub, Inc.). Do not edit by hand.
//! Built-in file types: ${rows.length} extensions -> smart folder id (${Object.entries(counts).map(([k, v]) => `${k} ${v}`).join(", ")}),
//! and ${mimes.length} MIME types -> extension. Both sorted for binary search.

#[rustfmt::skip]
pub const EXT_CATEGORY: &[(&str, &str)] = &[
${rows.map(([e, c]) => `    ("${e}", "${c}"),`).join("\n")}
];

#[rustfmt::skip]
pub const MIME_EXT: &[(&str, &str)] = &[
${mimes.map(([m, e]) => `    (${JSON.stringify(m)}, "${e}"),`).join("\n")}
];
`;
fs.writeFileSync(new URL("../crates/gdm-core/src/filetypes.rs", import.meta.url), out);
console.log(rows.length, counts, mimes.length);
