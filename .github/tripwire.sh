#!/usr/bin/env bash
# Hashes the upstream files that show how Audible's API changes.
#   tripwire.sh update   rewrite .github/tripwire.sha256 from upstream
#   tripwire.sh check    print the paths whose upstream hash differs, one per line
set -euo pipefail
cd "$(dirname "$0")"
files=(
  src/audible/login.py
  src/audible/register.py
  src/audible/_device.py
  src/audible/auth.py
  src/audible/localization.py
  src/audible/aescipher.py
  src/audible/activation_bytes.py
)
current() {
  local f hash
  for f in "${files[@]}"; do
    hash=$(gh api -H "Accept: application/vnd.github.raw+json" "repos/mkb79/audible/contents/$f" | sha256sum | cut -d' ' -f1) || return 1
    echo "$hash  $f"
  done
}
case "${1:-}" in
  update) current >tripwire.sha256 ;;
  check)
    now=$(current)
    # diff exits 1 when something changed, which is the news and not a failure.
    { diff <(echo "$now") tripwire.sha256 || [ $? = 1 ]; } | sed -n 's/^< [0-9a-f]*  //p' ;;
  *) echo "usage: $0 update|check" >&2; exit 2 ;;
esac
