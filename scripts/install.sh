#!/bin/sh
# Install nocap from a GitHub Release, without sudo.
#
#   curl -fsSL https://raw.githubusercontent.com/curtismoncoq/nocap/main/scripts/install.sh | sh
#
# Installs into ~/.local/bin, or the directory given as the first argument
# (`| sh -s -- DIR`). NOCAP_VERSION=v0.1.0 picks a release other than the
# latest. NOCAP_BASE_URL downloads from somewhere else.
set -eu

fail() {
    echo "nocap install: $1" >&2
    exit 1
}

# All in a function, so that a script cut short by the network does nothing.
main() {
    dir=${1:-$HOME/.local/bin}
    release=latest/download
    [ -z "${NOCAP_VERSION:-}" ] || release=download/$NOCAP_VERSION
    base=${NOCAP_BASE_URL:-https://github.com/curtismoncoq/nocap/releases/$release}

    case "$(uname -s) $(uname -m)" in
        "Darwin arm64") target=aarch64-apple-darwin ;;
        "Linux x86_64") target=x86_64-unknown-linux-musl ;;
        *) fail "there is no release for $(uname -s) $(uname -m); nocap supports macOS on Apple Silicon and Linux x86_64" ;;
    esac
    archive=nocap-$target.tar.gz

    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    for file in "$archive" "$archive.sha256"; do
        curl -fsSL "$base/$file" -o "$tmp/$file" || fail "cannot download $base/$file"
    done
    (
        cd "$tmp"
        if command -v sha256sum >/dev/null; then
            sha256sum -c "$archive.sha256" >/dev/null
        else
            shasum -a 256 -c "$archive.sha256" >/dev/null
        fi
    ) || fail "the checksum of $archive does not match; nothing was installed"
    tar -xzf "$tmp/$archive" -C "$tmp"

    mkdir -p "$dir"
    cp "$tmp/nocap-$target/nocap" "$dir/.nocap.new"
    chmod 755 "$dir/.nocap.new"
    mv "$dir/.nocap.new" "$dir/nocap"

    echo "Installed $dir/nocap"
    case ":$PATH:" in
        *":$dir:"*) ;;
        *) echo "Add $dir to your PATH." ;;
    esac
    echo "nocap also needs yt-dlp, deno and ffmpeg; run \`nocap doctor\` to check."
}

main "$@"
