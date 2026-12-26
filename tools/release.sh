#!/bin/bash
# Builds the release zip: release/hyprshell-VERSION-windows-x64.zip and its sha256.
# Paths of the machine it is built on are kept out of the program.
set -e
cd "$(dirname "$0")/.."
V=$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml | head -1)
NAME="hyprshell-$V-windows-x64"
export RUSTFLAGS="--remap-path-prefix=$(cygpath -w "$HOME/.cargo")=cargo --remap-path-prefix=$(cygpath -w "$HOME/.rustup")=rustup --remap-path-prefix=$(cygpath -w "$PWD")=hyprshell -C link-arg=/PDBALTPATH:%_PDB%"
(cd app && CARGO_TARGET_DIR=target-next/dist cargo build --release --locked)
EXE=app/target-next/dist/release/hyprshell.exe
if grep -aqi "$(basename "$HOME")" "$EXE"; then
  echo "This user's name is still inside the program:"; grep -aoiE ".{0,60}$(basename "$HOME").{0,60}" "$EXE" | sort | uniq -c | head; exit 1
fi
OUT="release/hyprshell-$V"
rm -rf "$OUT" "release/$NAME.zip"; mkdir -p "$OUT"
cp "$EXE" LICENSE THIRD_PARTY_LICENSES.md README.md "$OUT/"
powershell -NoProfile -Command "Compress-Archive -Path '$(cygpath -w "$OUT")\*' -DestinationPath '$(cygpath -w "$PWD/release/$NAME.zip")'"
(cd release && sha256sum "$NAME.zip" | sed 's/ \*/  /' > "$NAME.zip.sha256" && cat "$NAME.zip.sha256")
