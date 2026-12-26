#!/bin/sh
# Makes the zip that people download, in target/release-zip. Run it in Git Bash on Windows:
#     ./release.sh <the packaged Companion module, a .tgz>
# It builds with the names of this PC's folders left out, because a Rust program otherwise carries the Windows
# username of whoever built it. It stops if the name is still there.
set -e
cd "$(dirname "$0")"
MODULE="$1"; [ -f "$MODULE" ] || { echo "Give the packaged Companion module, from: npm run package"; exit 1; }
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
HOME_DIR=$(cygpath -w "$HOME"); HERE=$(cygpath -w "$PWD")
# These replace the flags in .cargo/config.toml, so crt-static has to be here too
export RUSTFLAGS="-C target-feature=+crt-static --remap-path-prefix=$HOME_DIR\\.cargo=cargo --remap-path-prefix=$HOME_DIR\\.rustup=rustup --remap-path-prefix=$HERE=src"
export CFLAGS="/pathmap:$HOME_DIR=."
cargo build --release --locked --target-dir target/public
EXE=target/public/release/jackfield-emergency-tape.exe
if grep -aqi "$(basename "$HOME")" "$EXE"; then echo "STOP: the program still has your username in it"; exit 1; fi

NAME="jackfield-emergency-tape-$VERSION-windows"; OUT="target/release-zip/$NAME"
rm -rf "$OUT" "$OUT.zip"; mkdir -p "$OUT/docs/fonts"
cp "$EXE" LICENSE README.md "$OUT/"
cp "$MODULE" "$OUT/$(basename "$MODULE" | sed "s/-\([0-9]\)/-companion-\1/")"   # the name that the README gives
cp docs/*.md docs/*.txt docs/*.png "$OUT/docs/"
cp web/fonts/*.txt "$OUT/docs/fonts/"
cp companion-module/LICENSE "$OUT/docs/COMPANION-MODULE-LICENSE.txt"
(cd "$OUT" && sha256sum ./*.exe ./*.tgz | sed 's/\*\.\//*/' > SHA256SUMS.txt)
powershell -NoProfile -Command "Compress-Archive -Path '$OUT' -DestinationPath '$OUT.zip'"
(cd target/release-zip && sha256sum "$NAME.zip" | tee "$NAME.zip.sha256")
