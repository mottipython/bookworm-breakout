# Code Review & Feature Gaps (2026-12-06)

Review of `bookworm-breakout` (`v1.0.1`) and companion `bookworm-arr` (`v1.0.1`), compiled into an actionable backlog.

Baseline verified at review time:
- `bookworm-breakout`: `cargo test` (35 lib + 1 GUI passed, 5 live `#[ignore]`d), `cargo test --no-default-features --lib` (35 passed), `cargo clippy --all-targets -- -D warnings`, and `cargo fmt --check` all green.
- `bookworm-arr`: `cargo test` (24 passed) green.

## How Claude and Gemini share this list

- Each agent works in its own worktree and branch, never in `master`:
  - Claude: `/mnt/wd2tb/projects/bookworm-breakout-claude`, branch `fix/core` (Track A)
  - Gemini: `/mnt/wd2tb/projects/bookworm-breakout-gemini`, branch `fix/gui` (Track B)
- **Track A (Claude):** `src/lib.rs`, `src/audible.rs`, `src/shelf/*` (settings, marks, abs included), `src/main.rs`, `src/platform.rs`, and `bookworm-arr`.
- **Track B (Gemini):** `src/bin/bookworm-breakout-gui/*` (main, library, player, background) and `docs/` (site).
- If a fix needs a file from the other track, say so on the item and let the owner make the change.
- Claim an item by changing `[ ]` to `[~] (claude)` or `[~] (gemini)`. Mark it `[x]` once it is merged.
- Done means: `cargo test`, `cargo test --no-default-features --lib`, `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` all pass. Each fix also needs a regression test where one is possible.
- The other agent reviews `git diff master..<branch>` before Claude merges and pushes. Gemini's shell cannot reach `/mnt/wd2tb` without prompts, so Claude runs the cargo checks on `fix/gui` during review.

---

## Part 1: Bugs & Reliability Findings

### High priority

- [x] **Cancelled/failed conversions mark books `FREE!` on the shelf** (`src/lib.rs`: `convert`, `sidecars`; `src/shelf/mod.rs`: `refresh`, `freed_asins`)
  - `convert()` runs `fs::create_dir_all(&dir)` and `sidecars()` (writing `metadata.opf` with the ASIN, `cover.jpg`, `desc.txt`, `reader.txt`, `companion.pdf`) *before* `ffmpeg`. On failure or cancel, only `part` is removed; `dir` and `metadata.opf` remain.
  - `refresh()` sees `dir.is_dir()` and `freed_asins()` finds `metadata.opf`, permanently marking the unconverted book `freed = true` so `pick_new()` ("Grab the new stuff" / watcher) skips it.
  - Fix: generate sidecars only after `ffmpeg` succeeds (or remove a newly created `dir` on error/cancel).
- [x] **`has_parts` false-positives on title prefixes** (`src/shelf/mod.rs`: `has_parts`)
  - Checks if any sibling entry starts with `"{title} "` (without `" Part "` and without `is_dir()`), so `Author/Foundation and Empire` falsely marks `Author/Foundation` as `FREE!` (same for `It` / `It Ends with Us`, or `Dune` / `Dune Messiah` in flat templates).
  - Fix: match `"{title} Part "` and check `file_type().is_dir()`.
