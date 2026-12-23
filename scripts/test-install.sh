#!/bin/sh
# Try install.sh, offline, on the archive that package.sh left in dist/.
set -eu
repo=$(cd "$(dirname "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

NOCAP_BASE_URL=file://$repo/dist sh "$repo/scripts/install.sh" "$tmp/bin"
"$repo/scripts/check-install.sh" "$tmp/bin/nocap"

# A damaged archive installs nothing.
cp -R "$repo/dist" "$tmp/damaged"
for archive in "$tmp"/damaged/*.tar.gz; do echo damage >>"$archive"; done
if NOCAP_BASE_URL=file://$tmp/damaged sh "$repo/scripts/install.sh" "$tmp/none" 2>"$tmp/err"; then
    echo "FAILED: a damaged archive was accepted" >&2
    exit 1
fi
grep -q 'does not match' "$tmp/err"
[ ! -e "$tmp/none/nocap" ]

# Another platform is refused.
mkdir "$tmp/other"
# shellcheck disable=SC2016 # For the script being written.
printf '#!/bin/sh\n[ "$1" = -s ] && echo Linux || echo aarch64\n' >"$tmp/other/uname"
chmod +x "$tmp/other/uname"
if PATH=$tmp/other:$PATH sh "$repo/scripts/install.sh" "$tmp/none" 2>"$tmp/err"; then
    echo "FAILED: an unsupported platform was accepted" >&2
    exit 1
fi
grep -q 'no release for Linux aarch64' "$tmp/err"

echo "install.sh: all checks passed"
