#!/bin/sh
# Write THIRD-PARTY-NOTICES.md from Cargo.lock: the hand-written introduction,
# the licence files of the native code, and the Rust crates' licences.
#
#   scripts/notices.sh          rewrite the file
#   scripts/notices.sh --check  fail if it is out of date
#
# Needs cargo-about (the version CI uses is in .github/workflows/release.yml); set
# CARGO_ABOUT if it is not on PATH.
set -eu
cd "$(dirname "$0")/.."

cargo_about=${CARGO_ABOUT:-cargo-about}
out=$(mktemp)
trap 'rm -f "$out"' EXIT

# cargo-about then reads only what is on disk, so the result does not depend on
# a licence service.
cargo fetch --locked --quiet
metadata=$(cargo metadata --locked --format-version 1)

# The directory of a dependency's sources.
crate() {
    printf '%s' "$metadata" | python3 -I -c '
import json, os, sys
for package in json.load(sys.stdin)["packages"]:
    if package["name"] == sys.argv[1]:
        print(os.path.dirname(package["manifest_path"]))
        break
else:
    sys.exit("no crate " + sys.argv[1])
' "$1"
}

# A heading and a file, as it is.
licence() {
    # shellcheck disable=SC2016 # The backticks are Markdown.
    printf '\n### %s\n\n```text\n' "$1"
    cat "$2"
    # shellcheck disable=SC2016
    printf '```\n'
}

transcribe=$(crate transcribe-cpp-sys)
aws=$(crate aws-lc-sys)

{
    cat packaging/notices/intro.md
    licence "transcribe.cpp (macOS)" "$transcribe/LICENSE"
    licence "ggml (macOS)" "$transcribe/ggml/LICENSE"
    licence "miniz (macOS)" "$transcribe/src/third_party/miniz/LICENSE"
    licence "Silero VAD (macOS)" "$transcribe/src/third_party/silero_vad/LICENSE"
    licence "AWS-LC" "$aws/aws-lc/LICENSE"
    licence "musl libc (Linux)" packaging/notices/musl-COPYRIGHT
    printf '\n'
    "$cargo_about" generate --frozen --fail packaging/notices/crates.hbs
} >"$out"

if [ "${1:-}" = --check ]; then
    diff -u THIRD-PARTY-NOTICES.md "$out" || {
        echo "THIRD-PARTY-NOTICES.md is out of date: run scripts/notices.sh" >&2
        exit 1
    }
else
    cp "$out" THIRD-PARTY-NOTICES.md
    chmod 644 THIRD-PARTY-NOTICES.md
fi
