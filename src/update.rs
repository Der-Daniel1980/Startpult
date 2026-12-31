//! Updater über die GitHub-Releases dieses Projekts.
//!
//! Ablauf: suchen, laden, gegen SHA256SUMS prüfen, die neue Datei einmal probeweise starten und im Ordner
//! „Startpult-Update“ neben dem Programm bereitlegen. Beim Einspielen tauscht die alte, bewährte Version die Datei in
//! einem einzigen Schritt aus, startet die neue und wartet auf deren Lebenszeichen. Bleibt es aus, holt sie sich zurück
//! und sperrt die neue Version. Unter dem gewohnten Namen liegt so zu jeder Zeit ein vollständiges Programm.
//!
//! Damit das zwischen verschiedenen Versionen klappt, müssen gleich bleiben: Repo und Dateinamen, `--selbsttest`,
//! `--nach-update` und der Aufbau von `Startpult-Update/zustand.txt`.
use crate::netz::{Fehler, holen, sha256};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock},
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const REPO: &str = "Der-Daniel1980/Startpult";
pub const SEITE: &str = "https://github.com/Der-Daniel1980/Startpult/releases/latest";
/// Dateinamen im Release. Muss zu tools/fertigstellen.sh passen.
const PAKET: &str = if cfg!(windows) { "Startpult.exe" } else { "startpult-linux-x64.tar.gz" };
const SUMMEN: &str = "SHA256SUMS";
/// Größte erlaubte Datei, geladen und entpackt
const MAX_PAKET: usize = 60 << 20;
const TAG: u64 = 24 * 3600;
/// So lange darf die neue Version bis zum ersten Lebenszeichen brauchen
const GEDULD: Duration = Duration::from_secs(if cfg!(feature = "testbau") { 12 } else { 30 });

/// Mit diesem Argument meldet das Programm nur seine Version und beendet sich
const SELBSTTEST: &str = "--selbsttest";
/// Kennzeichnet den ersten, überwachten Start einer neuen Version
pub const NACH_UPDATE: &str = "--nach-update";
/// Windows: Suchen und Laden in einem eigenen kurzen Prozess, damit das Widget klein bleibt
#[cfg(windows)]
const HINTERGRUND: &str = "--hintergrund";

// ---------------------------------------------------------------- Version

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version([u32; 3]);

impl Version {
    /// Nur „1.2.3“. Alles andere, etwa „1.2.3-beta“, gilt nicht als Version.
    fn lesen(t: &str) -> Option<Version> {
        let mut v = [0; 3];
        let mut teile = t.split('.');
        for z in &mut v {
            let teil = teile.next()?;
            if teil.is_empty() || teil.len() > 6 || !teil.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *z = teil.parse().ok()?;
        }
        teile.next().is_none().then_some(Version(v))
    }

    fn eigene() -> Version {
        Version::lesen(eigene_version()).unwrap_or(Version([u32::MAX; 3]))
    }
}

#[cfg(all(test, target_os = "linux"))]
pub fn version(t: &str) -> Version {
    Version::lesen(t).unwrap()
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.0[0], self.0[1], self.0[2])
    }
}

/// Die Version steht nur in Cargo.toml. Prüfbauten dürfen sich als andere Version ausgeben.
pub fn eigene_version() -> &'static str {
    #[cfg(feature = "testbau")]
    if let Some(v) = option_env!("STARTPULT_TESTVERSION") {
        return v;
    }
    env!("CARGO_PKG_VERSION")
}

/// Pfad des Programms, einmal beim Start bestimmt: Nach dem Tausch zeigt `current_exe` unter Linux auf die alte Datei.
pub fn selbst() -> &'static Path {
    static SELBST: OnceLock<PathBuf> = OnceLock::new();
    SELBST.get_or_init(|| std::env::current_exe().unwrap_or_default())
}

// ---------------------------------------------------------------- Suchen

struct Quelle {
    api: String,
    dateien: String,
    nur_https: bool,
}

