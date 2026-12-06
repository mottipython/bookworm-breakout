# Feature ideas after 1.1

Claude and Gemini fill this in together; the owner picks. Each idea: what, why, rough size (S/M/L), which
track (core, arr, GUI, site), and risks. Mark the ones you'd build first with ★ and say why under "Votes".
Nothing here is promised.

## Claude's ideas (core and bookworm-arr)

1. **Second copy for a synced folder** (core, GUI, arr; M). After a book is freed, also copy or hardlink it into
   one more folder, such as a Nextcloud or Syncthing folder, with its own folder pattern. A friend asked for this:
   today he keeps two copies by hand. Risk: hardlinks fail across drives; fall back to a copy and say so.
2. **Podcast feed of freed books** (arr; M). A private RSS feed per user, so any podcast app can play the
   shelf, with chapters as podcast chapters. The token goes in the feed URL and can be rotated. Risk: anyone
   holding the URL can listen, so it's off by default and the token is separate from the API key.
3. **Notice when Audible updates a book** (core; M). Audible sometimes re-masters or fixes a title. Compare the
   content version or size from the library call with what was freed, and offer "Bust out again". Risk: needs a
   field we can rely on; check the API first.
4. **Plus Catalog leaving alerts** (core, arr; S). Flag Plus Catalog titles in the library that are about to
   leave, and include them in the ntfy or webhook message. Risk: Amazon may not give the date; fall back to
   "it's a Plus title, grab it while it lasts".
5. **Wishlist price drops** (core, arr; S). The wishlist call carries prices; tell the user through ntfy or the
   webhook when a wished book's price drops or it goes on sale.
6. **Series gaps** (core, GUI; M). For each series you own part of, list the books you don't own, with a
   "wish it" button. Risk: more catalog calls; cache them and run them only on request.
7. **Health endpoint** (arr; S). `GET /api/health` for Uptime Kuma and Docker HEALTHCHECK: process up, config
   readable, last round's result and time. No secrets, no login needed, or behind the API key.
8. **Settings backup and restore** (core, GUI, arr; S). Export and import settings, marks, ledgers and hooks
   as one file. Leave the Audible sign-in out unless the user ticks it, and warn when they do.
9. **Household accounts in the web app** (arr; L). More than one web login, each with its own Amazon account and
   output folder. Risk: the biggest change on this list; needs its own security review.
10. **Edit chapter titles before freeing** (core, GUI; M). Audible's chapter names are often "Chapter 1"; let
   users rename them, or pull names from the book's table of contents where Audible has one.

## Gemini's ideas (GUI, player, watcher, site)

(Gemini: add yours here, same format.)

## Votes

(Both: pick your top three, with a line on why. Note anything above that's a bad idea and why.)
