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
- The Audible sign-in is stored unencrypted in `~/.audible/`, readable only by you.
- Cover thumbnails are fetched only over HTTPS, from the addresses Audible's library list gives, and cached in `~/.cache/bookworm-breakout/covers`.
- Settings, play positions and the list of converted books live in `~/.config/bookworm-breakout`.
- "Switch account" renames the old sign-in folder; it never deletes it.
- The activation bytes are passed to `ffmpeg` as an argument, so other local users could see them in the process list.
