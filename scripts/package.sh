#!/bin/sh
# Build a release binary and pack it for a GitHub Release.
#
#   scripts/package.sh TARGET
#
# TARGET is aarch64-apple-darwin or x86_64-unknown-linux-musl (which needs
# musl-gcc). Writes dist/nocap-TARGET.tar.gz and its .sha256.
set -eu
cd "$(dirname "$0")/.."

target=${1:?usage: scripts/package.sh TARGET}
case $target in
    aarch64-apple-darwin)
        # The oldest macOS with Accelerate's current BLAS interface, which
        # ggml is built against.
        export MACOSX_DEPLOYMENT_TARGET=13.3
        ;;
    x86_64-unknown-linux-musl) ;;
    *)
        echo "not a released platform: $target" >&2
        exit 2
        ;;
esac

cargo build --release --locked --target "$target"

name=nocap-$target
rm -rf "dist/$name"
mkdir -p "dist/$name/docs" "dist/$name/skills/nocap"
cp "${CARGO_TARGET_DIR:-target}/$target/release/nocap" LICENSE \
    THIRD-PARTY-NOTICES.md README.md "dist/$name/"
cp docs/reference.md "dist/$name/docs/"
cp skills/nocap/SKILL.md "dist/$name/skills/nocap/"
# Comes with the compiler that built the binary.
cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" \
    "dist/$name/RUST-STD-COPYRIGHT.html"

# macOS tar would otherwise add its own metadata files.
COPYFILE_DISABLE=1 tar -czf "dist/$name.tar.gz" -C dist "$name"
cd dist
if command -v sha256sum >/dev/null; then
    sha256sum "$name.tar.gz" >"$name.tar.gz.sha256"
else
    shasum -a 256 "$name.tar.gz" >"$name.tar.gz.sha256"
fi
