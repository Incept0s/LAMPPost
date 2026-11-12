#!/usr/bin/env bash
#
# Build LAMPPost-<version>-macos.tar.gz - the macOS download.
#
#     packaging/build-macos.sh [version]
#
# Runs on a Mac. The download is this source tree with the Rust programs
# prebuilt - the control panel, the FTP server, the mail catcher and the
# readers (universal binaries for Apple silicon and Intel when both Rust
# targets are installed, else the Mac's own). Users unpack it and run
#
#     ./install.sh
#
# which takes everything else from Homebrew, like a source install.
set -euo pipefail

VERSION=${1:-2.0}
ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
OUT=$ROOT/dist
STAGE=$ROOT/build/macos/LAMPPost-$VERSION

[ "$(uname -s)" = Darwin ] || { echo "build-macos.sh: build the macOS download on a Mac" >&2; exit 1; }
command -v cargo >/dev/null || { echo "build-macos.sh: cargo is needed (https://rustup.rs)" >&2; exit 1; }

echo "==> building the control panel, the FTP server, the mail catcher and the readers"
targets=()
if command -v rustup >/dev/null; then
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        rustup target list --installed | grep -qx "$target" && targets+=("$target")
    done
fi
BIN=$ROOT/build/macos/bin
mkdir -p "$BIN"
# crate folder:binary
PROGRAMS=(panel:lamppost-control tools:lamppost tools:lamppost-db tools:lamppost-node tools:lamppost-ftpd tools:mail-catcher tools:lamppost-mail tools:lamppost-logs)
if [ ${#targets[@]} -eq 2 ]; then
    for target in "${targets[@]}"; do
        (cd "$ROOT/panel" && cargo build --release --target "$target")
        (cd "$ROOT/tools" && cargo build --release --target "$target")
    done
    for program in "${PROGRAMS[@]}"; do
        crate=${program%%:*} name=${program#*:}
        lipo -create -output "$BIN/$name" \
            "$ROOT/$crate/target/aarch64-apple-darwin/release/$name" \
            "$ROOT/$crate/target/x86_64-apple-darwin/release/$name"
    done
    echo "    universal binaries (arm64 + x86_64)"
else
    (cd "$ROOT/panel" && cargo build --release)
    (cd "$ROOT/tools" && cargo build --release)
    for program in "${PROGRAMS[@]}"; do
        cp "$ROOT/${program%%:*}/target/release/${program#*:}" "$BIN/"
    done
    echo "    $(uname -m) only (rustup target add aarch64-apple-darwin x86_64-apple-darwin for both)"
fi

echo "==> assembling $STAGE"
rm -rf "$STAGE"
mkdir -p "$STAGE/panel" "$STAGE/tools" "$STAGE/packaging"
cp -R "$ROOT"/{src,templates,htdocs,assets,addons,install.sh,uninstall.sh,Makefile,README.md,LICENSE,THIRD-PARTY.md} "$STAGE/"
cp -R "$ROOT/packaging/macos" "$STAGE/packaging/macos"
# install.sh takes prebuilt programs from panel/ and tools/ before it tries
# to build them
install -m 755 "$BIN/lamppost-control" "$STAGE/panel/lamppost-control"
for tool in lamppost lamppost-db lamppost-node lamppost-ftpd mail-catcher lamppost-mail lamppost-logs; do
    install -m 755 "$BIN/$tool" "$STAGE/tools/$tool"
done
# licence notices of the crates compiled into these programs
python3 "$ROOT/packaging/third-party-licenses.py" "$STAGE/THIRD-PARTY-LICENSES.txt"

mkdir -p "$OUT"
TARBALL=$OUT/LAMPPost-$VERSION-macos.tar.gz
# no macOS metadata files (._*) in the archive
COPYFILE_DISABLE=1 tar -czf "$TARBALL" -C "$(dirname "$STAGE")" "$(basename "$STAGE")"
echo "==> $TARBALL"
