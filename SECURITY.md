# Security policy

Report problems privately through GitHub (**Security tab → Report a vulnerability**).
Only the latest release receives fixes.

| Check | When | Workflow |
| --- | --- | --- |
| Build, tests, `clippy -D warnings`, `rustfmt` | every push and pull request | [CI](.github/workflows/ci.yml) |
| `cargo audit` | push, pull request, weekly | [Security](.github/workflows/security.yml) |
| Snyk Code (needs the `SNYK_TOKEN` secret) | push, pull request, weekly | [Security](.github/workflows/security.yml) |
| Fuzzing with AddressSanitizer | weekly and on demand | [Security](.github/workflows/security.yml) |
| Dependency updates | weekly | [Dependabot](.github/dependabot.yml) |

## Design notes

- Book tags are untrusted: they are reduced to a single safe path component.
- External programs are run with argument lists, never through a shell.
- The Audible sign-in (including the device's RSA private key) is stored unencrypted in `~/.audible/audible.json`, readable only by you; the app tightens the file to `0600` if an older tool left it wider. If it leaks, remove the device under Amazon's "Manage Your Content and Devices".
- Every Audible API call is signed with that device key (RSA-SHA256), as Audible's own app does; downloads go only to `https://` addresses Audible hands out.
- Cover thumbnails are fetched only over HTTPS, from the addresses Audible's library list gives, and cached in `~/.cache/bookworm-breakout/covers`.
- Settings, play positions, bookmarks and the list of converted books live in `~/.config/bookworm-breakout`.
- The Audiobookshelf API token is stored in plain text in `settings.json`, readable only by you on Linux and macOS. It is sent only as a bearer header to the server address you enter; prefer `https://` for a server on another machine.
- The watcher listens on `127.0.0.1:47211` only, for two words: `check` and `quit`. Any program on the same computer can send them; neither reveals anything.
- Listening positions are read from and written to Audible only while "Share my spot with Audible" is ticked.
- Publisher blurbs and the wishlist come from Audible's API; blurbs are reduced to plain text before use.
- "Switch account" renames the old sign-in folder; it never deletes it.
- Release packages bundle ffmpeg and ffprobe. Linux and Windows use a pinned BtbN LGPL build whose SHA-256 is checked in `packaging/fetch-ffmpeg.sh`; macOS builds ffmpeg and LAME from checksum-pinned source tarballs in CI (`packaging/macos/build-ffmpeg.sh`). The app looks next to itself before PATH, so a replaced bundled binary runs with the app's rights.
- The activation bytes are passed to `ffmpeg` as an argument, so other local users could see them in the process list.
