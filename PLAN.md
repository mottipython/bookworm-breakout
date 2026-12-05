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

## 7. Bookworm, the newest *arr (0.10)

A web app in a Docker image that sits beside Sonarr, Radarr, Audiobookshelf and friends.

- [x] Core builds headless: `gui` and `keyring` features (default on), CI `headless` job.
- [~] Headless server binary (`bookworm-arr`, its own repo, path dependency on this branch for now) on the same core: shelf, grab, bust out, glue, bookmarks export, watcher loop.
- [ ] Web UI in the same cheeky style, served by the binary; works on a phone.
- [ ] Sign-in through the browser (paste the landing address, as in the window).
- [ ] Settings and sign-in under `/config`; books in `/downloads` and `/audiobooks` volumes. No keyring in a container, so the sign-in is a mode-600 file and the volume is the secret.
- [ ] Login for the web UI (password or API key, *arr-style), binds to the container port only; reverse-proxy friendly base URL.
- [ ] `PUID`/`PGID`/`TZ` like linuxserver.io images; healthcheck; multi-arch image (amd64, arm64) with ffmpeg, published to GHCR on release.
- [ ] Example `docker-compose.yml` next to Audiobookshelf, and the Audiobookshelf rescan hook pointed at its container name.
- [ ] Security baseline: image scan in CI, no root at runtime, fuzz the HTTP inputs.

## Needs the owner

- A dedicated Audible account with one free title, signed in once, for the canary secret:
  1. Sign in once with the test account into an isolated home, so your own sign-in is untouched:
     `HOME=$(mktemp -d) bookworm-breakout-gui` (or audible-cli's `audible quickstart` with the same `HOME`). The file lands in `$HOME/.audible/audible.json`.
  2. `gh secret set AUDIBLE_CANARY_AUTH < path/to/audible.json`
  3. Optional: `gh variable set CANARY_ASIN --body <asin>` (default is the first library item).
  4. Run it once: `gh workflow run canary.yml` (it only runs from `master`). Delete the local copy of the file afterwards.
- Try the 0.9.0 window features by hand: the pencil editor, Add another account, the quality switch, Glue books together, Export bookmarks.
- Code signing (Apple Developer Program, a Windows certificate): not bought for now.
- PDF, AAX-only and podcast titles: try when the library has them.
