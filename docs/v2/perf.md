# GDM v2: download speed (agent PF, 2026-12-11)

Owner request: downloads as fast as the code can make them, no worse experience, quality unchanged or better.

## Method

- Engine: `gdm-get.exe` (`cargo build --release -p gdm-core`), one process per download, the full product path
  (probe, segmenter, writer thread, checkpoints, IAttachmentExecute Save, AV gate, SHA-256, rename).
- Server: `gdm-fixture.exe 8790` (fixtures/hostile, release) on loopback. `/file?size=&seed=` serves ranges;
  `rate=4000000` limits each connection (response) to 4 MB/s, the way many CDNs and file hosts throttle.
- Latency: `node bench/lat.js <port> 8790 <D>` (test harness only): a TCP proxy that delays every chunk by
  D ms each way and the connect by 2D, so a new connection plus one request costs about 4D.
- Disk: every file on D: (WD10EZEX HDD, NTFS). Bitdefender and Defender installed. C: (SSD) was not used (full).
- A/B: old build (`base` = v2 2015c33) and new build alternate inside each round, order flipped every round,
  same server, a fresh folder per run. The PC was shared with a Playwright suite and an installer build, so
  single numbers swing a lot (one run in four was 2x slower for either build); the tables give medians.
- Columns: transfer = probe to last byte flushed (gdm-get field 4); done = process start to published file;
  finalize = done - transfer (mostly Save + AV gate + SHA-256).

## Results (medians, interleaved)

| case | runs | base transfer / done | new transfer / done | change |
|---|---|---|---|---|
| (b) 1 GiB, 4 MB/s per connection, cap 8 | 5+5 | 40.2 s / 54.9 s | 36.8 s / 51.0 s | -8.5 % / -7 % (every round faster) |
| (a) 1 GiB unthrottled (HDD is the limit) | 6+6 | 15.5 s / 27.8 s | 15.8 s / 27.5 s | equal (3 connections both) |
| (d) 1 MB, RTT 200 ms (D=100), new job each | 20+20 | done 3.00 s | done 2.71 s | -0.35 s per job (17/20 pairs faster) |
| (d) 1 MB, RTT 50 ms (D=25), new job each | 30+30 | done 1.39 s | done 1.70 s | noise: AV/Save time per file swings 1-11 s |

Ideal for (b) is 33.5 s (8 x 4 MB/s): the ramp lost 6.7 s before, 3.3 s now (full speed after ~3 s instead of
~12 s). Peak connections: (b) 8 both; (a) 3 both.

Finalize (unchanged code): 1 GiB 12.3 s median (SHA-256 phase 10.3 s; 6.7 s on a quiet PC); 4 GiB one run:
transfer 62.3 s, done 104.1 s, finalize 41.9 s. Time to first byte is one probe round trip (probe body = first
segment); CPU of gdm-get for 1 GiB is 2.3-4.4 s in both builds. The SHA-256 itself is 0.55 s/GiB
(SHA-NI); the rest is the first read of the freshly MOTW-marked file: Bitdefender scans it on open and our read
waits behind the scan at ~160 MB/s (a copy of the same file without Zone.Identifier reads in 0.17 s, a second
read in the same process 0.17 s). That gate is the AV rule (N-05), not GDM code.

## What changed

1. **Ramp** (seg.rs): every 1 s instead of 2 s, the first step +1, later steps double (2 -> 3 -> 6 -> 8), still only
   while total speed rose >= 10 %. A measurement window starts only once every wanted connection is running:
   before, a step whose connection had not started yet (a slow flush blocks the loop, a split waits for its ack)
   counted as "no gain" and froze the job at 3 connections (seen twice: 92 s and 134 s runs of base in (b)).
   A 429/503 (which halves the target) now also stops the ramp; before, the ramp could add connections back.
