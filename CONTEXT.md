# Handover notes

- `src/lib.rs` conversion core; `src/main.rs` CLI; `src/bin/bookworm-breakout-gui.rs` egui window;
  `src/login.py` sign-in helper (embedded in the window binary).
- Release: bump `version` in `Cargo.toml`, tag `vX.Y.Z`, push the tag.
- Not yet tried: the window's sign-in on a machine with no existing `~/.audible`.