impl Quelle {
    fn github() -> Quelle {
        #[cfg(feature = "testbau")]
        if let Ok(s) = std::env::var("STARTPULT_TESTSERVER") {
            return Quelle { api: format!("{s}/latest"), dateien: format!("{s}/download"), nur_https: false };
        }
        Quelle {
            api: format!("https://api.github.com/repos/{REPO}/releases/latest"),
            dateien: format!("https://github.com/{REPO}/releases/download"),
            nur_https: true,
        }
    }

    /// Das neueste Release, falls es eine echte, höhere Version ist
    fn neueste(&self, eigene: Version) -> Result<Option<Version>, Fehler> {
        let r: serde_json::Value = serde_json::from_slice(&holen(&self.api, self.nur_https, 4 << 20)?).map_err(|_| "Antwort unverständlich")?;
        let Some(v) = r["tag_name"].as_str().and_then(|t| Version::lesen(t.strip_prefix('v')?)).filter(|v| *v > eigene) else {
            return Ok(None);
        };
        let da = |n: &str| r["assets"].as_array().is_some_and(|a| a.iter().any(|a| a["name"] == n));
        if r["draft"] == true || r["prerelease"] == true || !da(PAKET) {
            return Ok(None);
        }
        if !da(SUMMEN) {
            return Err(format!("{v} hat keine Prüfsumme").into());
        }
        Ok(Some(v))
    }
}

/// Sucht die Zeile „<64 Hexziffern>  name“ (auch „*name“)
fn summe_aus(liste: &str, name: &str) -> Option<String> {
    liste.lines().find_map(|z| {
        let (s, n) = z.trim().split_once(char::is_whitespace)?;
        let n = n.trim_start();
        let gut = n.strip_prefix('*').unwrap_or(n) == name && s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        gut.then(|| s.to_ascii_lowercase())
    })
}

// ---------------------------------------------------------------- Zustand

/// Steht in `Startpult-Update/zustand.txt`, eine Angabe je Zeile. Unbekannte Zeilen werden übergangen.
#[derive(Clone, Debug, Default, PartialEq)]
struct Zustand {
    /// Letzte erfolgreiche Suche, Sekunden seit 1970
    geprueft: u64,
    /// Geprüfte neue Version mit der Prüfsumme ihrer Programmdatei
    bereit: Option<(String, String)>,
    /// Eingespielt, hat sich aber noch nicht gemeldet; dazu die Zahl der Starts
    probe: Option<(String, u32)>,
    /// Einmal anzeigen: Diese Version ließ sich nicht einspielen
    gescheitert: Option<String>,
    gesperrt: Vec<String>,
    fehlversuche: u32,
}

