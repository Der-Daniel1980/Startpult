# Startpult

Startet die eigenen Programme: unter Windows über ein Widget auf dem Desktop und eine schmale Leiste am Bildschirmrand,
unter Linux über das Rechtsklick-Menü eines Symbols in der Taskleiste.

Fertige Programme gibt es unter [Releases](https://github.com/Der-Daniel1980/Startpult/releases/latest): `Startpult.exe`
für Windows, `startpult-linux-x64.tar.gz` für Linux. Sie sind nicht signiert, Windows kann deshalb warnen.

## Windows 10/11

`Startpult.exe` in einen eigenen Ordner legen und starten. Beim ersten Mal stehen die eigenen Programme schon in der Liste.

- **Klick** startet ein Programm. Ist es schon offen, kommt sein Fenster nach vorn.
- **Rechtsklick** auf Widget oder Leiste öffnet das Menü. Dort legen Haken fest, was im Widget und was in der Leiste steht.
- **Position:** Widget oder Leiste mit gedrückter Maustaste ziehen. Die Leiste legt sich an den nächsten Bildschirmrand;
  im Menü geht das auch über die Pfeile bei „Rand für die Leiste“.
- **Kacheln:** Spalten × Zeilen des Widgets im Menü mit − und + einstellen, zum Beispiel 3 × 3 oder 4 × 2. ⇄ tauscht
  Breit- und Hochformat. Es haben immer alle angehakten Programme Platz.
- **Durchsichtig:** zwei Regler im Menü, 0 bis 100 %. Nur der Hintergrund wird durchsichtig, Symbole und Namen bleiben.
- **Hinzufügen:** Programm oder Verknüpfung auf Widget, Leiste oder Menü ziehen, oder im Menü „Programm hinzufügen …“.
- **Entfernen:** im Menü auf das × in der Zeile. Das Programm selbst bleibt unberührt.
- **Reihenfolge:** im Menü die Zeile am Namen ziehen.

Widget und Leiste liegen hinter allen Fenstern und bleiben bei „Desktop anzeigen“ (Win+D) sichtbar. Mit „Leiste immer im
Vordergrund“ liegt die Leiste über den Fenstern und blendet sich aus, wenn auf ihrem Bildschirm etwas im Vollbild läuft.

Sind Widget und Leiste beide ausgeschaltet: `Startpult.exe` noch einmal starten, dann öffnet sich das Menü.

Programme mit Adminrechten (Netzschalter) fragen beim Start wie gewohnt nach. Startpult selbst braucht keine.

Zum Entfernen im Menü den Haken bei „Mit Windows starten“ wegnehmen, Startpult beenden und den Ordner löschen.

## Linux (x86-64)

1. Archiv entpacken, am besten neben die Ordner von Stimmpult und Tonfang, und Startpult einmal starten:

       tar -xzf startpult-linux-x64.tar.gz
       ./startpult/startpult

   Stimmpult und Tonfang werden dabei gesucht: neben Startpult, im Benutzerverzeichnis, in Downloads und an ähnlichen Orten.
2. „Startpult“ im Startmenü suchen, Rechtsklick, „An Fensterleiste anheften“ (KDE) oder „An Dash anheften“ (GNOME).
3. Rechtsklick auf das Symbol zeigt die Programme. Ein normaler Klick öffnet das Fenster, in dem man Programme an- und
   abhakt, hinzufügt oder entfernt.

Das Menü zeigt der Desktop selbst an, Startpult läuft dafür nicht im Hintergrund. Wird ein Ordner verschoben, Startpult
einmal starten, dann stimmen die Pfade wieder.

Zum Entfernen `./startpult/startpult --entfernen` ausführen und den Ordner löschen. `--einrichten` legt das Menü ohne Fenster an.

## Aktualisieren

Startpult sucht einmal am Tag bei GitHub nach einer neuen Version, lädt und prüft sie im Hintergrund und spielt sie ein:

- **Windows:** Startpult startet sich dafür selbst neu, sobald sein Menü zu ist, nichts gezogen wird und nichts im
  Vollbild läuft. Widget und Leiste bleiben an ihrem Platz.
- **Linux:** gesucht wird beim Öffnen des Fensters, eingespielt beim Schließen. Im Hintergrund läuft nichts.

Danach erscheint einmal „Aktualisiert auf Version …“. Im Menü (Linux: im Fenster) lässt sich „Automatisch aktualisieren“
abschalten, „Jetzt suchen“ und „Jetzt aktualisieren“ gehen immer von Hand. Wer 0.2.0 hat, muss einmal von Hand laden.

- Geladen wird nur aus den Releases dieses Projekts, über HTTPS und nur mit passender SHA-256-Prüfsumme. An GitHub geht
  dabei nur „Startpult/Version“.
- Die alte Version bleibt im Ordner `Startpult-Update` neben dem Programm. Startet die neue nicht, kommt die alte von
  selbst zurück und die neue wird übersprungen. Der Ordner `daten` bleibt unberührt.
- Lässt sich der Programmordner nicht ändern oder liegt er auf einem Stick mit FAT, zeigt Startpult nur einen Hinweis.

## Einstellungen

Sie liegen im Ordner `daten` neben dem Programm (`startpult.txt`). `STARTPULT_DATEN` legt einen anderen Ordner fest.

## Entwickeln (WSL, mit `zig` und `cargo-zigbuild`)

    bash tools/cargo.sh test                # Tests, auch Bedienung des Linux-Fensters ohne Bildschirm
    bash tools/cargo-win.sh test --no-run   # Tests für Windows bauen, danach die EXE unter Windows starten
    bash tools/fertigstellen.sh             # beide Fassungen und die Release-Dateien in dist/
    bash tools/updateprobe.sh linux ~/probe # Updater mit echten Programmen prüfen (auch „windows“), siehe Kopf der Datei

`src/kern.rs` (Liste, Einstellungen, Maße), `update.rs` (Updater) und `netz.rs` (HTTPS, Prüfsummen) nutzen beide Fassungen.
Windows: `fenster.rs`, `system.rs`. Linux: `linux.rs`, `menueeintrag.rs`. Unter Windows sucht und lädt ein eigener kurzer
Prozess (`Startpult.exe --hintergrund`), damit das Widget dauerhaft klein bleibt.

### Neue Version veröffentlichen

1. Version in `Cargo.toml` erhöhen. Das ist die einzige Stelle; Menü, Dateieigenschaften und Updater lesen sie dort.
2. Tests laufen lassen, dann `bash tools/fertigstellen.sh`. In `dist/` liegen danach immer dieselben vier Dateien:
   `Startpult.exe`, `startpult-linux-x64.tar.gz`, `LIZENZEN-DRITTER.md` und `SHA256SUMS`.
3. Änderungen committen und hochladen.
4. Release anlegen, die Nummer genau wie in `Cargo.toml`, mit `v` davor (in `dist/`):
   `gh release create vX.Y.Z Startpult.exe startpult-linux-x64.tar.gz LIZENZEN-DRITTER.md SHA256SUMS --title "Startpult X.Y.Z" --notes "…"`

Der Updater nimmt nur Releases an, deren Tag `vX.Y.Z` lautet, die keine Vorabversion sind und Programm und `SHA256SUMS`
enthalten. Prüfbauten (`--features testbau`) sprechen mit einem lokalen Testserver und gehören nie in ein Release;
`fertigstellen.sh` bricht ab, falls doch einer hineingerät.

## Lizenz

[MIT](LICENSE). Enthaltene Bibliotheken: [LIZENZEN-DRITTER.md](LIZENZEN-DRITTER.md).
