# Handover notes

- `src/lib.rs` conversion core; `src/platform.rs` per-OS paths; `src/main.rs` CLI.
- `src/bin/bookworm-breakout-gui/` window: `library.rs` shelf and downloads, `player.rs` player (ffmpeg pipes PCM to rodio; rodio's own M4B decoder fails on these files), `theme.rs`; `src/login.py` sign-in helper.
- ffmpeg's `-movflags +use_metadata_tags` drops the cover, so series goes in `metadata.opf` instead.
- Release: bump `version` in `Cargo.toml`, tag `vX.Y.Z`, push the tag.
- Blurbs need response groups `product_desc,product_extended_attrs` together; `product_desc` alone returns none.
- Player: one Track per book; chapters span files for split books; a cpal error callback sets `hiccup` and the device is reopened on Play.
- Not yet tried: PDF companions (no PDFs in the owner's library); window sign-in on a fresh account; Windows and macOS by hand; the player by ear; auto-grab on launch.
- Linux build needs `alsa-lib-devel` (Fedora) or `libasound2-dev` (Debian).