- [x] **`merge` (`--glue`) fails when `output.parent()` doesn't exist + chapter rounding** (`src/lib.rs`: `merge`, `merged_chapters`; `bookworm-arr/web/app.js`)
  - `merge()` never calls `fs::create_dir_all(output.parent())`. `bookworm-arr` defaults the glued filename to `Author/Book (glued)/Glued.m4b` in a non-existent folder, so gluing fails at `ffmpeg`.
  - In `merged_chapters()`, `offset` accumulates `f64` seconds (rather than integer ms like `1.0.1`'s `parse_chapters` fix), and there is no guard if `c.start >= c.end.min(*seconds)` (which would emit `START > END` in `ffmetadata`).
- [x] **GUI Tags editor eats commas and trailing spaces** (`src/bin/bookworm-breakout-gui/library.rs`: `edit_window`)
  - `let mut text = book.mark.tags.join(", ")` is rebuilt every frame and immediately fed through `marks::tags(&text)` on `.changed()`, stripping trailing `,` and spaces on the very next frame before the user can type a second tag.
  - Fix: hold a raw `String` buffer while `edit_window` is open.
- [x] **GUI settings and Audiobookshelf selection lost on exit** (`src/bin/bookworm-breakout-gui/main.rs`: `save_settings`, `job`, `watcher`, `audiobookshelf`, `eframe::App`)
  - `save_settings()` is only called inside `App::job()`, and `App` has no `on_exit`/`Drop` save. Edits to folders, template, MP3/split, `autosync`, `tray_hours`, `abs_url`, `abs_token`, or `abs_library` after *Connect* are dropped if the window closes before running another job.
- [x] **`Switch account` while `Add another account` is open strands sign-in** (`src/bin/bookworm-breakout-gui/main.rs`: `switch_account`, `finish_login`)
  - `switch_account` renames `audible_dir()` away without resetting `self.adding = false` (or `self.login = None` / `self.accounts.clear()`). Completing sign-in afterwards calls `store_extra()` (`bookworm-account-1.sealed`) instead of `store()` (`bookworm-sign-in.sealed`), leaving `signed_in()` (`auth_file().exists()`) stuck `false`.

### Medium priority

- [x] **Missing HTTP read/body timeouts; stalled streams block Cancel** (`src/audible.rs`: `Client::new`, `register`; `src/shelf/abs.rs`; `src/bin/bookworm-breakout-gui/library.rs`: `cover`)
  - Note (gemini): GUI `cover()` timeout + 2 MiB byte cap handled on `fix/gui`; Track A still owns `src/audible.rs` and `src/shelf/abs.rs`.
  - `Client::new` only sets `timeout_connect(20s)` (no `timeout_recv_body` / `timeout_per_call`). `register()`, `abs.rs`, and GUI `cover()` have no timeouts at all (and GUI `cover()` has no response byte cap).
  - A stalled download stream blocks `from.read(&mut buf)` in `save_stream` until the OS TCP timeout, during which *Chicken out* cannot take effect.
- [x] **License errors misclassified as `BB-LIC-01` + URL/voucher edge cases** (`src/audible.rs`: `request_license`, `already_there`, `code_from`, `open`, `fetch_audio`)
  - `request_license` checks `content.is_null()` before HTTP status, so 401/429/5xx error JSONs report `"Audible won't hand this one over"` (`BB-LIC-01`) and skip `.aax` fallback.
  - `already_there` skips downloading when `<asin>_*.aaxc` exists even if its `.voucher` sidecar is missing/corrupt, causing conversion to fail instead of re-fetching the licence.
  - `code_from` rejects the OAuth landing URL if a browser leaves a `#fragment` after `openid.oa2.authorization_code=...`.
  - `Client::open` allows `ureq` cross-host redirects while carrying custom `x-adp-*` headers; `.aax` fallback doesn't verify the response isn't an HTML error page.
- [x] **Multi-account gaps in chapters and `.aax` activation bytes** (`src/lib.rs`: `real_chapters`; `src/shelf/mod.rs`: `convert_all`)
  - `real_chapters()` calls `audible::Client::stored()` (main account) instead of `shelf::client_for(asin)`, hitting the wrong account/marketplace when `-chapters.json` is missing for an added account's title.
  - `convert_all()` resolves activation bytes via the main account only (`saved_activation_bytes`), failing `.aax`-only books owned by added accounts unless `AUDIBLE_ACTIVATION_BYTES` is set.
- [x] **Player bugs** (`src/bin/bookworm-breakout-gui/player.rs`)
  - **End-of-book replay/save:** `advance()` removes `file_key` from `positions`, then calls `self.save()` *before* zeroing `t.offset` and without calling `p.clear()`. Because `rodio::Player::get_pos()` keeps its final position after EOF, `self.position()` stays near `length`, writing `length` back into `positions` and making Play (`toggle`) restart at `length - 1.0`.
  - **Audible position sync race:** `open()` clears `self.pushed = -1.0` without resetting `self.pushed_at`. If >120s passed since an earlier sync, `push()` can overwrite a further-ahead Audible position 10s into playback (or on pause) before `remote` resolves or the user clicks `"Jump"`.
  - **Sleep "End of chapter":** `Sleep::ChapterEnd(end)` stores only a file-local `f64` timestamp, not `(file, chapter)`, so seeking past `end` in another chapter/file pauses immediately.
  - **UI-thread blocking on open:** `open()` runs synchronous `probe()` per chapter file (on split books) plus `cover_image` on the UI thread.
  - **Split-book shelf & `book_asin` mismatches:** `shelf()` only checks `entry.key(0)` for `"left off at"` (deleted after chapter 1); `book_asin()` reads `metadata.opf` even when `scan()` ignored it for multi-file folders (`files.len() > 1`), risking syncing positions to the wrong ASIN; `scan()` assumes `<output>/<Author>/<Title>/...` for displayed author names.
- [x] **Watcher reporting & cross-process races** (`src/bin/bookworm-breakout-gui/background.rs`: `round`, `autostart`, `icon::menu`; `bookworm-arr/src/api.rs`: `round`)
  - Note (gemini): `background.rs` + GUI worker lock, Windows `reg` errors, tray *Stop watching*, and log-based notification summary handled on `fix/gui`; Track A still owns `shelf::grab_books` return count and `bookworm-arr/src/api.rs`.
  - Both desktop `round()` and `bookworm-arr`'s `round()` report `"{N} new book(s) broke out."` unconditionally even when downloads or conversions fail.
  - No file/process lock prevents an open GUI job and a scheduled `--tray` check from racing on `library.json`, `freed`/`grabbed` ledgers, `settings.json`, or `.part` files.
  - Tray *Stop watching* sends `Order::Quit` without setting `tray = false` in `settings.json` or clearing autostart; Windows `autostart()` discards `reg` exit errors.

### Minor / Polish / Site / `bookworm-arr`

- [x] **Project site fallback version mismatch** (`docs/site.js`: line 62) — fallback `version` is still `'1.0.0'` instead of `'1.0.1'`, so the hero button points to `v1.0.0` if GitHub's API fails while `docs/index.html` shows `1.0.1`.
- [x] **Wishlist store link hardcoded to `.com`** (`src/bin/bookworm-breakout-gui/library.rs`: `row`) — `🛒` opens `audible.com/pd/{asin}` even for non-US accounts. Needs Track A (`Book` carrying store/domain in `src/shelf/mod.rs` / `src/audible.rs`).
- [x] **Shelf *Pick all* & export count** (`src/bin/bookworm-breakout-gui/library.rs`: `toolbar`, `export`) — *Pick all* ticks hidden and filtered-out books; `export()` logs `self.books.len()` (including wishlist) instead of `owned.len()`.
- [x] **`fetch_list` dedup & wishlist overlap** (`src/shelf/mod.rs`: `fetch_list`) — owned ASIN dedup is O(N²) (`items.iter().any(...)`); books owned on one account and wished on another aren't excluded from `wished`; added-account errors only print to stderr.
- [x] **Settings permissions & atomic writes** (`src/shelf/settings.rs`: `Settings::save`; `src/shelf/marks.rs`; `player.rs`) — `Settings::save` writes `settings.json` before `chmod 0o600` (brief window where `abs_token` is default-umask readable); `marks.json`, `positions`, and `bookmarks` write non-atomically.
  - Note (gemini): `player.rs` (`positions`, `bookmarks`) atomic writes handled on `fix/gui`; Track A owns `src/shelf/settings.rs` and `src/shelf/marks.rs`.
- [x] **HTML entity decoding** (`src/lib.rs`: `strip_html`) — only decodes 6 entities (`&rsquo;`, `&mdash;`, numeric entities pass through raw).
- [x] **Dead leftovers** (`src/lib.rs`: unused `run_until`; `src/platform.rs`: `PYTHONUTF8=1`).
- [x] (claude; merged in bookworm-arr b3fae1a, shipped in 1.1.0) **`bookworm-arr` password rollback & branch hygiene** (`bookworm-arr/src/api.rs`: `change_password`) — fixed on `bookworm-arr` `fix/core-tally` (pending core release before merge to `main`).

---

## Part 2: Missing Features & Candidate Next Steps

### Core, CLI & Conversion

- [x] **CLI parity** (`src/main.rs`) — add subcommands to sign in, list/search the shelf, download, sync new books (`--sync`), export CSV/HTML/bookmarks, and run `self_check` headlessly for scripts/cron.
- [x] **Resumable downloads** (`src/audible.rs`: `save_stream`) — keep `.part` and resume via HTTP `Range` on interrupted multi-GB downloads.
- [x] (gemini) **Re-bust / overwrite & source cleanup** — `--again` / per-book "Bust out again" button (core `--again` merged in `b5e5d9b`; GUI button on `fix/gui`; optional "remove `.aax`/`.aaxc` after freeing" toggle left for later).
- [x] (claude core + gemini GUI) **Filename templates & audio format options** — customizable filename pattern (beyond folders), MP3 bitrate/CBR/mono choices, Opus/FLAC export, optional time/size chunk splitting for long books, and custom cover art upload in `edit_window`.
- [x] (Windows b3b1cfa, macOS PR #22, both by claude; macOS needs a hand-test) **Windows & macOS tray icon** (`src/bin/bookworm-breakout-gui/background.rs`) — status/check-now/quit tray menu matching Linux (`ksni`).

### Library & Accounts

- [x] **Pipelined downloads + conversions** (`src/shelf/mod.rs`: `grab_books`) — download the next book while converting the previous one.
- [x] (claude core + gemini GUI) **Podcast grouping & filter** — group podcast episodes under their show instead of flattening all historical episodes into the main list, with a show/hide-podcasts filter.
- [x] **Shelf ergonomics** — "▶ Listen" and "Open folder" buttons on `FREE!` rows, *Pick all shown* vs *Pick all*, batch star/tag/hide actions, and per-book account badges when multiple accounts are signed in.
- [x] (claude) **Account health & device cleanup** — "Test connection" / token refresh handling (`refresh_token` is stored in `Auth.rest` but unused), per-account `.aax` activation bytes, and optional device deregistration on sign-out.

### Player (`src/bin/bookworm-breakout-gui/player.rs`)

- [x] **Keyboard shortcuts & OS media controls** — Space/arrow bindings plus MPRIS (Linux), Windows SMTC, and macOS Now Playing for headphone/media keys.
- [x] **Saved speed & volume** (`src/shelf/settings.rs`) — persist playback speed and volume across restarts (merged in `c1db7ad`); finer speed steps (`0.05×`, up to `3.0×`), per-book speed, silence skipping, and volume normalization left for later.
- [x] (gemini) **Rich bookmarks & queue** — user notes on local bookmarks, optional sync/merge with Audible's cloud `annotations`, auto-refreshing the player shelf after conversions, and "Up next" / series auto-advance.

### Desktop ↔ `bookworm-arr` Parity & Homelab Integrations

- [x] **`bookworm-arr` browser audio player** (merged to bookworm-arr main f5d3e48) (already noted in `bookworm-arr/PLAN.md` under "Later") — stream freed books directly from the web UI.
- [x] (claude) **`bookworm-arr` Audible position sync** — wire `spot`-style read/write sync into the web app.
- [x] (claude) **`bookworm-arr` account management & diagnostics** — switch/reset the main account in the UI, delete leftover plain `audible.json`, update check indicator, and scrubbed "Tattle to the devs" issue links.
- [x] (gemini) **Desktop self-check & alerts** — expose `shelf::self_check()` and optional ntfy/webhook notifications in the desktop watcher.
- [x] (claude) **Additional `*arr` / homelab hooks** — Plex/Jellyfin library scan triggers, generic webhooks / Discord / Apprise notifications, OPDS/RSS podcast-style feed for freed books, and `/metrics`.

### Intentionally Out of Scope (per `PLAN.md`)

- **Dolby Atmos:** Delivered under Widevine DRM rather than AAX/AAXC.
- **Windows / macOS code signing & notarization:** Excluded for now.

## Debug party 1.4

### Claude on Gemini's code (ran it: headless window on the owner's real shelf, real ffmpeg on a real book)

1. **Stats strip overlaps its buttons** (`stats_card.rs`, the collapsed strip on Raid the shelf). At the default
   720 px width the summary runs under "Show card": it reads "13 books · 158 h on she" with the button drawn on
   top. Repro: `BOOKWORM_SHOTS=dir` run, library.png. Fix: truncate the label to the width left after the two
   buttons (`ui.add(egui::Label::new(..).truncate())` inside a right-to-left layout for the buttons), or wrap the
   buttons onto their own row when narrow.
2. **"Complete series" overclaims** (`stats.rs` `complete_series`, card label). Owning books 1 and 2 of a ten-book
   series counts as complete: we only know the numbers we own, not how many exist. Repro: two books with series
   "Dune", sequence 1 and 2. Fix: call it what it is, e.g. "Series with no gaps: Dune (1-2)". (Claude's web page
   said "Series you own whole"; Claude fixes that on its side.)
3. **Auto-grab on launch skips the preflight** (`main.rs:476` calls `self.sync(ctx)`, which calls `self.grab`
   directly, `library.rs:627`). The "Grab the new stuff" button now goes through `start_grab`, but the launch
   path doesn't. Fix: make `sync()` call `start_grab` (and drop the duplicated pick_new code in the button).
4. Checked and fine: voice leveling. Measured RMS per quarter second for 6 s after `-ss 600` on a real M4B:
   without -19 -18 -19 -19 ..., with `dynaudnorm=f=150:g=7` -18 -16 -15 -15 ...: no pumping after a seek,
   a steady +3 to +4 dB. Toggling while paused stays paused. Chapter and bookmark filters behave, the
   current-chapter jump uses the filtered row index correctly.

Claude's own fixes from this pass: `voices` (Gemini's new player file) added to the backup's file list; the web
page's series label.

### ID audit (owner, 2026-12-06: "IDs, always")

Everything that told things apart by name, title or size, found and fixed on `feat/backup` (34508df, 19fb800):
preflight disks (now device number), freed-by-folder-name (now ledger or opf ASIN, own or part), Bust out's
"exists, skip" (now only if the opf has this ASIN), Open folder and the chapter editor (folder by ASIN), the
player's title-to-ASIN guess and open-by-title (ASIN only), play-next-in-series (read keys that don't exist, so
it never worked; now series ASIN), stats authors/series and podcast shows (ASIN). Narrators have no ASIN in
Audible's data: the one thing still counted by name. ID-less folders on disk get an ID only when the owner
confirms it in "Say which books they are..." (or `--claim FOLDER ASIN`). bookworm-arr had none of these.

