#!/bin/bash
# Alles für ein Release bauen (in WSL): dist/ mit Startpult.exe, Linux-Archiv, Lizenzen und SHA256SUMS.
# Die Startpult.exe im Projektordner, die vielleicht gerade läuft, bleibt unberührt.
set -eo pipefail
cd "$(dirname "$0")/.."
. "$HOME/.cargo/env"
# Die Version steht nur in Cargo.toml; startpult.rc ist eine Vorlage dafür
v=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
python3 tools/symbol.py
python3 tools/symbole-linux.py
sed "s/@PUNKT@/$v/; s/@KOMMA@/${v//./,},0/" symbol/startpult.rc > symbol/tmp.rc
(cd symbol && "$HOME/.local/bin/zig" rc /fo startpult.res tmp.rc); rm symbol/tmp.rc
bash tools/cargo-win.sh build --release --bin startpult & w=$!
bash tools/cargo.sh build --release --bin startpult
wait $w
win="$HOME/startpult-win/x86_64-pc-windows-gnu/release/startpult.exe" lin="$HOME/startpult-target/release/startpult"

# Nichts aus Prüfbauten und kein Benutzername im fertigen Programm, und die richtige Version
for p in "$win" "$lin"; do
    if grep -qaE "STARTPULT_TEST|StartpultPruefung|/home/$USER|Users.$USER" "$p"; then echo "FEHLER: $p enthält Testadresse oder Benutzername"; exit 1; fi
    # WSL startet auch die Windows-Fassung
    [ "$("$p" --selbsttest | tr -d '\r')" = "Startpult $v" ] || { echo "FEHLER: $p besteht den Selbsttest für $v nicht"; exit 1; }
done

# Die Namen erwartet auch der Updater (src/update.rs), nicht ändern
python3 tools/lizenzen.py
mkdir -p dist
cp "$win" dist/Startpult.exe
cp LIZENZEN-DRITTER.md dist/
tar --owner=0 --group=0 --numeric-owner --mode=u=rwX,go=rX --transform='s,^,startpult/,' \
    -czf dist/startpult-linux-x64.tar.gz -C "$(dirname "$lin")" startpult -C "$PWD" README.md LICENSE LIZENZEN-DRITTER.md
(cd dist && sha256sum LIZENZEN-DRITTER.md Startpult.exe startpult-linux-x64.tar.gz > SHA256SUMS)
echo "Fertig: Startpult $v"; ls -l dist; cat dist/SHA256SUMS
