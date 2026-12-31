//! Fälle, die es nur unter Linux gibt: Getauscht wird beim Schließen des Fensters.
use super::*;

/// Fenster öffnen; es lädt das Update und schließt sich, sobald es bereitliegt
pub fn anstossen(f: &Fall) -> Child {
    f.befehl().env("STARTPULT_TESTZU", "bereit").spawn().unwrap()
}

pub fn faelle() -> Vec<Pruefung> {
    vec![("normal", normal), ("knopf", knopf), ("offen", beim_oeffnen)]
}

pub fn waechter() -> impl FnOnce() -> bool {
    || true
}

fn menue(f: &Fall) -> String {
    fs::read_to_string(f.ordner.join("share/applications/startpult.desktop")).unwrap_or_default()
}

/// Der Eintrag im Startmenü zeigt weiter auf das Programm
fn menue_stimmt(f: &mut Fall) {
    let t = menue(f);
    let soll = format!("Exec=\"{}\"\n", f.exe.display());
    f.pruefe("Menüeintrag zeigt auf denselben Pfad und hat das Programm darin", t.contains(&soll) && t.contains("Name=Prüfling"));
}

fn normal(b: &Path) -> bool {
    let mut f = Fall::neu(b, "normal", "9.1.0");
    let ok = anstossen(&f).wait().is_ok_and(|s| s.success());
    let ruhe = f.bis(3, |s| s.laufende() == 0);
    f.pruefe("Fenster geschlossen: neue Version liegt an ihrem Platz, nichts läuft mehr", ok && ruhe && f.ist("9.1.0") && f.hat("probe=9.1.0 0"));
    menue_stimmt(&mut f);
    let gleich = fs::read(f.update("spnormal-vorher")).ok() == fs::read(b.join("9.0.0")).ok();
    f.pruefe("Alte Version aufgehoben", gleich);
    let _k = f.starten();
    let da = f.bis(20, |s| s.fertig("9.1.0")) && f.eine_laeuft();
    f.pruefe("Nächstes Öffnen: neue Version hat sich gemeldet, genau eine läuft", da);
    menue_stimmt(&mut f);
    let n = f.pakete();
    f.pruefe("Paket genau einmal geladen", n == 1);
    f.daten_unveraendert();
    f.ende()
}

fn knopf(b: &Path) -> bool {
    let mut f = Fall::mit(b, "knopf", "9.1.0", Server::Gut, false);
    let _k = f.befehl().env("STARTPULT_TESTZU", "knopf").spawn().unwrap();
    let da = f.bis(30, |s| s.fertig("9.1.0")) && f.eine_laeuft();
    f.pruefe("Automatik aus, „Jetzt aktualisieren“: laden, schließen, tauschen, neu öffnen", da);
    menue_stimmt(&mut f);
    f.daten_unveraendert();
    f.ende()
}

/// Fenster hart beendet, bevor getauscht wurde: Das nächste Öffnen holt es nach
fn beim_oeffnen(b: &Path) -> bool {
    let mut f = Fall::neu(b, "offen", "9.1.0");
    let _k = f.starten();
    let da = f.bis(20, |s| s.hat("bereit=9.1.0")) && f.ist("9.0.0");
    f.pruefe("Geladen und bereitgelegt, offenes Fenster läuft unverändert weiter", da && f.laufende() == 1);
    f.abschiessen();
    let _k = f.starten();
    let da = f.bis(20, |s| s.fertig("9.1.0")) && f.eine_laeuft();
    f.pruefe("Beim nächsten Öffnen eingespielt", da);
    f.daten_unveraendert();
    f.ende()
}
