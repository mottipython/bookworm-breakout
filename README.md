# <img src="assets/aax2m4b.svg" width="40" alt=""> aax2m4b

Downloads your own Audible books and converts `.aax` to `.m4b` in `Author/Title/` folders for
Audiobookshelf. No re-encoding; chapters and cover are kept. Originals are not touched.
For personal use. Linux only.

## Install

Download the `.rpm` or `.deb` from the latest release, then:

    sudo dnf install ./aax2m4b-*.rpm     # Fedora, Nobara
    sudo apt install ./aax2m4b_*.deb     # Debian, Ubuntu

From source (needs `ffmpeg` and `python3`): `cargo install --path .`

## Use

**Window** (`aax2m4b-gui`): Setup installs [audible-cli](https://github.com/mkb79/audible-cli) and
signs you in through your browser; Library downloads books as `.aax`; Convert converts a folder.

The sign-in is saved unencrypted in `~/.audible/`, readable only by you. An existing sign-in is
never overwritten.

**Command line**:

    aax2m4b <file.aax | folder>... <output-folder>

Existing outputs are skipped. `.aaxc` is not supported.