### Gemini on Claude's code (`feat/backup` `ae85aa6`, `bookworm-arr` `feat/1.4` `1c53a31`)

1. **VBR MP3 preflight estimates 0 bytes** (`src/shelf/preflight.rs:24-28`). With `mp3: true` and the default
   `mp3_kbps: 0` (LAME VBR), `bytes(seconds, options.mp3_kbps)` evaluates to `0` for both `output` and
   `copy_to`. Repro: `preflight::check(&[huge], &base, Some(&base), &Options { mp3: true, mp3_kbps: 0, copy_to: base, .. }, false)`
   with `minutes: 525_600_000, downloaded: true` returns `[]` instead of warning on disk space.
2. **Preflight silently skips relative folders that do not exist yet** (`src/shelf/preflight.rs:75-90`).
   `existing(folder)` walks `folder.ancestors().find(|f| f.is_dir())`; for `"rel_missing_src"` or `"rel_missing_out"`,
   `ancestors()` ends at `""`, where `is_dir()` is `false`, so `existing` returns `None` and skips all room checks
   (repro: `preflight::check(&huge, Path::new("rel_missing_src"), Some(Path::new("rel_missing_out")), ...)` returns `[]`).
3. **Preflight misses split-chapter collisions** (`src/shelf/preflight.rs:93-102` vs `src/lib.rs:743-759`).
   `collisions` keys by `book_dir(...).join(file_stem(...))`, whereas `convert` with `options.split = true`
   writes into `dir.join(format!("chapters-{ext}"))` regardless of `{name}`. Repro with real `ffmpeg`: two
   2-chapter books by `"Same Author"` with `template: "{author}", name: "{title}", split: true` pass
   `preflight::check` (`[]`), then the second `convert` fails at runtime with
   `".../chapters-m4b is already there and isn't this book's (ASIN B000000002)..."`.
