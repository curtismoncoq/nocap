#!/bin/sh
# Check an installed or unpacked nocap, offline and without touching your files.
#
#   scripts/check-install.sh [NOCAP]
#
# NOCAP is the binary, by default the `nocap` on PATH. Its version must be the
# one in this checkout. Substitutes from tests/ stand in for yt-dlp and the
# other tools, so nothing reaches YouTube and no model is downloaded.
set -eu
repo=$(cd "$(dirname "$0")/.." && pwd)
nocap=$(command -v "${1:-nocap}") || {
    echo "no such program: ${1:-nocap}" >&2
    exit 1
}
case $nocap in
    /*) ;;
    *) nocap=$PWD/$nocap ;;
esac
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$repo/Cargo.toml")

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
cd "$root"
mkdir home tmp work tools youtube fake
for tool in yt-dlp ffmpeg ffprobe deno; do
    ln -s "$repo/tests/support/fake-tool" "tools/$tool"
done
ln -s "$repo/tests/support/fake-yt-dlp" youtube/yt-dlp
cp "$repo"/tests/fixtures/talk/* fake/
cd work

# run STATUS PATH ARGS...: run nocap in an empty environment and expect STATUS.
# Leaves stdout in ../out and stderr in ../err.
run() {
    want=$1 path=$2
    shift 2
    got=0
    env -i PATH="$path" HOME="$root/home" TMPDIR="$root/tmp" \
        NOCAP_FAKE_DIR="$root/fake" \
        "$nocap" "$@" >../out 2>../err || got=$?
    [ "$got" = "$want" ] || fail "\`nocap $*\` exited $got, not $want"
}
fail() {
    echo "FAILED: $1" >&2
    cat ../out ../err >&2
    exit 1
}
# has FILE TEXT
has() {
    grep -qF -- "$2" "../$1" || fail "no '$2' in std$1"
}

run 0 "$root/tools" --version
[ "$(cat ../out)" = "nocap $version" ] || fail "not version $version"

run 0 "$root/tools" --help
has out 'Usage:'

run 0 "$root/tools" doctor
has out 'yt-dlp'
run 0 "$root/tools" doctor --json
python3 -I -c 'import json, sys; json.load(sys.stdin)' <../out || fail "doctor --json is not JSON"

run 0 "$root/youtube" --captions-only dQw4w9WgXcQ
has out '# How Tides Work'
has out 'The moon pulls on the ocean,'
[ -f ../fake/calls/1/argv ] || fail "the substitute yt-dlp was not run"
run 0 "$root/youtube" --captions-only --json dQw4w9WgXcQ
has out 'manual_captions'

if [ "$(uname -s)" = Linux ]; then
    : >a.wav
    run 5 "$root/tools" --model parakeet-v3 a.wav
    has err 'error[UNSUPPORTED_PLATFORM]'
    # A video with no captions would need transcription too.
    echo '{"language": "en", "duration": 60}' >../fake/info.json
    run 5 "$root/youtube" --no-cache dQw4w9WgXcQ
    has err 'error[UNSUPPORTED_PLATFORM]'
fi

echo "nocap $version at $nocap: all checks passed"
