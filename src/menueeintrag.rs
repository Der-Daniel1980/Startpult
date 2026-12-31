//! Der Eintrag im Startmenü von Linux (`startpult.desktop`). Seine „Actions“ sind das Rechtsklick-Menü des Symbols in der
//! Taskleiste. Das Menü zeigt der Desktop selbst an, Startpult muss dafür nicht laufen.
use crate::kern::Einstellungen;
use std::{env, fs, io, path::{Path, PathBuf}};

const TONFANG: &[u8] = include_bytes!("../symbol/linux/tonfang.png");
const STIMMPULT: &[u8] = include_bytes!("../symbol/linux/stimmpult.png");
const STARTPULT: &[u8] = include_bytes!("../symbol/linux/startpult.png");
/// Programme mit eigenem Symbol: (Name, Dateiname, Symbol)
pub const BEKANNTE: [(&str, &str, &[u8]); 2] = [("Stimmpult", "stimmpult", STIMMPULT), ("Tonfang", "tonfang", TONFANG)];

/// Text für „Name=“ und „Icon=“
fn text(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t")
}

/// Pfad für „Exec=“: in Anführungszeichen, dann noch einmal wie jeder andere Text geschützt
fn befehl(pfad: &str) -> String {
    let mut s = String::from("\"");
    for c in pfad.chars() {
        match c {
            '"' | '`' | '$' | '\\' => s.extend(['\\', c]),
            '%' => s += "%%",
            c => s.push(c),
        }
    }
    // GNOME prüft das erste Wort, bevor es „%%“ zurückübersetzt, und verwirft sonst den ganzen Eintrag
    let vorweg = if pfad.contains('%') { "env " } else { "" };
    vorweg.to_owned() + &text(&(s + "\""))
}

pub fn inhalt(e: &Einstellungen, selbst: &str, symbole: &Path) -> String {
    let v = e.sichtbar(true);
    let namen: String = v.iter().map(|i| format!("p{i};")).collect();
    let bild = |datei: &str| text(&symbole.join(datei).to_string_lossy());
    let mut t = format!(
        "[Desktop Entry]\nType=Application\nVersion=1.1\nName=Startpult\nComment=Eigene Programme starten\nExec={}\nIcon={}\nTerminal=false\nCategories=Utility;\nStartupWMClass=startpult\n",
        befehl(selbst),
        bild("startpult.png")
    );
    if !v.is_empty() {
        t += &format!("Actions={namen}\n");
    }
    for i in v {
        let p = &e.programme[i];
        t += &format!("\n[Desktop Action p{i}]\nName={}\nExec={}\n", text(&p.name), befehl(&p.pfad));
        if let Some(b) = BEKANNTE.iter().find(|b| dateiname(&p.pfad) == b.1) {
            t += &format!("Icon={}\n", bild(&format!("{}.png", b.1)));
        }
    }
    t
}

pub fn dateiname(pfad: &str) -> String {
    Path::new(pfad).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `$XDG_DATA_HOME/applications/startpult.desktop`, meist unter `~/.local/share`
pub fn ort() -> Option<PathBuf> {
    let daten = env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
    let daten = daten.or_else(|| env::home_dir().map(|h| h.join(".local/share")))?;
    Some(daten.join("applications/startpult.desktop"))
}

/// Nur schreiben, wenn sich etwas geändert hat. Umbenennen statt Überschreiben: der Desktop liest nie eine halbe Datei.
fn ablegen(datei: &Path, inhalt: &[u8]) -> io::Result<()> {
    if fs::read(datei).is_ok_and(|alt| alt == inhalt) {
        return Ok(());
    }
    if let Some(o) = datei.parent() {
        fs::create_dir_all(o)?;
    }
    let neu = datei.with_extension("neu");
    fs::write(&neu, inhalt)?;
    fs::rename(&neu, datei)
}

pub fn anlegen(e: &Einstellungen, daten: &Path) -> io::Result<()> {
    let symbole = daten.join("symbole");
    ablegen(&symbole.join("startpult.png"), STARTPULT)?;
    for (_, datei, bild) in BEKANNTE {
        ablegen(&symbole.join(format!("{datei}.png")), bild)?;
    }
    let ort = ort().ok_or_else(|| io::Error::other("Benutzerverzeichnis nicht gefunden"))?;
    ablegen(&ort, inhalt(e, &crate::update::selbst().to_string_lossy(), &symbole).as_bytes())
}

pub fn entfernen() -> io::Result<()> {
    match ort().map(fs::remove_file) {
        Some(Err(f)) if f.kind() != io::ErrorKind::NotFound => Err(f),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nur_angehakte_im_menue() {
        let mut e = Einstellungen::default();
        e.aufnehmen("Stimmpult", "/opt/stimmpult");
        e.aufnehmen("Tonfang", "/opt/tonfang");
        e.aufnehmen("Drei", "/opt/drei");
        e.programme[0].leiste = false;
        let t = inhalt(&e, "/opt/startpult", Path::new("/opt/symbole"));
        assert!(t.contains("\nActions=p1;p2;\n") && !t.contains("Stimmpult"));
        assert!(t.contains("[Desktop Action p1]\nName=Tonfang\nExec=\"/opt/tonfang\"\nIcon=/opt/symbole/tonfang.png\n"));
        assert!(t.ends_with("[Desktop Action p2]\nName=Drei\nExec=\"/opt/drei\"\n"));
        e.programme.clear();
        assert!(!inhalt(&e, "/s", Path::new("/")).contains("Actions"));
    }

    #[test]
    fn schwierige_pfade_geschuetzt() {
        assert_eq!(befehl("/a b/ü"), "\"/a b/ü\"");
        assert_eq!(befehl("/a$b\"c%"), r#"env "/a\\$b\\"c%%""#);
        assert_eq!(befehl(r"/a\b"), r#""/a\\\\b""#);
        assert_eq!(text("a\nExec=böse"), "a\\nExec=böse");
    }
}
