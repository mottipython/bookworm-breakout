<div align="center">

<img src="assets/bookworm-breakout.svg" width="140" alt="A winking book in headphones, tongue out">

# Bookworm Breakout!

**You bought 'em. Let 'em out. :P**

[![CI](https://github.com/mottipython/bookworm-breakout/actions/workflows/ci.yml/badge.svg)](https://github.com/mottipython/bookworm-breakout/actions/workflows/ci.yml)
[![Security](https://github.com/mottipython/bookworm-breakout/actions/workflows/security.yml/badge.svg)](https://github.com/mottipython/bookworm-breakout/actions/workflows/security.yml)
[![Release](https://img.shields.io/github/v/release/mottipython/bookworm-breakout?color=ff9f43)](https://github.com/mottipython/bookworm-breakout/releases/latest)
![Platforms](https://img.shields.io/badge/runs%20on-Linux%20%7C%20Windows%20%7C%20macOS-2bd4c4)
[![License](https://img.shields.io/badge/license-AGPL--3.0-ff5c7a)](LICENSE)

Your audiobooks are sitting in a little locked cage. This is the worm with the key.

[**Website**](https://mottipython.github.io/bookworm-breakout/) · [**Download**](https://github.com/mottipython/bookworm-breakout/releases/latest) · [Install](#install) · [Great escape in 3 steps](#the-great-escape-in-3-steps) · [New in 1.1](#new-in-11) · [Command line](#for-terminal-goblins) · [Help](#when-things-go-sideways) · [How it's built](#how-its-built) · [**Ko-fi**](https://ko-fi.com/mottipython)

</div>

<div align="center">

<a href="https://mottipython.github.io/bookworm-breakout/"><img src="docs/tour.gif" width="720" alt="A 65-second tour: gear up, raid the shelf, break out, have a listen"></a>

**[Watch the tour with sound](https://mottipython.github.io/bookworm-breakout/)**, narrated by a robot who takes its job very seriously.

</div>

## What it does

- **Shows your whole Audible shelf**, with covers, narrators, series, running time, how far you've listened and the publisher's blurb (hover the details). Sort, search, and filter: *still locked up*, *haven't started*, *halfway through*, *finished*, plus your **wishlist** (🛒 opens the book on Audible).
- **Exports your library** as a spreadsheet (CSV) or a cheeky web page with covers.
- **Exports your bookmarks and clips** from the Audible app, notes included, as a spreadsheet.
- **Brings the PDFs** that come with some books, as `companion.pdf` next to the audio.
- ⬇️ **Grabs books** as `.aax` or `.aaxc`, whichever Audible will hand over, in best sound (128 kbps) or pocket size (32 kbps, a quarter of the space).
- **Busts them out** to M4B (a perfect copy, no re-encoding) or MP3.
- **Uses Audible's real chapter names** ("Part One: The Storm") instead of "Chapter 1", in the file and in the chopped names.
- **Chops them by chapter** if your player likes small bites.
- **Glues books together**: a whole series in one file, every chapter kept as "Book: Chapter", no re-encoding.
- **One button does both**: tick books, hit *Grab & bust out*, go make tea.
- **Grabs the new stuff** with one button, by itself every time you open the app, or on a schedule from the **tray** with the window shut.
- **Podcasts too**: episodes in your library show up and break out like books.
- **Pokes Audiobookshelf** to rescan the moment a book breaks out, so it appears right away.
- **Shares your spot with Audible**: pause here, carry on in the Audible app, and the other way round.
- **Remembers what's done**: *grabbed* and *FREE!* badges, and where you stopped in each book, even after you move, rename or delete the files.
- **Make it yours**: star books, tag them (`#re-read` shows up in search), hide the ones you never want to see, and fix Audible's title, author, narrator, series or year before it breaks out. All kept on your computer.
- **Files them your way**: `Author/Title/` by default, or any pattern like `{author}/{series}/{title}`.
- **Brings the extras**: cover art (even on chapter files), narrator, year, plus `cover.jpg`, `metadata.opf`, `desc.txt` and `reader.txt` that [Audiobookshelf](https://www.audiobookshelf.org/) picks up, series included.
- **Plays them too**: a proper audiobook player with cover art, a clickable chapter list, chapter and whole-book progress with time left, ±30 s, speed up to 3× without chipmunk voices, a sleep timer, bookmarks, and it remembers where you left off in every book.
- **Chicken out** of any download or conversion halfway; the half-done file is tidied away.
- 🆕 **Tells you when a new version is out** (one question to GitHub at start; switch it off under *Gear up*).
- **Signs you in in its own window**, the way the Audible app does, with no addresses to copy. No terminal required.
- **Several accounts at once**: add a partner's account or another country's store and every shelf shows up together; each book downloads through the account that owns it.

Your original downloads are never touched.

What changed in 1.1 is listed under [New in 1.1](#new-in-11).

## New in 1.7

- **Sign in without the copy and paste.** Amazon's sign-in opens in a window of the app's own, which catches the last page itself, as the Audible app does. **Use browser instead** keeps the old way for passkeys and the AppImage. `--sign-in` uses the window too when there's a screen.
- **Docker edition:** **Paste and finish** reads the error page's address from the clipboard (on HTTPS or `localhost`).

## New in 1.6

- **Multi-part playback and a kept queue.** Books split into parts play straight through to the next part in order, and the **Up next** queue stays saved across restarts (and travels in backups), dropping any entry whose book isn't freed anymore.
- **Export notes.** **Export notes** on Raid the shelf writes your Audible notes and clips together with Bookworm player bookmarks into one Markdown file per book (`--notes FOLDER` in the terminal).
- **Series news from Keep watch.** Keep watch checks Audible's catalog weekly for the series you own books in and alerts you when a new numbered book arrives; the first look at a series stays quiet so older books don't flood your notifications (`--news` in the terminal).
- **A better web player.** In the server web app, the player remembers playback speed per book, plays multi-part books in a row, works from lock-screen and headset buttons, and adds a sleep timer.

## New in 1.5.1

- **Chromebooks, Debian 12 and Ubuntu 24.04.** The `.deb` installed only on Ubuntu 22.04; it now installs anywhere with glibc 2.35 or newer, and it runs as a regular Linux app on a Chromebook ([steps](#chromebook)).

## New in 1.5

- **Check my freed books.** Once the locked downloads are cleaned up, the freed copy is the only one. **Check freed books** on Raid the shelf reads every freed folder and lists anything unreadable, cut short, without a cover, not on your accounts, or with one ASIN in two folders. Where the download is still there, **Bust out again** fixes it in one click (`--verify` in the terminal). It remembers what it read, so a second check only reads new or changed files.
- **Series gaps.** For each series you own part of, Audible's catalog says which numbered books you don't have: "you own 1, 2 and 4; 3 is missing", with a link to wish it. It goes by the series' ID and each book's number, so another edition of a book still counts (`--gaps`).
- **This week in books.** The stats card shows minutes per day for the last seven days, your streak and the week's top book, from the listening diary. Days follow your time zone.

## New in 1.4

- **Your shelf in numbers.** Raid the shelf has a stats card: hours on the shelf and hours heard, books finished, your top authors and narrators, the longest book, and series with no gaps. **Save as picture** makes a PNG to share, with no account names or folders on it.
- **Even out voices.** A Listen tab toggle that evens out quiet and loud passages, for headphones on a bus or a narrator who whispers.
- **Filter chapters and bookmarks.** Type to narrow the Chapters and Bookmarks lists.
- **Heads up before starting.** Before a batch starts, it checks there is room on each disk and that no two books would land in one folder. It warns; you can go ahead anyway.
- **Retry failed.** Books that failed show on Raid the shelf with the reason, and **Retry failed** picks them all again (`--retry-failed` in the terminal).
- **Moving house.** Gear up has **Save a backup...** and **Restore a backup...**: settings, stars and tags, chapter names, the freed list, bookmarks, spots and speeds, in one file (`--backup FILE`, `--restore FILE`). Sign in to Audible again on the new computer.
- **Old folders without an ID.** Books freed by an old version or another tool carry no ASIN, so the shelf can't tell they are free. **Say which books they are...** lists those folders with a suggested book. Tick the right ones and each gets a `metadata.opf` with its ASIN; nothing else is touched (`--claim` lists them, `--claim FOLDER ASIN` writes one).
- **IDs, always.** Books are matched by ASIN everywhere, disks by their device, never by a title or a size. A book freed in parts counts as free by its part ASINs, and a folder that holds another book's ID is never written over.

## New in 1.3

- **Chapter names.** A book's pencil window has **Chapter names...**: rename any chapter, and every bust out uses your names. A freed single M4B or MP3 gets them written in straight away, without re-encoding and keeping its tags and cover; a book split by chapter gets them on its next bust out.
- **Sleep fade and rewind.** The sleep timer fades out over its last ten seconds, and resuming steps back 5 to 15 seconds depending on how long you were away.
- **Tray on every system.** Windows and macOS now have the Linux tray's status line, **Open Bookworm Breakout** and **Snooze 24 h**, and the watcher's arrivals and errors show as desktop notifications there too.
- **Next check.** The Keep watch card shows "Next check in 3 h 05 min" and the last result.

## New in 1.2

- **Also copy to.** Name a second folder, such as a Nextcloud, Syncthing or e-reader one, on the Bust out tab (or `--copy-to FOLDER`) and each freed book goes there too, in the same layout. Where both folders share a drive the files are hard-linked and take no extra space; elsewhere they are copied. Each file arrives under a hidden temporary name and is renamed when whole, so a sync app never uploads half a book. Files already there are kept, so turning it on fills in your older books the next time they run.
- **Clean up the cage.** An option on the Bust out tab moves the locked `.aax`/`.aaxc`, its `.voucher` and an unused chapter list to your system's trash once the freed book checks out. The book's pencil window has **Throw away the locked copy**, and the library shows how much space the locked downloads take, with a button that trashes the ones whose books are in your output folder and any leftover `.part` files. **Bust out again** then needs a fresh download.

## New in 1.1

**1.1.1** adds a new icon and painted art inside the window, a menu bar icon for the watcher on macOS, and a few fixes from review.

**Sturdier**
- A conversion that fails no longer leaves a book marked *FREE!*. It stays in the queue, so the next grab tries again.
- Interrupted downloads carry on where they stopped instead of starting over.
- Network calls have time limits, so **Chicken out** works even when a connection stalls.
- Downloading and converting overlap: the next book downloads while the last one is being freed.
- Added accounts get their own chapters and activation bytes, and the wishlist cart link opens your own Audible store.
- Settings and marks are written safely, so a crash can't leave half a file.
- Sign-in tokens refresh themselves from the stored refresh token.

**The window**
- **Bust out again** on a book re-converts it and keeps the old copy until the new one is done.
- MP3 options: a steady bitrate or mono (half the size for spoken books), and a **file name pattern** next to the folder pattern, with a preview.
- Podcast episodes group under their show. New filters: *Books only* and *Podcasts only*.
- **▶ Listen** and **Open folder** on freed books. **Pick all** ticks only what you can see.
- Tick several books to star, tag or hide them in one go.
- Account badges on every row when you have more than one account.
- Signing out can also remove this computer from your Amazon devices (it asks first).
- *Gear up* has a self-check button for sign-in, Audible, ffmpeg and folders.

**The player**
- Space plays and pauses, the arrow keys skip.
- Media keys and headphone buttons work through the system's media controls. Tested on Linux (MPRIS); the Windows and macOS hooks are in the code but nobody has tried them on real machines yet.
- Remembers speed and volume. Speed moves in 0.05× steps from 0.5× to 3×, and each book can keep its own.
- Bookmarks take a note.
- **Up next** queue, plus *Auto-next series* to roll into the next book of a series.

**The watcher**
- Round summaries say what happened: how many books were freed and how many failed, not just "done".
- The window and the watcher share a lock, so they never grab at the same time.
- On Windows the watcher has a tray icon: right-click to check now, stop watching or quit.
- Optional [ntfy](https://ntfy.sh) alerts for new arrivals and failed checks, with a test button.

**The terminal**
- The whole shelf, from scripts: `--sign-in`, `--list`, `--grab`, `--sync`, `--export` and `--check`. Also `--name`, `--kbps` and `--mono` for conversions. See [For terminal goblins](#for-terminal-goblins).

**Not yet:** Opus or FLAC export, splitting by time, and uploading your own cover.

## Install

ffmpeg comes included in every download, so there is nothing else to install. Only `cargo install` users need their own ffmpeg; the app tells you if it is missing.

### Linux

**Fedora, Nobara and other dnf distros:** add the repo once, and `dnf upgrade` brings every new version after that:

```bash
sudo curl -fsSLo /etc/yum.repos.d/bookworm-breakout.repo https://mottipython.github.io/bookworm-breakout/rpm/bookworm-breakout.repo
sudo dnf install bookworm-breakout
```

Or grab the `.rpm` or `.deb` from the [latest release](https://github.com/mottipython/bookworm-breakout/releases/latest):

```bash
sudo dnf install ./bookworm-breakout-*.rpm     # Fedora, Nobara
sudo apt install ./bookworm-breakout_*.deb     # Debian, Ubuntu
```

Then find **Bookworm Breakout** in your app menu.

Any other distro (Arch, openSUSE and so on): grab the `.AppImage`, make it executable, run it:

```bash
chmod +x Bookworm_Breakout-x86_64.AppImage
./Bookworm_Breakout-x86_64.AppImage
```

On a Raspberry Pi or other 64-bit ARM Linux, take the `aarch64` (or `arm64`) file instead.

It needs glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 and later) and takes the graphics, audio and D-Bus libraries from your system. No FUSE is needed.

### Chromebook

Bookworm Breakout runs as a regular Linux app in ChromeOS's built-in Linux (Debian 12).

1. Turn on Linux: **Settings → About ChromeOS → Developers → Linux development environment → Set up**. Give it room for
   your books: 20 GB or more. If Linux was set up before 2023, run `cat /etc/debian_version` in the **Terminal** app; under 12,
   accept the upgrade ChromeOS offers in the same Settings page.
2. In **Terminal**, see which file you need: `dpkg --print-architecture` says `amd64` (Intel or AMD) or `arm64` (ARM).
3. Download `bookworm-breakout_<version>-1_amd64.deb` (or `_arm64.deb`) from the
   [latest release](https://github.com/mottipython/bookworm-breakout/releases/latest), then in **Terminal**:

   ```bash
   sudo apt install /mnt/chromeos/MyFiles/Downloads/bookworm-breakout_*_$(dpkg --print-architecture).deb
   ```

   (Right-click the file in **Files → Install with Linux** works too.)
4. Open the Launcher: **Bookworm Breakout** is in the **Linux apps** folder. Pin it to the shelf if you like.

Linux only sees its own **Linux files** and the folders you share with it. Keep the downloads folder in Linux files, and for
the freed books right-click a folder in **Files → Share with Linux**: it shows up as `/mnt/chromeos/MyFiles/<folder>`, so pick
that as the output folder and the books are in Files too. Sign-in opens in Chrome; sound plays through the Chromebook.
ChromeOS has no tray for Linux apps, so the tray icon doesn't show there.

### Windows

1. Download `bookworm-breakout-setup-x86_64.exe` and run it. No admin needed; it installs for you alone and adds a Start menu entry. The app is unsigned, so SmartScreen may complain: **More info → Run anyway**.

Prefer portable? Unzip `bookworm-breakout-windows-x86_64.zip` anywhere and run `bookworm-breakout-gui.exe`.

### macOS

1. Download the DMG for your Mac: `aarch64` for Apple silicon, `x86_64` for Intel.
2. Open it and drag **Bookworm Breakout** onto Applications. It is not notarised, so the first time open **System Settings → Privacy & Security → Open Anyway**. macOS may stop the bundled ffmpeg the same way the first time you free a book; allow it there too.

Prefer a zip? `bookworm-breakout-macos-<arch>.zip` holds the same app.

> **Fresh paint:** Linux is where this gets used. The Windows installer and the Intel macOS DMG were tried by hand on clean virtual machines; Apple silicon has only passed CI. [Tell us what breaks.](https://github.com/mottipython/bookworm-breakout/issues)

### From source

```bash
cargo install --git https://github.com/mottipython/bookworm-breakout
```

## Run it in Docker instead

Got a home server with Sonarr, Radarr or Audiobookshelf? **[Bookworm, the newest *arr](https://github.com/mottipython/bookworm-arr)** is the same worm as a web app in a container: it lives at port 8484, keeps watch on its own and drops freed books straight into your Audiobookshelf folder.

```yaml
  bookworm:
    image: ghcr.io/mottipython/bookworm-arr:latest
    environment: [PUID=1000, PGID=1000, TZ=Etc/UTC]
    volumes:
      - ./bookworm/config:/config
      - ./downloads/audible:/downloads
      - ./media/audiobooks:/audiobooks
    ports: ["127.0.0.1:8484:8484"]
```

## The great escape in 3 steps

### 1. Gear up

![The setup tab](docs/setup.png)

1. Pick your **store** (`us`, `uk`, `de`, …) and hit **Sign me in**. A window opens with Amazon's sign-in page. Sign in there, two-step code and all, and the window closes by itself once you're in.
2. No window? The AppImage has none, and a passkey may need your own browser: press **Use browser instead**. Your browser opens Amazon's sign-in page, and after signing in you land on an **error page. That is supposed to happen.** Copy its whole address, paste it into the app, and hit **Done, let me in**.

Already used audible-cli's `audible quickstart`? Bookworm reads the same sign-in, so you're in; skip ahead.

**Optional extras on the same page:**

- **Ring Audiobookshelf**: paste your server address (like `http://localhost:13378`) and an API token (Audiobookshelf → *Settings → API Keys*, or your user's token), hit **Connect** and pick the library. Every finished batch then tells it to rescan.
- **Keep watch**: tick it and pick how often (6 h by default). A watcher starts now and again whenever you log in: on Linux it sits in the tray (left-click opens the app, right-click to check now or stop); on Windows and macOS it sits in the tray or menu bar too (check now, stop or quit). It grabs and frees new books with your current settings and keeps a log in `watcher.log` in the settings folder.

### 2. Raid the shelf

1. Choose where downloads get stashed.
2. **Show me my books!**
3. Tick some (or **Pick all**), then **Grab & bust out**. Prefer to convert later? **Just grab**.
4. **Export** saves the list. Name the file `.csv` for a spreadsheet or `.html` for a web page.

### 3. Break out

![The convert tab](docs/convert.png)

Pick the format, whether to chop by chapter, and the folder pattern (the preview shows where a book will land). **Bust 'em all out!** converts everything in the *Locked up* folder, including files you downloaded some other way. Already-freed books are skipped.

Tokens: `{author}` `{title}` `{series}` `{sequence}` `{narrator}` `{year}`. A token with nothing in it, such as `{series}` for a stand-alone book, drops out.

### 4. Have a listen

![The player tab](docs/listen.png)

Click a book under **All my books** to play it. It picks up where you stopped and jumps to the **Chapters** list, with the playing chapter highlighted; click any chapter to go there. The slider covers the current chapter, and the bar beneath shows the whole book and the time left at your speed.

- ⏮ ⏭ chapter back and forward, ⏪ ⏩ 30 seconds
- **Speed** 0.5× to 3×, in 0.05× steps, pitch stays natural
- **Sleep** after 15 to 90 minutes, or at the end of the chapter
- **Bookmark** saves the spot with the chapter name; find them under **Bookmarks**
- Bluetooth speaker dropped out? Press play and it reconnects where you were.
- **Share my spot with Audible** (on by default): opening a book asks Audible where you got to; if that's further along, a banner offers to jump there. Pausing, closing, and every couple of minutes of play send your spot back. Works for books freed by version 0.7 or later, or once your library has been loaded.

## Where your books land

```
Audiobooks/
└── Mary Shelley/
    └── Frankenstein/
        ├── Frankenstein.m4b      # or .mp3
        ├── chapters-m4b/         # instead, if you chose chopping
        │   ├── 001 - Letter 1.m4b
        │   └── 002 - Letter 2.m4b
        ├── cover.jpg
        ├── metadata.opf          # title, authors, narrators, series, year
        ├── desc.txt
        ├── reader.txt
        └── companion.pdf         # only if the book has one
```

## For terminal goblins

```bash
bookworm-breakout [--mp3] [--split] [--folders PATTERN] [--name PATTERN] [--kbps N] [--mono] [--again] <file | folder>... <output-folder>

bookworm-breakout ~/Downloads ~/Audiobooks
bookworm-breakout --mp3 --split dracula.aax ~/Audiobooks
bookworm-breakout --again dracula.aax ~/Audiobooks   # free it again, replacing the old copy once the new one is done
bookworm-breakout --folders '{author}/{series}/{sequence} - {title}' ~/Downloads ~/Audiobooks
bookworm-breakout --mp3 --kbps 64 --mono --name '{sequence} {title}' ~/Downloads ~/Audiobooks
bookworm-breakout --glue book1.m4b book2.m4b book3.m4b 'Whole Trilogy.m4b'
```

`--name` sets the file name (default `{title}`, same tokens as `--folders`). `--kbps N` makes a steady MP3 from 32 to 320 kbps instead of variable bitrate. `--mono` squashes MP3 to one channel.

*New in 1.1:* the whole shelf works from the terminal too, which is handy for cron and scripts. These commands use the folders and format saved by the window. `--name`, `--kbps`, `--mono` and `--again` are new as well.

```bash
bookworm-breakout --sign-in uk            # prints an address; paste back where Amazon lands you
bookworm-breakout --list scalzi           # ASIN, state (FREE!, grabbed, locked, wished), title; WORDS match title, author, ASIN...
bookworm-breakout --grab B00WNBF0RM       # download and free those books
bookworm-breakout --sync                  # everything new, like the watcher
bookworm-breakout --export shelf.html     # or shelf.csv, or shelf-bookmarks.csv
bookworm-breakout --check                 # sign-in, Audible, ffmpeg, folders
bookworm-breakout --retry-failed          # grab the books that failed last time again
bookworm-breakout --verify                # check every freed book: readable, full length, cover, ID
bookworm-breakout --gaps                  # numbered books missing from the series you own
bookworm-breakout --news                  # numbered books new in your series since the last look
bookworm-breakout --notes ~/notes         # bookmarks, clips and notes, one Markdown file per book
bookworm-breakout --backup bookworm.json  # settings, marks and player spots in one file; --restore FILE puts them back
bookworm-breakout --claim                 # old freed folders with no ASIN, and the book each looks like
bookworm-breakout --claim 'Neal Stephenson/Seveneves' B00WNBF5UE   # write that book's ID into the folder
```

An `.aaxc` file needs its `.voucher` file beside it. Activation bytes come from `AUDIBLE_ACTIVATION_BYTES`, or from the app's Audible sign-in.

Exit codes: `0` all good, `1` some books failed, `2` could not start.

## When things go sideways

| Symptom | Try this |
| --- | --- |
| A chapter is missing, and the one before runs long | Books freed by 1.0.0 could lose a chapter that starts exactly where the last one ends. With 1.0.1 or later, delete that book's file under *Set free to* and press **Bust 'em all out!** again; the download in *Locked up* is reused. |
| "you're missing ffmpeg" | Only happens with `cargo install`. Run the command the app shows, then reopen it. |
| Sign-in failed | Press **Sign me in** again. Signing in through the browser? Paste the *entire* address of the error page. |
| `no activation bytes` | Finish step 1 first. |
| Several accounts | **Gear up → Add another account.** *Sign this one out* sets an added one aside; *Switch account* signs out of all of them. Sign-ins are kept as backups, never deleted. An `.aax`-only book from an added account needs that account's activation bytes in `AUDIBLE_ACTIVATION_BYTES`. |
| "The window could not open" | No working graphics driver was found (OpenGL or DirectX/Vulkan/Metal). Update your graphics driver; the `bookworm-breakout` command line works meanwhile. |
| Player is silent | Check your sound output; the player needs ffmpeg like everything else. |
| Auto-grab keeps grabbing old books | It skips books with a *FREE!* badge. Converted somewhere else? Point *Set free to* at that folder. |
| A book will not download | "Audible won't hand this one over" means it was borrowed, returned, or left Plus. Books sold in parts download every part. |
| An error with a code like `BB-LIB-01` | Press **Tattle to the devs** beside it in the log. It opens a GitHub issue pre-filled with the code, app version and system, plus the error text with paths, ASINs, emails and tokens stripped. You review it before sending. |
| Audiobookshelf says 401 | The token is wrong or expired; make a new API key. |
| No tray icon on GNOME | Install the *AppIndicator and KStatusNotifierItem Support* extension. The watcher works without it. |
| "Share my spot" is greyed out | Bookworm doesn't know which Audible book this is. Load your library once, then reopen the book. |

## Is this allowed?

Use it for **books you paid for, for your own listening**. Don't share the freed files. Laws on removing copy protection differ by country (in the US, the DMCA is strict), so that part is on you. Not affiliated with Audible or Amazon.

## Safety

The sign-in is sealed with a key kept in your system keyring (KWallet/GNOME Keyring, Windows Credential Manager, macOS Keychain). No keyring? It falls back to a plain file readable only by you, as audible-cli does. Details and automated checks: [SECURITY.md](SECURITY.md).

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org).

- Committers and reviewers: [mottipython](https://github.com/mottipython)
- Approvers: [mottipython](https://github.com/mottipython)

Only files built from this repository by its GitHub Actions release workflow are signed, and each release is approved by
hand before signing. The bundled ffmpeg is upstream's build and is not signed by this project. What the app sends where
is in the [privacy policy](PRIVACY.md).

## How it's built

I wrote this with a lot of help from AI coding tools (Claude and Gemini). I direct the work, test it, and decide what ships. To keep it honest, every change goes through CI with tests, cargo audit and Snyk, fuzzing runs every week, and GitHub secret scanning and Dependabot watch the repo. If you find a problem, see [SECURITY.md](SECURITY.md) or open an issue.

## Friends and credits

Built on [ffmpeg](https://ffmpeg.org/) (bundled under the LGPL; each package carries `LICENSE-ffmpeg.txt` and `FFMPEG-SOURCE.txt` with the exact version and source) and [egui](https://github.com/emilk/egui). Talks to Audible the way its own iPhone app does; [audible-cli](https://github.com/mkb79/audible-cli) mapped that road first. Hat tip to [Libation](https://github.com/rmcrackan/Libation) and [OpenAudible](https://openaudible.org/), who broke out first.

The window uses the Comfortaa font under the [SIL Open Font License](assets/Comfortaa-LICENSE.txt). Code © 2026 Motti Schleider, under [AGPL-3.0-or-later](LICENSE): use it, change it, share it, and if you share a changed version (even as a web service), share its source too. If it saved you some time, you can [buy me a coffee on Ko-fi](https://ko-fi.com/mottipython).
