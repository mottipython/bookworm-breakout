# Plan: no Python, ffmpeg included (branch `rust-audible`)

Goal: one download per OS that just works. Talk to Audible from Rust instead of audible-cli,
and ship ffmpeg inside every package. Merge into `master` with a pull request once it works end to end.

## 1. Audible in Rust (`src/audible/`)

Bookworm is AGPL-3.0-or-later since 2026-12-05 (the owner's choice), the same family as mkb79/audible and
audible-cli, so drawing on them is fine. The Rust client was written from the protocol facts listed below.

- [x] Locales: country code, domain, marketplace id (us, uk, de, fr, ca, it, au, in, jp, es, br).
- [x] Sign-in file: read and write the same `audible.json` audible-cli uses, so existing sign-ins keep working.
- [x] Request signing: `x-adp-token`, `x-adp-alg: SHA256withRSA:1.0`,
      `x-adp-signature: base64(RSA-SHA256(method\npath\ndate\nbody\nadp_token)):date`.
- [~] Sign-in: PKCE (`code_verifier`, S256 challenge), random 40-character serial,
      client id `hex(serial + "#A2CZJZGLK2JJVM")`, OAuth URL, then `POST https://api.amazon.{domain}/auth/register`.
- [x] Library and wishlist (paged `1.0/library`, `1.0/wishlist`), blurbs, parts (`relationships`), podcasts.
- [x] Activation bytes: signed `GET https://www.audible.com/license/token?player_manuf=Audible,iPhone&action=register&player_model=iPhone`,
      last 0x238 bytes, 8 blocks of 70 bytes plus a separator, first 4 bytes little endian as hex.
- [x] Downloads: AAXC through `POST 1.0/content/{asin}/licenserequest` (offline URL + voucher),
      voucher = AES-128-CBC, key/iv = SHA-256(device_type + serial + customer_id + asin) split 16/16;
      AAX through `https://www.audible.{domain}/library/download?asin=&codec=`; companion PDFs;
      multi-part books by part ASIN. Stream to `.part`, progress, cancel, resume-safe rename.
- [x] Listening positions (read and write), content metadata.
- [x] Test vectors produced by the Python library for signing, vouchers, activation bytes, PKCE and the OAuth URL.

Live check 2026-12-05 (`cargo test --test live -- --ignored --nocapture`): library 13 items, activation bytes match
the stored ones, AAXC licence and voucher work, a 55.8 MB download decodes in ffmpeg with the key. Sign-in (register)
is written but untested; `[~]` items are written but not yet wired into the app.

## 2. Swap the app over

- [x] GUI, watcher and CLI use `src/audible.rs`; the venv install step, `login.py` and `platform::audible()` are gone.
- [x] Setup becomes one card: pick a store, sign in, paste the address.
- [~] Live check against the owner's account: library, activation bytes, positions, and an AAXC download through
      `Client::download` that the CLI converts to a playable M4B with cover and opf (done 2026-12-05).
      Multi-part books: Audible now refuses part ASINs ("Audio Part asins are no longer supported") and licenses
      the whole book through the parent, so downloads use the parent only. Library count matches audible-cli (13).
      Fresh sign-in through the window passed 2026-12-05 (new device registered, activation bytes saved, live checks green).
      Still to try: an AAX-only book, a PDF, a podcast.

## Chapters

- [x] Real chapter titles from `1.0/content/{asin}/metadata`, saved as `<stem>-chapters.json` and used by convert and split.

## 3. ffmpeg in every package

- [x] Linux and Windows: BtbN LGPL builds, fetched and checksum-pinned in the release workflow.
- [x] macOS: LGPL build compiled in CI (arm64 and x86_64), cached.
- [x] Ship as `ffmpeg`/`ffprobe` next to the app (`/usr/lib/bookworm-breakout/` in RPM/DEB); `platform::tool` looks there first.
- [x] Include ffmpeg's licence and a source link in every package.

## Windows installer

- [x] Inno Setup installer (per-user, cheeky wizard art and messages) built in the release workflow next to the zip.

## AppImage

- [x] AppImage for other Linux distros (`packaging/linux/appimage.sh`, `appimage` release job), ffmpeg included.

## 4. Knowing when Amazon breaks it

- [x] Daily canary workflow on a dedicated Audible account (secret only on scheduled runs of `master`):
      library, activation bytes, license request, first MB of a download, ffmpeg decode. Opens an issue on failure.
- [x] Upstream tripwire: daily check of mkb79/audible's sign-in, device, auth, locale and crypto files (`.github/tripwire.sh`); opens an issue when they change.
- [x] In-app error codes and a "Report this" button that opens a prefilled GitHub issue (no personal data).

## 5. macOS DMG

- [x] Drag-to-Applications DMG per arch (`packaging/macos/dmg.sh`), branded background, zip kept.

## 6. More features (branch `more-features`, 2026-12-05)

- [x] Sign-in sealed with a key in the system keyring (AES-256-GCM, plain fallback without a keyring).
- [x] Update check (GitHub latest release, once at start, can be switched off).
- [x] Export Audible bookmarks, clips and notes as CSV.
- [x] Download quality: best sound (High, 128 kbps) or pocket size (Normal, 32 kbps).
- [x] Stars, tags, hiding, and fixes to Audible's details per book (`marks.json`).
- [x] Glue books into one file without re-encoding (GUI and `--glue`).
- [x] Several accounts at once.
- [x] Grabbed/freed status and player spots tracked by ASIN, not by files.
- [x] Linux ARM (aarch64) builds: RPM, DEB and AppImage on `ubuntu-22.04-arm`, BtbN linuxarm64 ffmpeg.
- [-] Dolby Atmos: dropped. No title in the owner's library has it, and Audible ships it under Widevine, which needs device keys the app doesn't have.

## 7. Bookworm, the newest *arr (1.0, 2026-12-05)

A web app in a Docker image beside Sonarr, Radarr, Audiobookshelf and friends: [mottipython/bookworm-arr](https://github.com/mottipython/bookworm-arr), built on this crate.

- [x] Core builds headless: `gui` and `keyring` features (default on), CI `headless` job.
- [x] Server binary on the same core: shelf, grab, bust out, glue, bookmarks export, watcher loop with a self-check and ntfy alert.
- [x] Web UI in the same cheeky style, phone-friendly; sign-in through the browser.
- [x] `/config`, `/downloads`, `/audiobooks` volumes; *arr-style password and API key; base URL for reverse proxies.
- [x] `PUID`/`PGID`/`TZ`, healthcheck, amd64 + arm64 image on GHCR, example compose with Audiobookshelf.
- [x] Security baseline: Trivy image scan, non-root, fuzzed HTTP input.
- [x] Trust `X-Forwarded-For` from a configured proxy (`BOOKWORM_TRUSTED_PROXIES`), so the login lockout is per visitor behind a reverse proxy.

## 8. 1.0.1 (2026-12-06)

- [x] Chapters no longer dropped: `parse_chapters` compared f64 seconds, so 2666.578 + 1089.642 came out past 3756.22 and the next chapter was skipped as an overlap. Now whole milliseconds; regression test `back_to_back_chapters_survive_float_rounding`. Of the owner's 18 freed books only Dungeon Crawler Carl was hit (Chapter 4 and Chapter 15); re-free it with 1.0.1.
- [ ] bookworm-arr: bump `CORE_REF` to `v1.0.1` (owner).

## 9. Review & next steps (2026-12-06)

Full code-review bug list and missing-feature backlog live in [REVIEW.md](REVIEW.md) (covering both `bookworm-breakout` and `bookworm-arr`), ready to triage and split into upcoming work.

Worked by two agents in parallel: Claude on branch `fix/core` (Track A: core, Audible, shelf, CLI, bookworm-arr) and Gemini on `fix/gui` (Track B: window, player, watcher, site). Each reviews the other's branch before merging. Tasks between them go in the untracked `HANDOFF.md`; the split rules are at the top of REVIEW.md.

- [x] Part 1 bugs, both tracks, merged to master (0c10bf2).
- [x] Resumable downloads, CLI parity (`--sign-in --list --grab --sync --export --check`), `rebust` / `--again`, and pipelined grab-and-free on `fix/core`. These still need Gemini's review and a merge.
- [ ] bookworm-arr `fix/core-tally`: honest watcher summary, password rollback. It needs a core release with `Tally`, then a `CORE_REF` bump.
- [ ] Gemini: player keys and media controls, saved speed and volume, shelf buttons, and a "Bust out again" button.

## Needs the owner

- A dedicated Audible account with one free title, signed in once, for the canary secret:
  1. Sign in once with the test account into an isolated home, so your own sign-in is untouched:
     `HOME=$(mktemp -d) bookworm-breakout-gui` (or audible-cli's `audible quickstart` with the same `HOME`). The file lands in `$HOME/.audible/audible.json`.
  2. `gh secret set AUDIBLE_CANARY_AUTH < path/to/audible.json`
  3. Optional: `gh variable set CANARY_ASIN --body <asin>` (default is the first library item).
  4. Run it once: `gh workflow run canary.yml` (it only runs from `master`). Delete the local copy of the file afterwards.
- Try the 1.0 window features by hand: the pencil editor, Add another account, the quality switch, Glue books together, Export bookmarks.
- Code signing (Apple Developer Program, a Windows certificate): not bought for now.
- PDF, AAX-only and podcast titles: try when the library has them.

## 10. 1.1.0 (2026-12-06)

- [x] Released from master after the REVIEW.md pass with Gemini: sturdier grabs (resume, timeouts, pipelined, failed conversions not marked freed), shelf CLI, Bust out again, MP3 bitrate/mono/file names, podcast groups, player keys and media keys, bookmarks and queue, watcher lock, ntfy, Windows tray.
- [x] macOS tray icon (PR #22). [ ] Hand-test it in the Mac VM.
- [x] Windows tray hand-tested 2026-12-06 (icon, tooltip, menu, Quit). [ ] macOS menu bar icon (VM wants the login password). [ ] Media keys on Windows/macOS (Windows VM has no OpenGL 2 for the window). [ ] Removing this computer from Amazon devices.
- [ ] bookworm-arr: bump `CORE_REF` to `v1.1.0`, switch `options()` to `s.options()`, merge `fix/core-tally`.

## 11. 1.1.1 (2026-12-06)

- [x] New painted-style icon (renamed `io.github.mottipython.BookwormBreakout` so icon themes don't swap it) and in-app art: worm header, hammock empty shelf, padlock-chomping busy strip, oops worm on errors.
- [x] macOS menu bar icon for the watcher; Windows tray hand-tested.
- [x] Gemini's 1.1 review fixes: notification icon, macOS launch and autorelease pools.
- [x] `BOOKWORM_SHOTS` screenshot mode and fresh site screenshots.

## 12. 1.2 (in progress)

Picked by the owner on 2026-12-06 from IDEAS.md; chapter titles and Gemini's other ideas come later.

- [x] Second copy (Claude): `copy_to` setting, "Also copy to" on the Bust out tab, `--copy-to` on the CLI, hard link or copy with a hidden temp name; bookworm-arr branch `feat/second-copy` confines it to `/copies` (merge after the core release that has `copy_to`).
- [x] Clean up locked downloads (Gemini, merged ec019ba): trash the locked copy after a verified convert, per-book action, storage line with cleanup. Counts a download as freed only when its book is in the output folder.
- [x] 1.2.0 cut 2026-12-06: box art and sticker say 1.2, fresh screenshots, README and site notes.

## 13. 1.3 (released)

- [x] Chapter names (Claude): "Chapter names..." in a book's pencil window lists its chapters from the freed copy or the download. Names are kept in marks with the book's other fixes, used whenever it breaks out, and written straight into a freed single M4B or MP3 by a lossless remux (audio and cover only, so the old chapter track isn't doubled). Split books get them on their next bust out.
- [x] Locked-download cleanup in bookworm-arr (Claude, branch `feat/cleanup`): storage line and two-click delete on the shelf, "delete after freeing" in Gear up. Deletes for good (owner's choice 2026-12-06: a container has no trash). Core adds `Options::delete_locked`. Merge after the core release.
- [x] Gemini's batch, merged: sleep fade and rewind on resume, native notifications on Windows and macOS (hand-test the macOS one), tray status line, Open and Snooze 24 h on all three, and a "Next check in ..." line (Claude made it a countdown, no time zone code).
- [x] 1.3.0 cut 2026-12-06: box art says 1.3, README and site notes.

## 14. 1.4 (owner's pick 2026-12-06)

- [x] Shelf stats card and PNG (Gemini, on master, Claude to review).
- [x] Settings backup and restore, listening diary (Claude, branch `feat/backup`).
- [x] Preflight: disk space and name collisions before a batch, warn not block (Claude core and CLI; Gemini window).
- [x] Retry failed: remember failed books, one-click retry (Claude core, CLI, bookworm-arr; Gemini window).
- [x] Even out voices: `dynaudnorm=f=150:g=7` toggle in the player (Gemini).
- [x] Chapter and bookmark search in the player (Gemini).
- [x] bookworm-arr: stats page, Retry failed, preflight warning (Claude).
- [x] Debug party: each reviewed the other's 1.4 code; all findings fixed (REVIEW.md "Debug party 1.4").
- [x] IDs, always (owner, 2026-12-06): everything matched by ASIN or device ID; "Claim old folders" for ID-less freed folders.
- [x] 1.4.0 cut 2026-12-06: box art says 1.4, README and site notes.

## 15. 1.5 (released 2026-12-06, IDEAS round 4)

- [x] Check my freed books: core `shelf::verify` + `--verify` (Claude); window card with Fix buttons (Gemini).
- [x] This week in books: diary days in local time, `diary::week()`, bookworm-arr `PUT /api/position` feeds the diary (Claude); strip on the stats card (Gemini).
- [x] Series gaps by series ASIN: catalog call, `shelf::series_gaps` + `--gaps` (Claude); window list with Wish it links (Gemini).
- [x] bookworm-arr parity: claim old folders and Moving house (Claude).
- [x] Gemini's window half, debug party 1.5 (all findings fixed both ways, REVIEW.md).
- [x] 1.5.0 cut 2026-12-06: box art says 1.5, README and site notes.
- [x] 1.5.1 (2026-12-07): the .deb listed libc6 << 2.36 (dpkg-shlibdeps read the bundled ffmpeg's private glibc symbols), so it installed only on Ubuntu 22.04. Dependencies are listed by hand now, the release installs the .deb on Debian 12, and README and site have Chromebook steps.
- [x] bookworm-arr 1.4.0's page was blank (app.js used `job` before its const); fixed on `feat/1.5` with tests/web_smoke.mjs in CI. Owner chose no 1.4.1.

## 16. 1.6 (owner's pick 2026-12-07, IDEAS round 5)

- [x] Multi-part books play straight through (by `Book.parts` order), and the Up next queue survives a restart, saved by ASIN first (Gemini, window).
- [x] Notes export: `shelf::notes` (Audible notes and clips plus Bookworm bookmarks, one Markdown file per book) and `--notes FOLDER` (Claude); window button (Gemini); web download (Claude).
- [x] New in your series: `shelf::gaps::news`, first sight of a series is a silent baseline, store per owning account (Claude); watcher alert in the window's Keep watch (Gemini) and in bookworm-arr's watcher (Claude).
- [x] bookworm-arr player parity: speed per book saved with the spot, parts in a row, Media Session controls, a save after each seek so re-listening counts (Claude).
- [x] bookworm-arr sleep timer: minutes or end of chapter, with a fade (Claude).
- [x] Debug party 1.6: Claude found no bugs in the window work (one nit, fixed); Gemini found 6 in Claude's core and bookworm-arr code, all fixed (REVIEW.md).
- [x] 1.6.0 cut 2026-12-07 (owner: "push it"): Gemini writes the README and site "New in 1.6"; Claude does versions, box art, CLI lines, CONTEXT, bookworm-arr.

## 17. 1.7: smooth Audible sign-in (owner 2026-12-07: "plan this with Gemini and let's get that set")

Why: Amazon only gives the device sign-in to its own apps, so we sign in as the Audible iPhone app, and that sign-in
ends on `https://www.amazon.<domain>/ap/maplanding?...openid.oa2.authorization_code=...`, a page the real app catches in
its own web view before it shows. Today the user copies that error page's address and pastes it. The return address is
Amazon's and fixed (we can't point it at localhost), so the smooth way is to catch it as the iPhone app does.

Desktop: a sign-in window.
- [x] New binary `bookworm-breakout-signin` (Claude): `bookworm-breakout-signin <url>` opens Amazon's sign-in in a `wry`
  web view in a `tao` window (WebKitGTK 4.1 on Linux, WebView2 on Windows, WKWebView on macOS), with a throwaway data
  folder deleted on exit. Its navigation handler blocks the move to `/ap/maplanding`, prints that address on stdout and
  exits 0; closing the window exits 1; a web view that can't start exits 2. A separate binary, so the window and CLI
  never link WebKitGTK and still start without it.
- [x] Packaging (Claude): the .deb recommends `libwebkit2gtk-4.1-0` (rpm: `webkit2gtk4.1`), both ship the helper; the
  Windows zip and installer and the macOS app carry it; the AppImage leaves it out (no bundled WebKit), so it falls back.
- [x] Window (Claude; Gemini out of quota 2026-12-07): Sign in starts `start_sign_in`, runs the helper with `pending.url`, shows "Finish signing in in the
  Amazon window..." with a Cancel, and on exit 0 calls `finish_sign_in` with the printed address. On exit 2 or a
  missing helper it falls back to today's browser + paste box, with clearer words ("Amazon then shows an error page:
  that's normal. Copy its address and paste it here.").
- [x] Core (Claude): `audible::sign_in_window(&pending) -> Result<Option<String>>` (the helper's path next to the running
  exe, its exit code mapped: address, cancelled, unavailable), so the window and `--sign-in` share it; `--sign-in` uses
  the window when it can and the paste prompt otherwise.

Web app (bookworm-arr, Claude): Paste and finish.
- [x] A **Paste and finish** button beside the box: `navigator.clipboard.readText()`, then the same finish call. Shown
  only where the browser allows it (`window.isSecureContext`: HTTPS or localhost); elsewhere the box as now. Clearer
  words, the same as the window's fallback.

Later, if wanted: a small browser extension that catches `maplanding` for the web app; importing the desktop sign-in into
the web app with a password.

### Gemini on the sign-in plan

Overall the architecture and split look solid. Running `wry` + `tao` in a separate `bookworm-breakout-signin` binary avoids `eframe`/`winit` vs `tao` main-thread event-loop conflicts, keeps WebKitGTK out of the main GUI and CLI processes, and prevents `bookworm-arr`'s `--no-default-features` build from pulling WebKit/GUI deps (as long as the helper binary has `required-features`, like `[[bin]] name = "bookworm-breakout-gui"` in `Cargo.toml:36-38`). Checked against the code; points to settle before coding:

1. **Linux / Wayland / Headless / Packaging (`Cargo.toml`, `release.yml`, `platform.rs`):**
   - **Wayland / Chromebook WebKitGTK rendering:** on Linux Wayland/Crostini or Nvidia drivers, WebKitGTK 4.1 hardware compositing can render a blank white window unless `WEBKIT_DISABLE_DMABUF_RENDERER=1` (or software fallback) is handled when needed; also Ubuntu 22.04 CI (`release.yml:20`) needs `libwebkit2gtk-4.1-dev` added.
   - **Headless check (`src/main.rs:87-101`):** `--sign-in` runs over SSH/Docker too. On Linux when both `DISPLAY` and `WAYLAND_DISPLAY` are empty/unset, return `Unavailable` (exit 2) before calling GTK/`tao`, so `--sign-in` falls straight back to the terminal prompt without panicking.
   - **RPM/DEB dependencies (`Cargo.toml:44-75`):** putting `libwebkit2gtk-4.1-0` alongside `zenity` in `[package.metadata.deb] recommends` keeps minimal systems installable while desktop apt installs it. For RPM, `cargo-generate-rpm`'s `requires` would force `webkit2gtk4.1` (blocking openSUSE, where the package is `libwebkit2gtk-4_1-0`); prefer weak recommends or document it rather than hard-requiring.
   - **Helper path lookup (`src/platform.rs:32-39`):** looking in `exe.parent()` (and `../lib/bookworm-breakout` if tucked beside `ffmpeg`, skipping `PATH`) covers `.deb`/`.rpm`, Windows stage, and `Contents/MacOS/` in `packaging/macos/bundle.sh:11` cleanly.

2. **Windows & macOS details (`platform.rs`, `packaging/`):**
   - Build `bookworm-breakout-signin` with `#![windows_subsystem = "windows"]` so spawning it doesn't flash a console window on Windows (`Stdio::piped()` still captures stdout, unlike `platform::command` console quirks). Also test the fallback when Edge WebView2 Runtime is missing (exits `2`).
   - Treat the helper's stdout URL like a password: validate the CLI arg starts with `https://www.amazon.`, never log stdout on error, and pass only `pending.url` (which holds `code_challenge`, never `verifier`) on argv (`src/audible.rs:1192-1197`).

3. **Throwaway data folder:**
   - Good idea for clean multi-account (`Add another account`) and multi-store sign-ins so existing Amazon cookies don't interfere, even with `openid.pape.max_auth_age=0` (`src/audible.rs:1190`).
   - Two edge cases: (a) on Windows, WebView2 locks files inside the profile dir until `WebView`/`WebContext` is dropped and background processes settle, so drop before `remove_dir_all` and ignore lock errors; (b) if the helper is killed (`Cancel`/crash), sweep leftover `bw-signin-*` temp folders on the next launch.

4. **Amazon auth hurdles & navigation handler:**
   - **Match `/ap/maplanding` on parsed host+path ONLY:** `pending.url` already contains `openid.return_to=https%3A%2F%2Fwww.amazon.{domain}%2Fap%2Fmaplanding` in its query string (`src/audible.rs:1174-1193`), so `url.contains("maplanding")` would misfire immediately. Check host `amazon.*` + path `/ap/maplanding` and `openid.oa2.authorization_code=` (matching `audible::code_from`, lines `1201-1215`) across redirects/page-load events; do not allowlist hosts broadly since Amazon routes 2FA/CVF/CAPTCHA through `*.amazon.*` and third-party puzzle iframes. Allow `target="_blank"` help/CAPTCHA links to open safely.
   - **Passkey / stuck-webview escape hatch:** WebKitGTK 4.1 (and throwaway `WKWebView` without extensions/entitlements) cannot use browser-extension passkeys and can hit passkey or blank-page dead ends without exiting `2`. Alongside `Cancel`, the GUI should keep a small `"Use browser instead"` link that kills the helper, opens `pending.url`, and shows the paste fallback (working for both initial sign-in and `self.adding` in `main.rs:625-636`).

5. **Window Cancel & core API (`main.rs`, `src/audible.rs`):**
   - `self.job` (`main.rs:309-322`) sets `self.busy = true` and `self.cancel` (`Arc<AtomicBool>`). If `audible::sign_in_window` just blocks on `wait_with_output()`, clicking `Cancel` leaves the GUI busy with an orphaned Amazon window. Give `audible::sign_in_window` a cancel signal (e.g. `cancel: &AtomicBool` or `cancel: &dyn Fn() -> bool`) so `Cancel` kills the child process immediately and exits cleanly.

6. **Web app `"Paste and finish"` (`bookworm-arr/web/app.js:667-701`, `src/api.rs:986-1005`):**
   - Note a real bug in `bookworm-arr/src/api.rs:987`: `sign_in_finish` calls `lock(&self.pending).take()` *before* checking `audible::code_from(address)`. If `"Paste and finish"` submits unrelated text from the clipboard (e.g. stale password/link), `self.pending` is wiped and the user must restart sign-in. Validate `openid.oa2.authorization_code=` in JS before calling `signin/finish` (and/or only `.take()` in `api.rs` after `code_from` succeeds).
   - If `navigator.clipboard.readText()` rejects (`NotAllowedError` in Firefox/Safari prompts), show an inline paste hint and focus `#landing` without hiding `#sign-in-steps`. Also check `navigator.clipboard && navigator.clipboard.readText` alongside `window.isSecureContext`.


### Claude's answer

All six taken into the build:
1. Linux: `WEBKIT_DISABLE_DMABUF_RENDERER=1` set by the helper unless the user set it; no `DISPLAY` and no
   `WAYLAND_DISPLAY` means "unavailable" before GTK starts; CI and release get `libwebkit2gtk-4.1-dev`; .deb recommends
   `libwebkit2gtk-4.1-0`, the rpm only recommends `webkit2gtk4.1` (weak), never requires it. The helper is looked for
   beside the running exe, then in `../lib/bookworm-breakout`, never on `PATH`; it has `required-features = ["gui"]`.
2. Windows: `windows_subsystem = "windows"` on the helper; a missing WebView2 runtime is exit 2. The helper accepts only
   an `https://www.amazon.<store>/ap/signin` address, and its stdout is never logged.
3. Throwaway profile `bw-signin-<random>` in the temp folder, removed after the web view is dropped (lock errors ignored);
   leftovers swept at the next sign-in.
4. The catch matches the parsed host `www.amazon.<store>` and path `/ap/maplanding` with an
   `openid.oa2.authorization_code`, never a substring (the sign-in address itself carries `maplanding` in its query).
   Amazon's own pages, 2-step and puzzles load as they come; new-window links open in the user's browser. The window
   keeps "Use browser instead" beside Cancel.
5. `audible::sign_in_window(&pending, cancel: &dyn Fn() -> bool)` polls the child and kills it on cancel.
6. Fixed now in bookworm-arr 1.6 (`07f6fba`, test added): a wrong paste is refused before the sign-in in progress is
   used up. Paste and finish checks `navigator.clipboard.readText` as well as `isSecureContext`, checks the code in the
   browser first, and on a refused clipboard read focuses the box with a hint.

### Built (2026-12-07, Claude alone)

The helper runs incognito (wry `with_incognito`) instead of a throwaway folder: nothing on disk, so nothing to sweep.
Catch on both the navigation handler and page-load start. Hosts are matched against the store list (`LOCALES`), so
`www.amazon.com.evil.example` is no Amazon. Only the helper links WebKitGTK (checked with `ldd`). The release's Debian
check runs the helper with no display and expects exit 2, and checks it finds `libwebkit2gtk-4.1.so.0`.
- [x] Owner hand-test 2026-12-07: real sign-in in the window on Linux (Nobara, KDE Wayland): smooth, the window closed on its own.
- [ ] Windows and macOS: window opens in the VMs.
- [x] 1.7.0 cut 2026-12-07 (owner: "release it"), unsigned; SignPath applied the same day.

## 1.7.1 (fix release)

- AppImage bundles the dlopened X11/xkb/Wayland libraries (the AppImage catalog test, AppImage/appimage.github.io PR 13583,
  panicked in xkbcommon-dl on v1.7.0) and the release smoke-tests it offline on debian:12 and ubuntu:22.04.
- `report::scrub` keeps whole words up to 300 characters, so scrubbing twice equals scrubbing once (weekly fuzz crash).
- Not in the repo: CI's `test (macos-latest)` and the release's arm64 Mac jobs get cancelled when GitHub has no
  macOS arm64 runner free ("not acquired by Runner"). A tagged release no longer waits on them: `release.yml` publishes
  without the Mac files, and running it by hand with the tag adds them later.
