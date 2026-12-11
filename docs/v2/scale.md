# GDM v2: millions of downloads in the list

Owner request (GoldenIQ, 2026-12-11): "I want millions of files to be supported by our app." This part: the
list/history stays fast and correct with 1,000,000+ rows. (File types are another agent's part.)

## What changed

- **Store (schema 6, `crates/gdm-core/src/store.rs`).** New columns `cat` (smart folder id), `ext`, `host`; one
  index per sort column with the state in it (`[cat,] key, state`), partial indexes for the few unfinished rows
  (`jobs_open`, `jobs_open_url`), a trigger that clears `cat` when a name or address changes. A backup is made
  before the migration (as before); a newer schema still opens read-only. The list API is SQL: `page(lq, offset,
  limit)` (rowids from the index, then the rows), `count`, `counts` (one `GROUP BY cat, state`), `ids` (bulk and
  Shift ranges), `rows(ids)`, `queue_open`, `delete_jobs` (one transaction per batch).
- **Integrity off the start path, never removed.** A database over 64 MiB opens without the inline `quick_check`;
  the check runs on a background thread, then the daily backup. A failed check writes `gdm.db.recheck` and shows a
  banner; the next start checks first and restores the newest good backup (D-01 as before). Small databases are
  checked inline exactly as before.
- **App (`src-tauri`).** `snapshot` is gone. New commands: `list_page` (async, read-only second connection, never
  the main thread), `list_counts` (cached per revision), `list_ids`, `rows_get`, `bulk`. `tick` sends only the
  live set and the pending rows (by id). The queue scheduler reads only a queue's unfinished rows; `queue_list`
  sends a count and the first 1,000 ids. Resume all / resume after restart read the partial index. The smart
  folder column is filled on a background thread (first start after the migration: the four sort indexes are
  dropped, the column filled, the indexes built again) and again when the smart folders change (per distinct
  type + site pair, not per row).
- **Window (`src/`).** The list holds pages of 200 rows around the view (at most ~10 pages), fetched again on a
  revision change. Fixed-height windowing with a scaled scroll bar past 8M px (Chromium stops an element near
  33.5M px: a million rows at 34 px did not fit). Selection is by id; **Ctrl+A is a query** (`{k:"all", lq,
  except}`), Ctrl+click after it takes rows off. Delete / Resume / Pause / Add to queue on a selection is one
  `bulk` call (one confirmation for downloaded parts); one row still uses `job_remove`. Search waits 150 ms for
  the keys to stop. Download windows and dialogs fetch their own row by id.

## Numbers (this PC, shared with a long test run; medians of 5)

Database: 1,000,000 finished + 1,000 unfinished jobs, 2 history rows each, ~920 MB, on D: (a WD 1 TB **hard
disk**; C: is nearly full). Release build. Before = v5 code at `2015c33`, after = this branch.

| | before | after |
|---|---|---|
| open the database (warm) | 6.46 s (inline quick_check) | **1.8–4.3 ms** (check on a thread: 10–55 s on the shared hard disk, off the path) |
| app start to first page: `App::open` + 200 rows + count (backend side of "start to interactive") | `App::open` ≥ 6.5 s, then `snapshot` of 20 000 rows ≥ 4.7 s | **196 ms** |
| first list load | `list(20 000)` 4.71 s + 9.2 MB JSON + category per row | page of 100: **0.57 ms** |
| page at the end of 1M rows (sort added / name / size / progress / speed) | not reachable (20 000 cap) | 8 / 57 / 8 / 18 / 30 ms |
| Finished view, end / Smart folder (video) view, end / by name | not reachable | 36 / 8.6 / 0.6 ms |
| sidebar numbers | JS pass over 20 000 rows (wrong past 20 000) | GROUP BY 56 ms, once per revision, at most 1/s |
| count of a view | – | all 58 ms (cached), cat 3 ms, unfinished 0.02 ms |
| tick work (live + pending rows) | `rows()` = 20 000 rows each tick while a capture waits | **0.05 ms**, returns only the live set and pending rows |
| queue scheduler, per queue per second | `rows()` of 20 000 rows | 0.02 ms |
| `unfinished_job(url)` on capture | full scan | 0.012 ms (partial index) |
| search Khmer "គណិតវិទ្យា" (10 010 hits) / "file-0999" | 127 ms / 10 ms (first 20 000 only) | 64 ms / 2.6 ms |
| search a word in every row ("release.mkv" 66 733 hits, "cdn42.example") | 627 ms / 160 ms | 467 ms / 144 ms (async, see below) |
| 2-character search with no hit ("ab") / "ឯក" count | 579 ms | 691 ms / 517 ms (LIKE scan, async) |
| Ctrl+A on Finished → ids for Delete | – | 1,000,000 ids in 821 ms, in the background |
| migration v5 → v6 (backup + indexes) | – | 50 s, once |
| smart folder fill of 1M migrated rows | – | see below |

Window (Playwright, mock backend with 25 ms IPC, `?scene=huge`): scroll to 50 % / 100 % / 12.3 % of a million rows
draws that part in 56 / 58 / 52 ms; JS heap 22 MB after scrolling; at most 200 rows per request.

Not met, honestly: a search for a word that nearly every row contains (trigram lists of a million entries) or a
1–2 character search with few hits (LIKE scan) takes 0.15–0.7 s on 1M rows. It runs off the UI thread on the
read-only connection, the window waits for the keys to stop and keeps only the newest answer, so nothing freezes;
real names are rarely that uniform. A faster path would need a different index (word tokens next to trigrams) —
not done without the owner's say.

Smart folder fill (one-time, background, after the migration): row-by-row updates with the four sort indexes in
place took 23 min on the hard disk (16 min with fewer indexes); the fill now drops those four indexes, fills, and
builds them again, in batches of 500 rows (the lock is let go between them: tick and the engine never wait
long). Still 14–43 min on this shared hard disk (the cost is every row growing by ~30 bytes, i.e. the 900 MB table
rewritten; the runs varied with the other agents' disk load). It happens once, in the background: the window
works meanwhile (All / Unfinished / Finished / search are right at once; smart folder views and their numbers
fill in as it goes). On an SSD it should be far shorter (not measured: C: has no room for the 1 GB copy).

## Run it

```
GDM_SCALE_DIR=D:/gdm-scale cargo test --release -p gdm-core --test scale -- --ignored --nocapture scale_1m
GDM_SCALE_DIR=D:/gdm-scale cargo test --release -p galaxy-download-manager --test scale_app -- --ignored --nocapture
npx playwright test tests/scale.spec.ts
```

`GDM_SCALE_FRESH=1` migrates the v5 seed again. Non-ignored tests: `v6_migration_keeps_every_row`,
`list_paging_sort_search_counts` (every sort pages every row exactly once, views, Khmer/Latin/short search,
counts, batched forget, re-categorising).

## Left as they were (ceilings)

- Export writes the newest 100,000 rows (`import::MAX_ITEMS`, the import limit too).
- A Shift+click range sends at most 100,000 ids; Ctrl+A has no limit.
- A queue's file list in Settings shows the first 1,000 files; reordering is offered only while all are shown.
- `@tanstack/react-virtual` is no longer used by the list (fixed rows, scaled scroll); its removal from
  `package.json` is left to avoid a lockfile conflict with the other agents.