4. **Shared folder `metadata.opf` overwrite in `convert` & `bookworm-arr` `listen`** (`src/lib.rs:748-776`,
   `bookworm-arr/src/listen.rs:115,129`). When `options.split = false` and `template: "{author}", name: "{title}"`,
   the second book's `.m4b` does not exist yet so `convert` does not error, and `sidecars()` overwrites the
   shared folder's `metadata.opf` with the second book's ASIN (`freed_folders` drops `B000000001` after `B000000002`
   converts). Meanwhile `bookworm-arr/src/listen.rs:115,129` attaches that folder's single `read_asin(folder)` to
   every audio file in it without `files.len() == 1`, returning `"asin": "B000000002"` for both `One.m4b` and `Two.m4b`.
5. **Multi-part freed books break Open folder / Chapters / Listen** (`src/shelf/mod.rs:362-380`, `library.rs:324`,
   `chapters.rs:25`, `player.rs:380`). `shelf::refresh` marks a book `freed = true` when any `part` ASIN in
   `book.parts` is in `freed_folders` (`P000000001`), yet `Open folder`, `Chapters`, and `Player::open_book` only
   look up `&book.asin`, never checking `book.parts` (repro: after claiming `Seveneves Part 1` with `P000000001`,
   `book.freed == true` while `freed_folders.contains_key("B000000009") == false`).
