# Handover notes

- `src/lib.rs` conversion core; `src/platform.rs` per-OS paths; `src/main.rs` CLI.
- `src/bin/bookworm-breakout-gui/` window: `library.rs` shelf and downloads, `player.rs` player (ffmpeg pipes PCM to rodio; rodio's own M4B decoder fails on these files), `theme.rs`; `src/login.py` sign-in helper.
- ffmpeg's `-movflags +use_metadata_tags` drops the cover, so series goes in `metadata.opf` instead.
- Release: bump `version` in `Cargo.toml`, tag `vX.Y.Z`, push the tag.
- Blurbs need response groups `product_desc,product_extended_attrs` together; `product_desc` alone returns none.
- Player: one Track per book; chapters span files for split books; a cpal error callback sets `hiccup` and the device is reopened on Play.
- Settings are JSON (`settings.rs`); the old line-per-setting `folders` file is read once if there is no `settings.json`.
- `abs.rs` Audiobookshelf (`GET /api/libraries`, `POST /api/libraries/{id}/scan`, bearer token); tested against a fake server.
- `spot.rs` Audible positions: read `1.0/annotations/lastpositions?asins=`, write `PUT 1.0/lastpositions/{asin}` with `acr` from content metadata. Audible's runtime matches the freed file's length. The write side has not been run against the real account.
- `background.rs` watcher: `--tray` (`--now` checks at once); port 47211 is the single-instance lock and control channel; ksni tray on Linux only (no GTK needed), no icon elsewhere; autostart via `~/.config/autostart`, the `HKCU\...\Run` key, or a LaunchAgent.
- Multi-part books: `audible download -a PARENT` fetches each part under its own ASIN; `parts_of` (relationships, component children) gives the prefixes to collect. Part ASINs alone are refused ("not found in library").
- `run_until` returns stdout then stderr on success, because audible-cli reports "No Library Record Found" on stderr and still exits 0.
- Freed detection: ledger, the template folder, ASINs in any `metadata.opf` under the output, or "Title Part N" folders.
- Not yet tried: PDF companions (no PDFs in the owner's library); window sign-in on a fresh account; Windows and macOS by hand; the player by ear; auto-grab on launch.
- Linux build needs `alsa-lib-devel` (Fedora) or `libasound2-dev` (Debian).
