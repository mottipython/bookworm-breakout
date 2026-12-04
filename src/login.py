"""Amazon external-browser sign-in for audible-cli, driven over stdin/stdout by the GUI."""
import os
import sys
from pathlib import Path

import audible

os.umask(0o077)
country = sys.argv[1]
folder = Path.home() / ".audible"
config, auth_file = folder / "config.toml", folder / "audible.json"
if config.exists() or auth_file.exists():
    sys.exit(f"{folder} already holds a sign-in; not overwriting it")


def ask(url):
    print(url, flush=True)
    return sys.stdin.readline().strip()


auth = audible.Authenticator.from_login_external(locale=country, login_url_callback=ask)
folder.mkdir(exist_ok=True)
auth.to_file(auth_file, encryption=False)
config.write_text(
    'title = "Audible Config File"\n\n[APP]\nprimary_profile = "audible"\n\n'
    f'[profile.audible]\nauth_file = "audible.json"\ncountry_code = "{country}"\n'
)