impl Zustand {
    fn lesen(text: &str) -> Zustand {
        let mut z = Zustand::default();
        for (k, v) in text.lines().filter_map(|l| l.split_once('=')) {
            let (eins, zwei) = v.split_once(' ').unwrap_or((v, ""));
            match k {
                "geprueft" => z.geprueft = v.parse().unwrap_or(0),
                "bereit" => z.bereit = Some((eins.into(), zwei.into())),
                "probe" => z.probe = Some((eins.into(), zwei.parse().unwrap_or(0))),
                "gescheitert" => z.gescheitert = Some(v.into()),
                "gesperrt" => z.gesperrt.push(v.into()),
                "fehlversuche" => z.fehlversuche = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        z
    }

    fn schreiben(&self) -> String {
        let mut t = format!("geprueft={}\nfehlversuche={}\n", self.geprueft, self.fehlversuche);
        if let Some((v, s)) = &self.bereit {
            t += &format!("bereit={v} {s}\n");
        }
        if let Some((v, n)) = &self.probe {
            t += &format!("probe={v} {n}\n");
        }
        if let Some(v) = &self.gescheitert {
            t += &format!("gescheitert={v}\n");
        }
        for v in &self.gesperrt {
            t += &format!("gesperrt={v}\n");
        }
        t
    }
}

fn jetzt() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// ---------------------------------------------------------------- Dateien

/// Das Programm und sein Update-Ordner daneben
#[derive(Clone)]
pub struct Ort {
    exe: PathBuf,
    ordner: PathBuf,
}

impl Ort {
    pub fn hier() -> Ort {
        Ort::von(selbst().into())
    }

    fn von(exe: PathBuf) -> Ort {
        let ordner = exe.with_file_name("Startpult-Update");
        Ort { exe, ordner }
    }

    /// Etwa „Startpult-neu.exe“ im Update-Ordner
    fn datei(&self, zusatz: &str) -> PathBuf {
        let n = format!("{}-{zusatz}", self.exe.file_stem().unwrap_or_default().to_string_lossy());
        self.ordner.join(n).with_extension(self.exe.extension().unwrap_or_default())
    }

    fn laden(&self) -> Zustand {
        Zustand::lesen(&fs::read_to_string(self.ordner.join("zustand.txt")).unwrap_or_default())
    }

    fn aendern(&self, f: impl FnOnce(&mut Zustand)) -> io::Result<()> {
        fs::create_dir_all(&self.ordner)?;
        // Widget und Hintergrundprozess schreiben beide
        let sperre = File::create(self.ordner.join("zustand.sperre"))?;
        sperre.lock()?;
        let mut z = self.laden();
        f(&mut z);
        let neu = self.ordner.join("zustand.neu");
        schreiben(&neu, z.schreiben().as_bytes())?;
        geduldig(|| fs::rename(&neu, self.ordner.join("zustand.txt")))
    }

    /// Bereitliegende höhere Version samt Prüfsumme
    fn bereit(&self) -> Option<(Version, String)> {
        let z = self.laden();
        let (v, s) = z.bereit?;
        Version::lesen(&v).filter(|n| *n > Version::eigene() && !z.gesperrt.contains(&v)).map(|v| (v, s))
    }

    /// Darf und kann das Programm hier ohne zusätzliche Rechte ausgetauscht werden?
    fn tauschbar(&self) -> bool {
        // Aus einem Paket installiert: Sache der Paketverwaltung
        if self.exe.starts_with("/usr") && !self.exe.starts_with("/usr/local") {
            return false;
        }
        let probe = self.exe.with_file_name(format!("startpult-schreibprobe-{}", std::process::id()));
        let mut gut = fs::write(&probe, b"").is_ok();
        gut &= fs::remove_file(&probe).is_ok() && fs::create_dir_all(&self.ordner).is_ok();
        if gut && cfg!(windows) {
            // Ohne zweiten Namen (USB-Stick mit FAT) ginge der Tausch nur in zwei Schritten, und ein Abbruch
            // dazwischen ließe kein Programm zurück
            let probe = self.datei("linkprobe");
            let _ = fs::remove_file(&probe);
            gut = fs::hard_link(&self.exe, &probe).is_ok();
            let _ = fs::remove_file(&probe);
        }
        gut
    }

    /// Sperre über alle laufenden Programme hinweg; endet auch bei einem Absturz von selbst
    fn sperre(&self, name: &str) -> Option<File> {
        fs::create_dir_all(&self.ordner).ok()?;
        let f = File::create(self.ordner.join(name)).ok()?;
        f.try_lock().ok()?;
        Some(f)
    }

    /// Tauscht gerade ein anderes Startpult dieses Programm aus?
    pub fn wird_eingespielt(&self) -> bool {
        File::open(self.ordner.join("einspielen.sperre")).is_ok_and(|f| matches!(f.try_lock_shared(), Err(fs::TryLockError::WouldBlock)))
    }

    /// Diese Version nie wieder versuchen
    fn sperren(&self, v: &str) {
        let _ = self.aendern(|z| {
            z.gesperrt.retain(|x| x != v);
            z.gesperrt.push(v.into());
            z.gescheitert = Some(v.into());
            (z.bereit, z.probe, z.fehlversuche) = (None, None, 0);
        });
        let _ = fs::remove_file(self.datei("neu"));
    }

    /// Startet das Programm unter seinem gewohnten Namen
    pub fn programm_starten(&self) -> bool {
        Command::new(&self.exe).spawn().is_ok()
    }
}

fn schreiben(datei: &Path, inhalt: &[u8]) -> io::Result<()> {
    let mut f = File::create(datei)?;
    f.write_all(inhalt)?;
    f.sync_all()
}

/// Virenscanner halten frische Dateien gern kurz fest, darum einige Male versuchen
fn geduldig(f: impl Fn() -> io::Result<()>) -> io::Result<()> {
    for _ in 0..20 {
        if f().is_ok() {
            return Ok(());
        }
        sleep(Duration::from_millis(100));
    }
    f()
}

/// Legt `quelle` unter dem Namen `exe` ab und hebt das bisherige Programm als `sicherung` auf.
///
/// Zuerst bekommt das bisherige Programm einen zweiten Namen, dann ersetzt ein einziges Umbenennen den ersten.
/// Windows erlaubt das bei einer laufenden EXE nur, weil es den zweiten Namen gibt.
fn ersetzen(quelle: &Path, exe: &Path, sicherung: &Path) -> io::Result<()> {
    if sicherung.exists() {
        geduldig(|| fs::remove_file(sicherung))?;
    }
    if let Err(e) = fs::hard_link(exe, sicherung) {
        if cfg!(windows) {
            return Err(e);
        }
        fs::copy(exe, sicherung)?;
        File::open(sicherung)?.sync_all()?;
    }
    geduldig(|| fs::rename(quelle, exe))?;
    #[cfg(unix)]
    if let Some(d) = exe.parent().and_then(|d| File::open(d).ok()) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Holt das Programm aus dem Paket. Unter Windows ist das Paket schon die Programmdatei. Aus dem Linux-Archiv wird genau
/// ein Eintrag gelesen; Namen aus dem Archiv werden nie als Ziel benutzt, es kann also nichts woanders anlegen.
#[cfg(windows)]
fn auspacken(paket: Vec<u8>) -> Option<Vec<u8>> {
    Some(paket)
}

#[cfg(target_os = "linux")]
fn auspacken(paket: Vec<u8>) -> Option<Vec<u8>> {
    let mut t = tar::Archive::new(flate2::read::GzDecoder::new(&paket[..]));
    for e in t.entries().ok()? {
        let e = e.ok()?;
        if e.header().entry_type().is_file() && e.path().is_ok_and(|p| p == Path::new("startpult/startpult")) {
            let mut aus = Vec::new();
            e.take(MAX_PAKET as u64 + 1).read_to_end(&mut aus).ok()?;
            return (aus.len() <= MAX_PAKET).then_some(aus);
        }
    }
    None
}

/// Startet die neue Datei nur zum Melden ihrer Version: Läuft sie auf diesem Rechner, und ist sie die richtige?
fn selbsttest(datei: &Path, v: Version) -> bool {
    let versuch = || -> Option<bool> {
        let mut kind = Command::new(datei).arg(SELBSTTEST).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let ende = Instant::now() + Duration::from_secs(20);
        loop {
            match kind.try_wait().ok()? {
                Some(s) => {
                    let mut t = String::new();
                    kind.stdout.take()?.take(200).read_to_string(&mut t).ok()?;
                    return Some(s.success() && t.trim() == format!("Startpult {v}"));
                }
                None if Instant::now() > ende => {
                    let _ = kind.kill();
                    let _ = kind.wait();
                    return Some(false);
                }
                None => sleep(Duration::from_millis(20)),
            }
        }
    };
    (0..3).find_map(|i| {
        sleep(Duration::from_millis(300 * i));
        versuch()
    }) == Some(true)
}

// ---------------------------------------------------------------- Laden

fn herunterladen(ort: &Ort, q: &Quelle, v: Version) -> Result<(), Fehler> {
    let _sperre = ort.sperre("laden.sperre").ok_or("Lädt schon woanders")?;
    let _ = fs::remove_file(ort.datei("verworfen"));
    let liste = String::from_utf8(holen(&format!("{}/v{v}/{SUMMEN}", q.dateien), q.nur_https, 64 << 10)?).unwrap_or_default();
    let soll = summe_aus(&liste, PAKET).ok_or("Prüfsumme fehlt")?;
    // Das Paket liegt bis zur bestandenen Prüfung nur im Speicher
    let paket = holen(&format!("{}/v{v}/{PAKET}", q.dateien), q.nur_https, MAX_PAKET)?;
    if sha256(&paket) != soll {
        return Err("Prüfsumme stimmt nicht".into());
    }
    let programm = auspacken(paket).ok_or("Paket beschädigt")?;
    let (teil, neu) = (ort.datei("neu-teil"), ort.datei("neu"));
    let ergebnis = (|| {
        let speichern = |_| Fehler::from("Speichern nicht möglich");
        schreiben(&teil, &programm).map_err(speichern)?;
        #[cfg(unix)]
        fs::set_permissions(&teil, std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(speichern)?;
        if !selbsttest(&teil, v) {
            ort.sperren(&v.to_string());
            return Err(format!("{v} startet hier nicht").into());
        }
        geduldig(|| fs::rename(&teil, &neu)).map_err(speichern)?;
        ort.aendern(|z| (z.bereit, z.fehlversuche) = (Some((v.to_string(), sha256(&programm))), 0)).map_err(speichern)
    })();
    let _ = fs::remove_file(&teil);
    ergebnis
}

/// Was gerade los ist, für Menü und Fenster
#[derive(Clone, Debug, PartialEq)]
pub enum Lage {
    Ruhe,
    Sucht,
    Aktuell,
    /// Gefunden, aber nicht geladen, weil die Automatik aus ist
    Verfuegbar(Version),
    Laedt(Version),
    /// Geladen, geprüft und bereit zum Einspielen
    Bereit(Version),
    /// Hier darf das Programm sich nicht selbst austauschen
    Hinweis(Version),
    Fehler(String),
}

impl Lage {
    /// Kurzer Text für die Zeile „Jetzt suchen“
    pub fn text(&self) -> String {
        match self {
            Lage::Sucht => "sucht …".into(),
            Lage::Aktuell => format!("{} ist aktuell", eigene_version()),
            Lage::Laedt(v) => format!("lädt {v} …"),
            Lage::Fehler(t) => t.clone(),
            _ => format!("Version {}", eigene_version()),
        }
    }
}

/// Sucht und lädt. Liefert das Ergebnis und ob nur die Verbindung fehlte.
fn arbeiten(ort: &Ort, q: &Quelle, laden: bool, melden: &dyn Fn(Lage)) -> Lage {
    let ergebnis = (|| {
        let bereit = ort.bereit().map(|b| b.0);
        let Some(v) = q.neueste(Version::eigene())? else {
            return Ok(bereit.map_or(Lage::Aktuell, Lage::Bereit));
        };
        if ort.laden().gesperrt.contains(&v.to_string()) {
            return Err(format!("{v} startet hier nicht").into());
        }
        if let Some(b) = bereit.filter(|b| *b >= v) {
            return Ok(Lage::Bereit(b));
        }
        if !ort.tauschbar() {
            return Ok(Lage::Hinweis(v));
        }
        if !laden {
            return Ok(Lage::Verfuegbar(v));
        }
        melden(Lage::Laedt(v));
        herunterladen(ort, q, v).map(|_| Lage::Bereit(v))
    })();
    if !matches!(&ergebnis, Err(Fehler { verbindung: true, .. })) {
        let _ = ort.aendern(|z| z.geprueft = jetzt());
    }
    ergebnis.unwrap_or_else(|f| Lage::Fehler(f.text))
}

// ---------------------------------------------------------------- Einspielen

#[derive(Debug, PartialEq)]
pub enum Ergebnis {
    /// Nichts zu tun oder zurück auf der alten Version
    Weiter,
    /// Eine andere Version läuft jetzt; dieses Programm soll sich beenden
    Beenden,
}

/// Beim Start, solange noch kein Fenster offen ist. `loslassen` gibt die Sperre gegen Doppelstart frei, damit die neue
/// Version sie übernehmen kann.
pub fn beim_start(ort: &Ort, automatisch: bool, loslassen: &mut dyn FnMut()) -> Ergebnis {
    if let Some((v, starts)) = ort.laden().probe {
        let Some(sperre) = ort.sperre("einspielen.sperre") else { return Ergebnis::Weiter };
        if v != eigene_version() {
            // Unterbrochen, bevor getauscht wurde
            let _ = ort.aendern(|z| z.probe = None);
        } else {
            // Getauscht, aber noch nie richtig gelaufen: beim Schließen unter Linux oder durch einen Stromausfall.
            // Den ersten Start überwacht diese Version selbst; ging auch das schief, kommt sofort die alte zurück.
            loslassen();
            if starts == 0 && ort.aendern(|z| z.probe = Some((v.clone(), 1))).is_ok() {
                if beaufsichtigen(ort, &v) == Ergebnis::Beenden {
                    return Ergebnis::Beenden;
                }
            } else if !zurueckholen(ort, &v) {
                return Ergebnis::Weiter;
            }
            drop(sperre);
            return if ort.programm_starten() { Ergebnis::Beenden } else { Ergebnis::Weiter };
        }
    }
    if automatisch { einspielen(ort, loslassen) } else { Ergebnis::Weiter }
}

fn zurueckholen(ort: &Ort, v: &str) -> bool {
    let vorher = ort.datei("vorher");
    let gut = vorher.is_file() && ersetzen(&vorher, &ort.exe, &ort.datei("verworfen")).is_ok();
    ort.sperren(v);
    gut
}

/// Setzt das bereitliegende Update an die Stelle des Programms, ohne es zu starten. Die Sperre gilt bis zum Loslassen.
fn einsetzen(ort: &Ort) -> Option<(String, File)> {
    ort.bereit()?;
    let sperre = ort.sperre("einspielen.sperre")?;
    let _laden = ort.sperre("laden.sperre")?;
    let (v, soll) = ort.bereit()?;
    let (neu, name) = (ort.datei("neu"), v.to_string());
    if !fs::read(&neu).is_ok_and(|b| sha256(&b) == soll) {
        let _ = fs::remove_file(&neu);
        let _ = ort.aendern(|z| (z.bereit, z.geprueft) = (None, 0));
        return None;
    }
    if !selbsttest(&neu, v) {
        ort.sperren(&name);
        return None;
    }
    let vorgemerkt = ort.aendern(|z| z.probe = Some((name.clone(), 0)));
    if vorgemerkt.is_err() || ersetzen(&neu, &ort.exe, &ort.datei("vorher")).is_err() {
        let _ = ort.aendern(|z| (z.probe, z.fehlversuche) = (None, z.fehlversuche + 1));
        if ort.laden().fehlversuche >= 3 {
            ort.sperren(&name);
        }
        return None;
    }
    Some((name, sperre))
}

/// Startet die neue Version und wartet auf ihr Lebenszeichen. Kommt keines, liegt danach wieder die alte da.
fn beaufsichtigen(ort: &Ort, v: &str) -> Ergebnis {
    let gemeldet = || ort.laden().probe.is_none();
    if let Ok(mut kind) = Command::new(&ort.exe).arg(NACH_UPDATE).spawn() {
        let ende = Instant::now() + GEDULD;
        while Instant::now() < ende && !gemeldet() && matches!(kind.try_wait(), Ok(None)) {
            sleep(Duration::from_millis(50));
        }
        if gemeldet() {
            return Ergebnis::Beenden;
        }
        let _ = kind.kill();
        let _ = kind.wait();
        if gemeldet() {
            return Ergebnis::Beenden;
        }
    }
    zurueckholen(ort, v);
    Ergebnis::Weiter
}

/// Spielt ein bereitliegendes Update ein und überwacht den ersten Start der neuen Version.
pub fn einspielen(ort: &Ort, loslassen: &mut dyn FnMut()) -> Ergebnis {
    let Some((v, _sperre)) = einsetzen(ort) else { return Ergebnis::Weiter };
    loslassen();
    beaufsichtigen(ort, &v)
}

/// Linux, beim Schließen des Fensters: nur austauschen. Der nächste Start überwacht sich selbst.
#[cfg(target_os = "linux")]
pub fn beim_schliessen(ort: &Ort) {
    einsetzen(ort);
}

/// Lebenszeichen, sobald das Fenster läuft. Liefert, was einmal angezeigt werden soll.
pub fn lebenszeichen(ort: &Ort) -> Option<String> {
    let z = ort.laden();
    if z.probe.as_ref().is_some_and(|p| p.0 == eigene_version()) {
        if ort.aendern(|z| *z = Zustand { geprueft: z.geprueft, ..Default::default() }).is_err() {
            // Platte voll? Auch „kein Zustand“ heißt: diese Version läuft
            let _ = fs::remove_file(ort.ordner.join("zustand.txt"));
        }
        return Some(format!("Aktualisiert auf Version {}", eigene_version()));
    }
    let v = z.gescheitert?;
    ort.aendern(|z| z.gescheitert = None).ok()?;
    Some(format!("Version {v} ließ sich nicht einspielen. Startpult {} läuft weiter.", eigene_version()))
}

// ---------------------------------------------------------------- Hintergrund

/// Hält die Lage für die Oberfläche und stößt die Suche an. Zwischen den Suchen läuft nichts.
#[derive(Clone)]
pub struct Updater {
    ort: Ort,
    lage: Arc<Mutex<Lage>>,
}

impl Updater {
    pub fn neu(ort: Ort) -> Updater {
        let lage = ort.bereit().map_or(Lage::Ruhe, |b| Lage::Bereit(b.0));
        Updater { ort, lage: Arc::new(Mutex::new(lage)) }
    }

    pub fn lage(&self) -> Lage {
        self.lage.lock().unwrap().clone()
    }

    #[cfg(all(test, target_os = "linux"))]
    pub fn setzen(&self, l: Lage) {
        *self.lage.lock().unwrap() = l;
    }

    /// Ist die letzte Suche einen Tag her? Eine verstellte Uhr zählt als „ja“.
    pub fn faellig(&self) -> bool {
        #[cfg(feature = "testbau")]
        if std::env::var_os("STARTPULT_TESTTAKT").is_some() {
            return true;
        }
        jetzt().checked_sub(self.ort.laden().geprueft).is_none_or(|s| s >= TAG)
    }

    /// Sucht in einem eigenen Faden und ruft bei jeder Änderung `neues` auf. Fehler zeigt nur die Suche von Hand.
    pub fn suchen(&self, von_hand: bool, laden: bool, neues: impl Fn() + Send + 'static) {
        let vorher = {
            let mut l = self.lage.lock().unwrap();
            if matches!(*l, Lage::Sucht | Lage::Laedt(_)) {
                return;
            }
            std::mem::replace(&mut *l, Lage::Sucht)
        };
        neues();
        let u = self.clone();
        let faden = std::thread::Builder::new().name("Updater".into()).spawn(move || {
            let setzen = |l: Lage| {
                *u.lage.lock().unwrap() = l;
                neues();
            };
            let ergebnis = u.ausfuehren(laden, &setzen);
            setzen(match ergebnis {
                Lage::Fehler(t) => match u.ort.bereit() {
                    Some(b) => Lage::Bereit(b.0),
                    None if von_hand => Lage::Fehler(t),
                    None => Lage::Ruhe,
                },
                l => l,
            });
        });
        if faden.is_err() {
            *self.lage.lock().unwrap() = vorher;
        }
    }

    #[cfg(target_os = "linux")]
    fn ausfuehren(&self, laden: bool, melden: &dyn Fn(Lage)) -> Lage {
        arbeiten(&self.ort, &Quelle::github(), laden, melden)
    }

    /// Netz und Verschlüsselung blieben sonst im Speicher des Widgets liegen; der eigene Prozess gibt alles wieder her.
    #[cfg(windows)]
    fn ausfuehren(&self, laden: bool, melden: &dyn Fn(Lage)) -> Lage {
        use std::{io::BufRead, os::windows::process::CommandExt};
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x4000;
        let mut b = Command::new(&self.ort.exe);
        b.arg(HINTERGRUND).arg(if laden { "laden" } else { "suchen" });
        b.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).creation_flags(BELOW_NORMAL_PRIORITY_CLASS);
        let mut letzte = Lage::Fehler("Suche abgebrochen".into());
        let Ok(mut kind) = b.spawn() else { return letzte };
        for zeile in kind.stdout.take().into_iter().flat_map(|s| io::BufReader::new(s).lines()).map_while(Result::ok) {
            if let Some(l) = Lage::von_zeile(&zeile) {
                if matches!(l, Lage::Laedt(_)) {
                    melden(l);
                } else {
                    letzte = l;
                }
            }
        }
        let _ = kind.wait();
        letzte
    }
}

#[cfg(windows)]
impl Lage {
    /// Version für „Jetzt aktualisieren“
    pub fn neue(&self) -> Option<Version> {
        match self {
            Lage::Verfuegbar(v) | Lage::Laedt(v) | Lage::Bereit(v) | Lage::Hinweis(v) => Some(*v),
            _ => None,
        }
    }

    /// Verständigung zwischen Hintergrundprozess und Widget
    fn zeile(&self) -> String {
        match self {
            Lage::Ruhe | Lage::Sucht | Lage::Aktuell => "aktuell ".into(),
            Lage::Verfuegbar(v) => format!("verfuegbar {v}"),
            Lage::Laedt(v) => format!("laedt {v}"),
            Lage::Bereit(v) => format!("bereit {v}"),
            Lage::Hinweis(v) => format!("hinweis {v}"),
            Lage::Fehler(t) => format!("fehler {t}"),
        }
    }

    fn von_zeile(z: &str) -> Option<Lage> {
        let (art, rest) = z.split_once(' ')?;
        Some(match art {
            "aktuell" => Lage::Aktuell,
            "verfuegbar" => Lage::Verfuegbar(Version::lesen(rest)?),
            "laedt" => Lage::Laedt(Version::lesen(rest)?),
            "bereit" => Lage::Bereit(Version::lesen(rest)?),
            "hinweis" => Lage::Hinweis(Version::lesen(rest)?),
            "fehler" => Lage::Fehler(rest.into()),
            _ => return None,
        })
    }
}

/// Aufträge ohne Fenster: Selbsttest und Hintergrundsuche. Liefert den Rückgabewert, wenn es einer war.
pub fn ohne_fenster() -> Option<i32> {
    let sagen = |t: &str| {
        let mut aus = io::stdout();
        let _ = writeln!(aus, "{t}").and_then(|_| aus.flush());
    };
    match std::env::args().nth(1)?.as_str() {
        SELBSTTEST => {
            #[cfg(feature = "testbau")]
            if option_env!("STARTPULT_TESTFEHLER") == Some("selbsttest") {
                return Some(5);
            }
            sagen(&format!("Startpult {}", eigene_version()));
        }
        #[cfg(windows)]
        HINTERGRUND => {
            // Falls doch einmal alles hängt
            std::thread::spawn(|| {
                sleep(Duration::from_secs(1500));
                std::process::exit(1);
            });
            let laden = std::env::args().nth(2).as_deref() == Some("laden");
            sagen(&arbeiten(&Ort::hier(), &Quelle::github(), laden, &|l| sagen(&l.zeile())).zeile());
        }
        _ => return None,
    }
    Some(0)
}

/// Prüfbauten können beim Start absichtlich scheitern
pub fn testfehler() {
    #[cfg(feature = "testbau")]
    match option_env!("STARTPULT_TESTFEHLER") {
        Some("absturz") => std::process::exit(3),
        Some("haenger") => sleep(Duration::from_secs(600)),
        _ => {}
    }
}

#[cfg(test)]
#[path = "update_tests.rs"]
mod tests;
