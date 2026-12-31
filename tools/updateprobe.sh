#!/bin/bash
# Prüfbauten für den Updater herstellen (in WSL oder unter Linux): bash tools/updateprobe.sh linux|windows <Zielordner>
# Danach starten: <Zielordner>/updateprobe <Zielordner>   (Windows: updateprobe.exe, dort unter Windows)
# Prüfbauten sprechen mit einem lokalen Testserver und dürfen nie weitergegeben werden.
set -e
art="$1" ziel="$2"; [ -n "$ziel" ] || { echo "Aufruf: updateprobe.sh linux|windows <Zielordner>"; exit 1; }
mkdir -p "$ziel"; ziel="$(cd "$ziel" && pwd)"
cd "$(dirname "$0")/.."
if [ "$art" = windows ]; then bauen=tools/cargo-win.sh unter=x86_64-pc-windows-gnu/release e=.exe; else bauen=tools/cargo.sh unter=release e=""; fi
export CARGO_TARGET_DIR="$HOME/startpult-pruefbau-$art"
bau() { bash $bauen build --release --features testbau --config profile.release.lto=false --config profile.release.codegen-units=16 "$@" 2>&1 | { grep -E "^(warning|error)" -A9 || true; }; }
bau --example updateprobe
cp "$CARGO_TARGET_DIR/$unter/examples/updateprobe$e" "$ziel/"
while read -r v f; do
  STARTPULT_TESTVERSION=$v STARTPULT_TESTFEHLER=$f bau --bin startpult
  cp "$CARGO_TARGET_DIR/$unter/startpult$e" "$ziel/$v$e"
done <<< $'9.0.0 nein\n9.1.0 nein\n9.2.0 absturz\n9.3.0 haenger\n9.4.0 selbsttest'
ls "$ziel"