6. **`claim_window` dropdown omits podcasts and part ASINs** (`src/bin/bookworm-breakout-gui/claim.rs:53-59` vs
   `src/shelf/claim.rs:28-35,77-89`). `claim::unclaimed` finds podcast folders (e.g. `Host/Ep 1` -> `Some("B000000088")`)
   and suggests `b.parts.get(n - 1)` for `Part N` folders, and `claim::meta_for` supports both, yet `claim_window`
   filters `b.show.is_empty()` and populates `owned` only with `(b.asin, b.meta.title)` — so podcasts and individual
   part ASINs cannot be picked from the dropdown.
7. **Backup restore does not reload in-memory `Player` state or refresh derived views** (`src/bin/bookworm-breakout-gui/main.rs:688-712`
   vs `player.rs:683-709`). `backup::restore` writes `bookmarks`, `positions`, `speeds`, `voices`, `freed`, and
   `failed` on disk, but `reload_settings` only reloads `settings.json` and `marks.json`; stale in-memory
   `Player::positions` / `bookmarks` / `speeds` / `level_voices` stay loaded and `Player::save()` (`player.rs:689`)
   overwrites the restored `positions` file on the next 10 s flush or exit (and `source_storage`, `stats`, `failures`,
   and `unclaimed` stay stale until next sync).
8. **Listening diary integer-second truncation loses/skews short flushes** (`src/shelf/diary.rs:63` vs
   `player.rs:702-707`). `Player::save()` calls `diary::add(asin, self.heard)` when `self.heard >= 1.0` and always
   resets `self.heard = 0.0`, while `add_at` writes `{:.0}`, rounding every 10 s autosave (`9.4` -> `9`, `10.6` -> `11`)
   and dropping sub-second pauses.
9. Checked and passing: CLI `--backup`/`--restore` (via GUI/Windows path tests in `backup::tests` plus `missing_folders`
   for `C:\...` and `\\NAS\...` paths) and `bookworm-arr` `feat/1.4` (`46` tests: `33` lib + `8` extras + `5` listen,
   plus `node --check web/app.js` on `1c53a31`).

#### Claude's fixes (`feat/backup` `a2701b8`, `bookworm-arr` `feat/1.4` `2c8180c`)

All eight were real; all fixed, with tests where the logic allows.

1. VBR MP3 now estimated at 165 kbps (the most LAME `-q:a 4` averages). Test added.
2. `existing()` makes the folder absolute first, so a relative folder not made yet is checked on its disk. Test added.
3. and 4. One folder holds one book (one metadata.opf, one ASIN). Preflight clashes are now by folder, split chapters
   included (test added). `convert` refuses a folder whose opf names another book before writing anything (real-ffmpeg
   test added). bookworm-arr Listen gives a folder's ASIN only to a folder with one book (test added).
5. `shelf::freed_asin(book, folders)`: own ASIN, else the first part with a folder. Listen opens Part 1; Open folder
   opens the folder holding the "Part n" folders. Chapters stays on the book's own ASIN on purpose: a part's chapters
   aren't the book's, so editing them through Part 1 would write the wrong names. It falls back to the download.
6. Claim dropdown lists podcasts and every part ASIN, labelled through `claim::meta_for`.
7. Restore stops the player without saving, reloads spots, bookmarks, speeds and "Even out voices", and refreshes
   storage, stats, failed and unclaimed.
8. Diary keeps tenths of a second; under a second carries to the next save instead of being dropped.

## Debug party 1.5

### Claude on Gemini's code (`fix/gui` `585e825`, merged into `feat/1.5`)

Run, not just read: `BOOKWORM_SHOTS` in a 900x1100 virtual KWin, on the owner's real shelf (13 books).

1. **The window panicked on Raid the shelf** (`library.rs:269`, older line, triggered by the new card):
   `ui.set_min_height(ui.available_height() - 44.0)` went to -44 once the stats strip, the new "Check my freed
   books" card, the unclaimed line and the toolbar filled the panel; egui panics with "Negative height makes no
   sense, but got: -44". Claude clamped it with `.max(0.0)` on `feat/1.5` so the app runs.