2. **`.sha256` check beside the download** (lib.rs): it was a whole extra connection + request before the probe
   (P1 #10); it now runs concurrently, holds one connection slot like any connection (per-host limits stay
   exact), and its result is stored as soon as it arrives. It is only used at finalisation, so nothing else moves.
   It can no longer be skipped: `jobs.flags` bit `SIDECAR_CHECKED` is set only when the lookup finished (found
   or not); a pause or crash before its reply leaves it unset and the next run looks again (the old rule "first
   run only, done == 0" would have skipped it once the download ran first). A run reaches finalisation only after
   the lookup finished, so no file gets its final name with the check pending. A sync re-download clears the bit.
   Test: `g7_p1rows::p1_10_sha256_sidecar_survives_a_pause_before_its_reply` (fails with the old rule).

## Tried and dropped (measured)

- **All 8 connections at once** (IDM style): (b) -14 % transfer, but (a) +24 % transfer on the HDD (6+6 runs, every
  round slower). Fixed 3 / 4 / 8 connections unthrottled: 13.9 / 14.5 / 17.2 s: more write streams scatter an
  NTFS sparse file (each 1 MiB chunk lands far from the last) and every flush seeks. Hence the ramp keeps its
  "stop when speed does not rise" rule and its first step stays +1.
- **Pure doubling 2 -> 4 -> 8**: (b) -11 %, but (a) 4 connections were 4-8 % slower than 3 on the HDD.
- **Skip a step when the writer queue is over half full**: the queue never filled (the writer writes to the
  cache; the flush is what is slow), so the rule never fired. Removed.
- **SHA-256 overlapped with the read** (hash thread): no measurable change, the read waits for the AV anyway.

## Checked, no change needed

- Probe body is already the first segment (no extra request); h1 per segment is deliberate (G3: h2 multiplexed
  all segments on one TCP, 9.9 MB/s); keep-alive pool reuse across leases exists (`pool_max_idle_per_host` 32).
- Checkpoint 8 MiB / 2 s (E-04) is a decided durability rule; on the HDD the flush, not the interval, is the limit
  (G5). Not touched.
- gdm-media (src-tauri/src/media.rs, owner R): starts at its full connection count over 10 MiB units in order,
  no ramp: the fix does not apply.

## Ramp, second step (2026-12-25)

When the third connection brings at least 1.35 times the speed, all of them start at once. Loopback, SSD:
4 MB/s per connection 10.26 -> 9.99 s; 25 MB/s per connection 5.77 -> 5.56 s; unthrottled 1.28 -> 1.32 s (three
connections in both, noise). Not measured on an HDD.

## Ramp, third step (2026-12-26), and IDM again

The first look comes after half a second instead of a whole one, and again when the third connection clearly brings
more; anything less clear is still judged after the whole second. Against IDM 6.43.21 in Windows Sandbox (5 counted
pairs each, median of GDM/IDM): 1 GB 1.01, 100 Mbit/s 1.00, 4 MB/s per connection 1.01 (was 0.96), 25 MB/s per
connection 0.99 (was 0.93), 5 MB file 1.31; geometric mean 1.058. Same server, a virtual machine: not the Internet.

## A silent connection no longer holds the end (2026-12-26)

Real Internet, five CDNs, 5 pairs each against IDM 6.43.21 in Windows Sandbox on a ~100 Mbit/s line (IDM time / GDM
time, median): GitHub 1.02, Google 1.00, CloudFront 0.99, Fastly 0.97, Cloudflare 0.83; geometric mean 0.961. The line
is full with one connection, so nobody can win by much. A second look at Cloudflare (8 pairs, speed of every second):
0.95, and one GDM run stood at 0 B/s for 20 s with the file all but done: one connection had gone silent, its read
timeout is 60 s, and while it waited for a reply it did not answer a split, so no idle connection could help.
Now a ranged connection without a byte for 5 s (10 s before its reply starts) is replaced from the same byte, each
time in a row twice as patient, never counted as a failed try; 20 s / 40 s for an address with a query that no
redirect renews, because a signed link may have run out and its open connection may be the last (`Config::stall`, tests/stall.rs: 40 s -> under 10 s).
The runs at a steady 9 MB/s hit both programs: that is the line. After the change (8 pairs, same day): median 0.98,
slowest GDM run 35.6 s (IDM 33.9 s), no stall; two runs still ended with 3 to 5 s at 0.2 MB/s (a slow, not a silent, last
connection): pieces under 2 MiB were never split. Now idle connections share them after a second, down to 128 KiB
(tests/stall.rs: 8.4 -> 4.5 s), except for signed links, limited jobs and servers that refused a connection.
All five CDNs again with both changes (5 pairs, 2026-12-27): CloudFront 1.01, GitHub 1.01, Google 1.00, Cloudflare 0.97,
Fastly 0.97; geometric mean 0.992 (was 0.961).

`bench/bench.ps1` gives each file its own extension: named ".bin", IDM waited at a question ("save as ZIP?") for the
whole run and looked stalled. A Sandbox result of that kind was thrown away; the runs of November (docs/p0) used the
same names, so their "IDM timeout" rows are not proof of a slow IDM.

## Decided not to do (lead, 2026-12-11)

- No HTTP client shared across jobs: per-job policy and credential isolation matters more than one TLS handshake.
- No larger writer chunks for fewer HDD fragments (memory: 4 MiB x 32 connections).
