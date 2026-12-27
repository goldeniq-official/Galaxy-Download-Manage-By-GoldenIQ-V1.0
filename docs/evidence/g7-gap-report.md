# G7 gap report to the owner (G7 done-condition: "≥ 8/10 testers … or the gap list is reported to the owner")

Date: 2026-11-13. Recipient: GoldenIQ (owner). Delivered in the closing message of the G7 session and kept here.

**Why there are no tester answers:** the 2-week beta with 10 real people (≥ 5 Khmer) can only start after the
owner publishes a beta build (push + release, owner-only) and recruits the testers. No answer has been invented:
`docs/beta/answers.md` stays empty until real testers answer. The tester kit is ready (`docs/beta/README.md`).

## Gap list: where GDM v1.0 does not (yet) match IDM 6.43

| # | Gap | Impact for an IDM user | Workaround today | Recorded in |
|---|---|---|---|---|
| 1 | ~~FTP / FTPS downloads~~ **closed 2026-12-23**: `ftp://` and `ftps://` from the Add dialog, the clipboard, the command line, the browser's link menu, "Download all links" and a click on an ftp link; resume with REST (only when SIZE and MDTM still match), a saved site login only over TLS, the speed limit, Mark of the Web and the antivirus. Checked against a real server (test.rebex.net: anonymous FTP, AUTH TLS with a login, implicit FTPS on 990) | — | — | decisions 2026-12-23 |
| 2 | ~~Proxy taken from the browser's own proxy setting~~ **closed 2026-12-23** (Chrome/Edge): popup › "Use this browser's proxy in GDM" → GDM shows it → [Use it]. A fixed HTTP/SOCKS5 proxy or System; a PAC script, an HTTPS-to-proxy or SOCKS4 is named and left to Settings › Network; Firefox: manual | — | — | decisions 2026-12-23 |
| 3 | ~~POST downloads~~ **closed 2026-12-24**: a download that is a form's answer goes to GDM on a site the user allowed once in the popup ([Let GDM take form downloads from …], with the warning that the form is sent once more: never for orders or payments). GDM sends the form ONCE (no retry, no redirect, no resume); the browser's copy is cancelled only after GDM's first bytes are on disk, otherwise the browser keeps it. Forms with a file (multipart) and unclear cases (two forms or a link to the same address) stay in the browser. A paused or broken form download says to send the form again on the page | — | — | decisions 2026-12-24 |
| 4 | ~~Subtitles for video~~ **closed 2026-12-23**: one subtitle track (the site's own, or its machine captions in the video's language) is chosen in the quality list and put into the MP4/MKV/WebM file | — | — | decisions 2026-12-23 |
| 5 | ~~NTLM/Negotiate login to an intranet web server~~ **closed 2026-12-24**: a row whose own server asks for a Windows login says so, with [Use my Windows login] (per server, never automatic; taken back in Settings › Site logins). A saved site login is sent with NTLM/Negotiate when the server offers only that (a NAS with its own accounts). Same-origin only: a redirect elsewhere never gets it. Tested against the Windows SSPI server side (Negotiate, NTLM, a redirect, no grant) | — | — | decisions 2026-12-24 |
| 6 | ~~Live streams~~ **closed 2026-12-26**: an HLS live stream is recorded until it ends or the user presses "Stop and save" (`live.rs`): separate picture and sound at the same time, resumed after a pause, AES-128 too. Checked with the real ffmpeg in `g7_media.rs` on a made stream, not on a public site. Not HLS: refused with a message | — | — | decisions 2026-12-26 |
| 7 | Drag a finished file out of a toast | the row in the list can be dragged out (2026-12-25); not the toast | [Open] / [Open folder] | decisions 2026-11-13 (P3) |
| 8 | ~~Choosing which toolbar buttons show~~ **closed 2026-12-23**: right-click the toolbar (or Tasks › Toolbar buttons…) | — | — | decisions 2026-12-23 |
| 9 | PAC scripts that name SOCKS (WinHTTP limit) | such routes are refused, not silently direct | set SOCKS manually | decisions 2026-11-13 |
| 10 | Speed against IDM 6.43.21: real Internet, 5 CDNs (2026-12-27): geometric mean 0.992, equal on 3, about 3 % slower on 2; loopback in Windows Sandbox (2026-12-26): 1.058 | none to notice on a ~100 Mbit/s line; faster lines not measured | - | docs/v2/perf.md |
| 11 | Microsoft Store (MSIX) | no Store listing | NSIS installer + GitHub Releases | decisions 2026-11-13 |
| 12 | Video component install needs the owner-signed `components.json` | until published, the video install button fails | — | G7.md §8 |
| 13 | ~~Site grabber (§04 Grabber rows)~~ **closed in G9**: Tasks › Site grabber (depth, other sites, file types, a login for the start page; never opens logout/delete links, reads pages only); `crates/gdm-core/src/grab.rs`, tests `g9_grabber` (24) | — | — | decisions 2026-11-13 (G9) |

## What the owner must do for the beta measurement
Push `main`, publish a beta build and `components.json` (+ `.sig`), give the kit to 10 testers (≥ 5 Khmer) for
2 weeks, then their answers go into `docs/beta/answers.md`; ≥ 8/10 "replaces IDM" closes the beta line, otherwise
the gaps they name are added to this list.