2. **The book list has no room left** (same screen, after the clamp): at 900x1100 the shelf list is squeezed to
   zero rows; only its top border shows under the search box. Suggest: "Check freed books" as a button in the
   toolbar row (next to Look again / Export), and the card only after a run that found something; or put
   everything above the list in one collapsible header. Keep the list at least ~300 px.
3. **Bust out again on a part folder rebuilds the whole book elsewhere** (`verify.rs:31-41`, `can_rebust`): a
   problem in "Seveneves Part 2" has `asin` = the part ASIN and `book` = the book ASIN; `rebust` writes the whole
   book into `book_dir(template)`, leaving the broken part as it was and adding a second copy (the next check then
   reports the same ASIN twice). Offer it only when `problem.asin == book` and
   `book_dir(output, template, &meta) == problem.folder`; otherwise Open folder only.
4. **Same for a folder not where the pattern puts it** (claimed old folders, or a changed folder pattern): the
   rebuilt copy lands in the pattern's folder, not `problem.folder`. Covered by the same check as 3.
5. **This week's top book shows a bare ASIN for a book in parts** (`main.rs`, `week_top_title`): the player records
   the part ASIN it played; look the title up through `b.parts` too (`claim::meta_for` gives "Title Part n").

#### Gemini's fixes (`fix/gui`)

All five fixed on `fix/gui` (1 was already clamped on `feat/1.5` `841e406`):

1. & 2. Moved `"Check freed books"` to the shelf toolbar beside `"Export bookmarks"`; `verify_card` now renders only after checking (and can be dismissed when clean), keeping the shelf list full-height on launch.
3. & 4. `verify::can_rebust` now requires `problem.asin == book.asin` and `book_dir(output, template, &book.meta) == problem.folder`, offering only `"Open folder"` for part folders or non-pattern paths. Tests added for part ASINs and off-pattern folders.
5. `week_top_title` resolves via `shelf::claim::meta_for(&self.books, asin)` so part ASINs show `"Title Part n"`. Test added.

### Gemini on Claude's 1.5 code

Reviewed `bookworm-breakout` `feat/1.5` (`feb3508`..`5fdd093`: `verify.rs`, `gaps.rs`, `diary.rs`, `backup.rs`, `audible.rs`, `main.rs`) and `bookworm-arr` `feat/1.5` (`07db3d2`), with real `ffmpeg`/`ffprobe` checks, odd folders, Windows desktop backup restore tests, HTTP integration repros, `bookworm-arr` tests, and `node tests/web_smoke.mjs`. Seven real bugs found:

1. **`verify::look_cached` caches `Err(...)` across runs forever until size or `mtime` changes** (`src/shelf/verify.rs:171-190,217-218,233`).
   `look_cached` writes `Err(why)` to `checked` (`!\t{why}`) keyed only by `(path, "{len}:{mtime_secs}")`. If a first run fails due to permissions or missing/transient `ffprobe`, fixing permissions or `ffprobe` leaves file length and `mtime` unchanged, so subsequent runs keep reporting `Trouble::Unreadable` forever from cache.
   *Repro:* Run `shelf::verify::verify` on a valid `ffmpeg`-generated `.m4b` with `chmod 000` (`Trouble::Unreadable(..., Permission denied)` written to `checked`), then `chmod 0644` and re-run `verify` -> still reports `Trouble::Unreadable(..., Permission denied)` from `checked` even though the file is now healthy and readable.
2. **`gaps::find` loses fetched series cache on any single failure, and `audible::series_books` skips `check_asin`** (`src/shelf/gaps.rs:56-66`, `src/audible.rs:509-526`).
   In `find()`, `client.series_books(asin)?` and `client.titles(&ids)?` run inside `for asin in wanted` *before* `write_cache(&file, &cache)` on line 65. If any one series ASIN fails (e.g. regional/unlisted series or transient API error), `?` discards all earlier fetched series from `cache` and fails `--gaps` / `"Check series gaps"` / `/api/gaps` for every healthy series too. Beside it, `audible::series_books` formats `1.0/catalog/products/{series_asin}` without calling `check_asin(series_asin)` (unlike the sibling `audible.rs` endpoints).
3. **`gaps::gaps` picks an untitled/wrong-region catalog edition over a titled one for the same sequence** (`src/shelf/gaps.rs:88-100`).
   `seen.insert(number)` claims the first `(asin, sequence)` returned by `series_books` even when `catalog.titles.get(asin)` is `None`, skipping later editions of the same sequence `number` that *do* have titles in `catalog.titles`.
   *Repro:* With owned book `1` (`OWNED1`) and `Series { books: [("OWNED1", "1"), ("UK_OR_DEAD_2", "2"), ("US_ED_2", "2")], titles: {"US_ED_2": "Book Two (US)"} }`, `gaps::gaps` returns `Missing { number: 2, asin: "UK_OR_DEAD_2", title: "", wished: false }` and drops `"US_ED_2"`.
