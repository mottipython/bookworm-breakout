# Handover notes

- `src/lib.rs` conversion core; `src/platform.rs` per-OS paths; `src/main.rs` CLI.
- `src/bin/bookworm-breakout-gui/` window: `library.rs` shelf and downloads, `player.rs` player (ffmpeg pipes PCM to rodio; rodio's own M4B decoder fails on these files), `theme.rs`.
- `src/audible.rs` talks to Audible directly (no Python): locales, the `audible.json` sign-in (shared with audible-cli, unknown keys kept), request signing with `ring`, library/wishlist flattened to the old export keys plus `parts`, `codec`, `has_pdf`, activation bytes, licence + voucher decrypt, AAXC download with AAX fallback, PDFs, positions, PKCE sign-in and device registration. GETs must go out with no body at all, or www.audible.com answers 400. `tests/live.rs` (ignored) checks it against a real account; the unit test vectors came from the Python library.
- ffmpeg's `-movflags +use_metadata_tags` drops the cover, so series goes in `metadata.opf` instead.
- ffmpeg is bundled: `platform::find` checks next to the exe, `../lib/bookworm-breakout`, `../Resources`, then PATH. Linux/Windows pin a BtbN LGPL build in `packaging/fetch-ffmpeg.sh` (BtbN prunes old autobuild tags: when the pin 404s, bump tag, asset and SHA-256). macOS compiles ffmpeg 8.1.4 + LAME in CI (`packaging/macos/build-ffmpeg.sh`, cached). Release workflow also runs by hand (`workflow_dispatch`) without publishing.
- Release: bump `version` in `Cargo.toml`, tag `vX.Y.Z`, push the tag.
- Blurbs need response groups `product_desc,product_extended_attrs` together; `product_desc` alone returns none.
- Player: one Track per book; chapters span files for split books; a cpal error callback sets `hiccup` and the device is reopened on Play.
- Settings are JSON (`settings.rs`); the old line-per-setting `folders` file is read once if there is no `settings.json`.
- `abs.rs` Audiobookshelf (`GET /api/libraries`, `POST /api/libraries/{id}/scan`, bearer token); tested against a fake server.
- `spot.rs` Audible positions: read `1.0/annotations/lastpositions?asins=`, write `PUT 1.0/lastpositions/{asin}` with `acr` from content metadata. Audible's runtime matches the freed file's length. The write side has not been run against the real account.
- `background.rs` watcher: `--tray` (`--now` checks at once); port 47211 is the single-instance lock and control channel; ksni tray on Linux only (no GTK needed), no icon elsewhere; autostart via `~/.config/autostart`, the `HKCU\...\Run` key, or a LaunchAgent.
- Multi-part books: Audible refuses part ASINs now and licenses the whole book through the parent ASIN, so only the parent is downloaded. Podcasts: shows (`Periodical`/`PodcastParent` with children) are swapped for their episodes via `1.0/library?parent_asin=`. The wishlist pages from 0, 50 a page; the library from 1, 1000 a page.
- Freed detection: ledger, the template folder, ASINs in any `metadata.opf` under the output, or "Title Part N" folders.
- Not yet tried: PDF companions (no PDFs in the owner's library); window sign-in on a fresh account; Windows and macOS by hand; the player by ear; auto-grab on launch.
- Linux build needs `alsa-lib-devel` (Fedora) or `libasound2-dev` (Debian).
- Chapters: `GET 1.0/content/{asin}/metadata` with `response_groups=chapter_info,content_reference`, `chapter_titles_type=Tree`, `quality=High`, `drm_type=Adrm` gives `content_metadata.chapter_info.chapters` (nested `{title,start_offset_ms,length_ms,chapters}`). `Client::download` saves it as `<stem>-chapters.json` (audible-cli's name). `convert` reads it (or fetches it when signed in), flattens leaves as "Parent: Child", and falls back to ffprobe chapters. Whole-file output gets them through an ffmetadata input and `-map_chapters`.
