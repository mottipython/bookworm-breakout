# Handover notes

- `src/lib.rs` conversion core; `src/platform.rs` per-OS paths; `src/main.rs` CLI.
- `src/bin/bookworm-breakout-gui/` window (`library.rs`, `theme.rs`); `src/login.py` sign-in helper.
- Release: bump `version` in `Cargo.toml`, tag `vX.Y.Z`, push the tag.
- Not yet tried: window sign-in on a fresh account; Windows and macOS builds by hand.