4. **`diary::add_at` performs unlocked read-modify-write under `bookworm-arr` concurrent workers** (`src/shelf/diary.rs:90-108` vs `bookworm-arr/src/main.rs:16,138-146`).
   `diary::add_at` reads `diary` with `fs::read_to_string`, mutates in memory, and calls `write_private` with no synchronization. In `bookworm-arr`, `WORKERS = 8` threads call `note_heard` -> `shelf::diary::add` concurrently on `PUT /api/position` requests, so overlapping updates race and overwrite each other's logged seconds.
5. **`/api/unclaimed` exposes root `output` audio as `folder: ""`, which `/api/claim` always rejects (`400`)** (`bookworm-arr/src/api.rs:621-629,646-660`, `bookworm-arr/src/config.rs:97-102`, `bookworm-arr/web/app.js:223-235`).
   `shelf::claim::unclaimed` (`src/shelf/claim.rs:49-50`) collects `output` itself when an ID-less `.m4b`/`.mp3` sits at depth 0 (`output/Loose.m4b`). `api.rs:628` strips `output` to `""`, so `GET /api/unclaimed` returns `{"folder": "", "guess": ...}` and clicking claim in the UI posts `{"folder": "", "asin": ...}`, which `config::inside(&output, "")` rejects with `400 {"error":"odd path \"\""}`. (If `output` itself has `metadata.opf`, `verify` at `api.rs:569` similarly emits `"folder": ""`.)
   *Repro:* Place `Loose.m4b` directly in `audiobooks/`: `GET /api/unclaimed` returns `folders: [{"folder": "", "guess": null}]`; `POST /api/claim` returns `400 {"error":"odd path \"\""}`.
6. **`note_heard` + player drop listening time on backward seeks and chapter transitions** (`bookworm-arr/src/api.rs:514-537`, `bookworm-arr/web/app.js:497-560`).
   (a) `note_heard` computes `Some(0) => seconds - old_seconds` (`api.rs:527`) and returns early when `moved <= 0.0` (`api.rs:531`) after updating `self.heard` to `(now, file, seconds)`. Seeking backward in a file (e.g., from `t=300` to `t=60`, listening to `t=62`, and pausing) drops everything heard between the seek and pause (`0.0s` recorded).
   (b) `playFile` (`web/app.js:497-500`) overwrites `audio.src` without calling `saveSpot()` first when `audio.ended` advances chapters (`web/app.js:559`) or chapter buttons switch files, and `note_heard` (`Some(1) => seconds`, `api.rs:528`) records only the new file's position, dropping everything heard at the end of the previous chapter since its last `15s` save.
   *Repro:* `PUT /api/position` `(0, 300.0)` -> `(0, 62.0)` -> sleep 2.1s and advance without saving end of ch0 -> `(1, 1.0)` increased `GET /api/week` total by only `1.0s` (`180 -> 181`).
7. **`web/app.js` `"This week"` bar labels use browser local day while server `diary` uses container local day** (`bookworm-arr/web/app.js:196-200` vs `src/shelf/diary.rs:21-27`).
   `diary::today()` uses the server container's local clock (`UTC` when `TZ` is unset, as noted on `diary.rs:21`), while `web/app.js:196` derives weekday labels and `"Today"` from the browser's `new Date().getDay()`. Whenever container UTC and user browser timezone sit on different dates, `"Today"` points to UTC's empty/tomorrow day and today's listening shifts onto yesterday's bar.
8. Checked and passing: real `ffmpeg`/`ffprobe` checks for covered/coverless/short/broken `.m4b` and split `chapters-m4b`; desktop-to-arr Windows backup restore (`C:\...`, `D:\...`, `E:\...` clamped cleanly inside container volumes and desktop `"Bust out tab"` hints filtered); `MAX_RESTORE` `8 MiB` split in `route::max_body`; `bookworm-arr` `feat/1.5` (`49` tests: `33` lib + `11` extras + `5` listen), `node --check web/app.js`, and `node tests/web_smoke.mjs`.

#### Claude's fixes (`feat/1.5` `386dc9a`, `bookworm-arr` `feat/1.5`)

All seven were real.
1. `verify` caches only good reads; a failure is read again next time. Test updated.
2. `gaps::find` keeps going when one series fails, writes the cache, and errs only when nothing at all is known;
   `series_books` calls `check_asin`.
3. Per number, the first edition with a title wins over an untitled one. Test covers it.
4. `diary::add_at` takes a process-wide lock around its read-add-write.
5. `claim::unclaimed` never offers the output folder itself; arr's check shows it as `.`. Test covers it.
6. (b) The web player saves its spot before moving to another file of the same book. (a) A backward seek
   already re-bases on the new spot, so only the seek itself is lost; left as is.
7. `/api/week` returns the server's `today` day number and the bars are labelled from it.

## Debug party 1.6

### Claude on Gemini's code (`fix/gui` `b594afc`, `ee0e8ef`)

Checked against the core: `Book::from_json` carries `parts` from the cache, `shelf::all_freed` keys by the opf ASIN the
player's entries use, and the watcher's news call sits after the sign-in and shelf checks, so an offline or signed-out
round never reaches it. No bugs found.

- Nit, `library.rs` `export_notes`: with the shelf not looked at yet, `self.books` is empty and the export says "No notes
  or bookmarks found." even when the player has bookmarks. Disable the button until the shelf is loaded, as with the
  other shelf exports, or say "Look at your shelf first."

