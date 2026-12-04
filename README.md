# <img src="assets/bookworm-breakout.svg" width="40" alt=""> Bookworm Breakout

Downloads your own Audible books and converts `.aax` to `.m4b` in `Author/Title/` folders for
Audiobookshelf. No re-encoding; chapters and cover are kept. Originals are not touched.
For personal use. Linux only.

## Install

Download the `.rpm` or `.deb` from the latest release, then:

    sudo dnf install ./bookworm-breakout-*.rpm     # Fedora, Nobara
    sudo apt install ./bookworm-breakout_*.deb     # Debian, Ubuntu

From source (needs `ffmpeg` and `python3`): `cargo install --path .`

## Use

**Window** (`bookworm-breakout-gui`): Setup installs [audible-cli](https://github.com/mkb79/audible-cli) and
signs you in through your browser; Library downloads books as `.aax`; Convert converts a folder.

The sign-in is saved unencrypted in `~/.audible/`, readable only by you. An existing sign-in is
never overwritten.

**Command line**:

    bookworm-breakout <file.aax | folder>... <output-folder>

Existing outputs are skipped. `.aaxc` is not supported.

## Credits

The window uses the Comfortaa font under the [SIL Open Font License](assets/Comfortaa-LICENSE.txt).
