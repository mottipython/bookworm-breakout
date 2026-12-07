# Privacy

Bookworm Breakout has no server of its own, no accounts and no tracking. Nothing about you or your books is sent to the
author or to anyone else, except as listed here.

What it talks to, and when:

- **Audible and Amazon** (`audible.*`, `amazon.*` and their image and download servers): only with the Audible sign-in
  you give it, to show your library, download your books, fetch covers, chapter names and series details, and share
  your listening spot when you use that.
- **GitHub** (`api.github.com`): once when the app starts, to see whether a newer version is out. Only the request
  itself is sent. Switch it off on the Gear up tab ("Tell me when a new version is out").
- **Servers you set up yourself**: Audiobookshelf, ntfy, Jellyfin, Plex or a webhook, only when you fill them in.

Everything else stays on your computer: settings, stars, tags, bookmarks and spots in the app's config folder, and the
Audible sign-in sealed with a key in your system keyring.