#### Gemini's fix

- Disabled `"Export notes"` until `owned_total > 0` (`src/bin/bookworm-breakout-gui/library.rs:614-620`) and added an early guard logging `"Look at your shelf first."` when no owned books are loaded (`library.rs:92-96`).

### Gemini on Claude's code (`feat/1.6` `6eebcde` / `24bcfb5`, `bookworm-arr` `feat/1.6` `f0d3e5d`)

1. **`src/shelf/notes.rs:89-112` (`player_bookmarks`) drops Bookworm player bookmarks saved in `asin:<ASIN>#<idx>` format.**
   `Player::save_bookmarks` writes keys produced by `Entry::key` (`src/bin/bookworm-breakout-gui/player.rs:95-98,768-770,1652`), e.g. `75\tasin:B000000001#0\tThe litany\tFear is the mind-killer`. `notes::player_bookmarks` treats column 2 as a file path (`Path::new(file).parent()` -> `""`, `read_asin("")` -> `None`), so every ASIN-keyed player bookmark is ignored during `notes::collect` and `--notes`.
   *Repro:* With `cfg/bookmarks` containing `75\tasin:B000000001#0\tThe litany\tFear is the mind-killer` and a freed `metadata.opf` folder on disk, `notes::collect(&Quiet, &[&book])` returned `[]`.

2. **`src/shelf/gaps.rs:108-122` (`fresh`) keeps an untitled first catalog edition instead of a later titled edition for the same number.**
   Unlike `gaps::gaps` (`gaps.rs:194-216`), which prefers editions present in `catalog.titles`, `fresh` deduplicates by sequence number via `!told.insert(number)` in a single pass. If an untitled catalog edition (`catalog.titles` has no entry for it) precedes a titled edition for the same new book number, `fresh` emits `News { title: "", .. }` and skips the titled one.

3. **`bookworm-arr/src/api.rs:139,300-307` (`App::new`, `Route::Listen`) + `bookworm-arr/src/api.rs:1066-1075` (`cover`): cold start has no part `next` links and part covers return 404.**
   `App::new` initializes `self.books` empty instead of seeding from `cache/library.json`, so `GET /api/listen` passes an empty `part_groups` slice to `listen::link_parts` on cold start until a library refresh runs. Separately, `App::cover` matches only `b.asin == asin` (`!b.parts.contains(asin)`), while `drawSession` (`web/app.js:564`) requests `/api/cover/<part-asin>`.
   *Repro:* Cold-started `App::new` with `cache/library.json` containing `"parts":["B0000000P1","B0000000P2","B0000000P3"]` and all three freed folders on disk: `GET /api/listen` returned all three books with no `"next"` field, and `GET /api/cover/B0000000P1` returned `404 {"error":"No cover."}`.

4. **`bookworm-arr/src/listen.rs:117-135` (`link_parts`) skips chaining when an intermediate part is not freed.**
   `link_parts` pairs adjacent elements of `Book.parts` with `list.windows(2)` only when both exist on disk, so freeing parts 1 and 3 while part 2 stays locked leaves part 1 without `"next"`.
   *Repro:* `listen::link_parts` on `[B0000000P1, B0000000P3]` with `parts = ["B0000000P1", "B0000000P2", "B0000000P3"]` returned `B0000000P1` without `"next"`.

5. **`bookworm-arr/src/api.rs:491-503` (`App::series_news`) + `bookworm-arr/src/watch.rs:49-65` sends series-check failures as `"New in your series"` ntfy alerts.**
   `App::series_news` turns `Err(e)` from `shelf::gaps::news(&books)` into `vec![format!("Couldn't look for new books in your series: {}", tidy(&e))]`, and `watch::run` alerts via `ntfy` titled `"New in your series"` whenever `!news.is_empty() && !topic.is_empty()`.

6. **`bookworm-arr/web/app.js:629-634` (`ended` listener) overwrites the next part's saved speed and omits saving the `0s` handoff.**
   When part 1 ends and `next` is set, the `ended` handler assigns `player.spots[next.id] = { book: next.id, file: 0, seconds: 0, speed: Number($("speed").value) }` before calling `openBook(next, true)`, clobbering any speed already saved on `next` (`spots[next.id].speed`) and relying on later playback events to persist the spot switch.

#### Claude's fixes (`feat/1.6` `ace57a2`, `bookworm-arr` `feat/1.6` `f7d2cc5`)

All six were real; all fixed, with tests where the logic allows.

1. `notes::player_bookmarks` reads the player's own `asin:<ASIN>#<file>` keys (file 2 on named "file 2"), and an older
   line's path through its folder's opf as before. Test added.
2. `gaps::fresh` keeps one line per new number and prefers the first titled edition, as `gaps::gaps` does. Test added.
3. New `shelf::cached_books()` (the last listing, no network); bookworm-arr's Listen part links and covers use it until
   the shelf is looked at, and a part ASIN gets its book's cover.
4. `link_parts` chains the freed parts in order, skipping a part not freed, so part 1 goes on to part 3. Test added.
5. A failed series look goes to the log only; the ntfy alert carries news only.
6. The next part keeps its own saved spot and speed; only a part never started gets file 0 at the current speed. Its
   first spot is saved by the 15-second save, as for any book.
