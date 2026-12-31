//! Prüft den Updater gegen einen lokalen Server und mit einer falschen Programmdatei.
use super::*;
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;

/// Pfad → (Antwort, davon wirklich gesendete Bytes)
type Seiten = HashMap<String, (Vec<u8>, usize)>;

struct Server {
    q: Quelle,
    anfragen: Arc<Mutex<Vec<String>>>,
}

fn server(seiten: Seiten) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let s = format!("http://{}", l.local_addr().unwrap());
    let anfragen: Arc<Mutex<Vec<String>>> = Default::default();
    let a = anfragen.clone();
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let mut kopf = String::new();
            let mut r = BufReader::new(c.try_clone().unwrap());
            while r.read_line(&mut kopf).is_ok_and(|n| n > 2) {}
            let pfad = kopf.split(' ').nth(1).unwrap_or("").to_string();
            a.lock().unwrap().push(kopf);
            let _ = match seiten.get(&pfad) {
                Some((b, n)) => write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).and_then(|_| c.write_all(&b[..*n])),
                None => write!(c, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
            };
        }
    });
    Server { q: Quelle { api: format!("{s}/latest"), dateien: format!("{s}/download"), nur_https: false }, anfragen }
}

fn voll(b: impl Into<Vec<u8>>) -> (Vec<u8>, usize) {
    let b = b.into();
    let n = b.len();
    (b, n)
}

fn release(tag: &str, zusatz: &str, dateien: &[&str]) -> (Vec<u8>, usize) {
    let d: Vec<String> = dateien.iter().map(|n| format!(r#"{{"name":"{n}"}}"#)).collect();
    voll(format!(r#"{{"tag_name":"{tag}"{zusatz},"assets":[{}]}}"#, d.join(",")))
}

fn neueste(tag: &str, zusatz: &str, dateien: &[&str]) -> Result<Option<Version>, Fehler> {
    let s = server(HashMap::from([("/latest".to_string(), release(tag, zusatz, dateien))]));
    s.q.neueste(Version([1, 9, 0]))
}

#[test]
fn versionen_zaehlen_als_zahlen() {
    let v = |t| Version::lesen(t);
    assert!(v("1.10.0") > v("1.9.9"));
    assert!(v("2.0.0") > v("1.99.99"));
    for t in ["", "v", "1.2", "1.2.3.4", "1.2.3-beta", "1.2.x", "+1.2.3", "1..3", "v1.2.3", "1.2.9999999", " 1.2.3"] {
        assert_eq!(v(t), None, "{t}");
    }
}

#[test]
fn nur_echte_hoehere_versionen() {
    let alles = [PAKET, SUMMEN];
    assert_eq!(neueste("v1.10.0", "", &alles), Ok(Some(Version([1, 10, 0]))));
    assert_eq!(neueste("v1.9.0", "", &alles), Ok(None), "gleiche Version");
    assert_eq!(neueste("v1.8.9", "", &alles), Ok(None), "ältere Version");
    assert_eq!(neueste("2.0.0", "", &alles), Ok(None), "Tag ohne v");
    assert_eq!(neueste("v2.0.0-beta", "", &alles), Ok(None), "Vorabname");
    assert_eq!(neueste("v2.0.0", r#","prerelease":true"#, &alles), Ok(None), "Vorabversion");
    assert_eq!(neueste("v2.0.0", r#","draft":true"#, &alles), Ok(None), "Entwurf");
    assert_eq!(neueste("v2.0.0", "", &[SUMMEN]), Ok(None), "kein Paket für dieses System");
    assert!(!neueste("v2.0.0", "", &[PAKET]).unwrap_err().verbindung, "keine Prüfsummen");
    // Der Beschreibungstext eines Release zählt nicht
    assert_eq!(neueste("v1.9.0", r#","body":"\"tag_name\":\"v9.9.9\" ü\u00fc""#, &alles), Ok(None));
}

#[test]
fn ohne_netz_und_bei_unsinn_nur_ein_fehler() {
    let tot = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let q = Quelle { api: format!("http://{tot}/latest"), dateien: String::new(), nur_https: false };
    assert!(q.neueste(Version([1, 0, 0])).unwrap_err().verbindung, "bald noch einmal versuchen");
    let s = server(HashMap::from([("/latest".to_string(), voll("<html>Wartung</html>"))]));
    assert!(s.q.neueste(Version([1, 0, 0])).is_err());
    assert!(server(HashMap::new()).q.neueste(Version([1, 0, 0])).is_err(), "404");
}

#[test]
fn fertiges_programm_fragt_nur_github_ueber_https() {
    let q = Quelle::github();
    if !cfg!(feature = "testbau") {
        assert_eq!(q.api, "https://api.github.com/repos/Der-Daniel1980/Startpult/releases/latest");
        assert_eq!(q.dateien, "https://github.com/Der-Daniel1980/Startpult/releases/download");
        assert!(q.nur_https);
    }
    // Unverschlüsselt wird abgelehnt, ohne dass eine Anfrage hinausgeht
    let mut s = server(HashMap::from([("/latest".to_string(), release("v2.0.0", "", &[PAKET, SUMMEN]))]));
    s.q.nur_https = true;
    assert!(s.q.neueste(Version([1, 0, 0])).is_err());
    assert!(s.anfragen.lock().unwrap().is_empty());
}

#[test]
fn anfrage_verraet_nur_name_und_version() {
    let s = server(HashMap::from([("/latest".to_string(), release("v1.0.0", "", &[]))]));
    let _ = s.q.neueste(Version([1, 0, 0]));
    let a = s.anfragen.lock().unwrap()[0].to_lowercase();
    assert!(a.contains(&format!("user-agent: startpult/{}", eigene_version())), "{a}");
    for z in a.lines().skip(1).filter(|z| !z.is_empty()) {
        let name = z.split(':').next().unwrap();
        assert!(["host", "user-agent", "accept", "accept-encoding", "connection"].contains(&name), "unerwartet: {z}");
    }
}

#[test]
fn pruefsummenliste() {
    let s = "ab".repeat(32);
    assert_eq!(summe_aus(&format!("{}  andere\n{s}  {PAKET}\r\n", "0".repeat(64)), PAKET), Some(s.clone()));
    assert_eq!(summe_aus(&format!("{} *{PAKET}", s.to_uppercase()), PAKET), Some(s.clone()));
    assert_eq!(summe_aus(&format!("{s}  x{PAKET}"), PAKET), None);
    assert_eq!(summe_aus(&format!("{}  {PAKET}", &s[1..]), PAKET), None);
}

// ---------------------------------------------------------------- mit Dateien

struct Ordner(PathBuf);

impl Drop for Ordner {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Eigener Ordner mit einem Programm und Nutzerdaten daneben
fn umgebung(name: &str) -> (Ordner, Ort) {
    let o = std::env::temp_dir().join(format!("startpult-update-{}-{name}", std::process::id()));
    fs::create_dir_all(o.join("daten")).unwrap();
    fs::write(o.join("daten/startpult.txt"), "meins").unwrap();
    let exe = o.join(if cfg!(windows) { "Startpult.exe" } else { "startpult" });
    fs::write(&exe, "alt").unwrap();
    let ort = Ort::von(exe);
    assert!(ort.tauschbar());
    (Ordner(o), ort)
}

#[cfg(windows)]
fn paket(programm: &[u8]) -> Vec<u8> {
    programm.into()
}

#[cfg(target_os = "linux")]
fn paket(programm: &[u8]) -> Vec<u8> {
    archiv(&[("startpult/startpult", programm)])
}

#[cfg(target_os = "linux")]
fn archiv(namen: &[(&str, &[u8])]) -> Vec<u8> {
    let mut t = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    for (n, b) in namen {
        let mut h = tar::Header::new_gnu();
        h.as_gnu_mut().unwrap().name[..n.len()].copy_from_slice(n.as_bytes());
        h.set_size(b.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        t.append(&h, *b).unwrap();
    }
    t.into_inner().unwrap().finish().unwrap()
}

fn laden_von(ort: &Ort, paket: (Vec<u8>, usize), liste: Option<String>) -> Result<(), Fehler> {
    let mut s = Seiten::new();
    if let Some(l) = liste {
        s.insert(format!("/download/v9.9.9/{SUMMEN}"), voll(l));
    }
    s.insert(format!("/download/v9.9.9/{PAKET}"), paket);
    herunterladen(ort, &server(s).q, Version([9, 9, 9]))
}

fn liste_fuer(b: &[u8]) -> Option<String> {
    Some(format!("{}  {PAKET}\n", sha256(b)))
}

/// Alles wie vorher, nichts bereitgelegt, keine Reste
fn unveraendert(o: &Ordner, ort: &Ort) {
    assert_eq!(fs::read(&ort.exe).unwrap(), b"alt");
    assert_eq!(fs::read(o.0.join("daten/startpult.txt")).unwrap(), b"meins");
    assert_eq!(ort.laden().bereit, None);
    let reste: Vec<_> = fs::read_dir(&ort.ordner).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| !n.ends_with(".sperre") && n != "zustand.txt").collect();
    assert!(reste.is_empty(), "{reste:?}");
    assert_eq!(fs::read_dir(&o.0).unwrap().count(), 3, "Programm, daten, Startpult-Update");
}

#[test]
fn falsche_oder_fehlende_pruefsumme_aendert_nichts() {
    let (o, ort) = umgebung("summe");
    let p = paket(b"neu");
    assert_eq!(laden_von(&ort, voll(p.clone()), liste_fuer(b"etwas anderes")), Err("Prüfsumme stimmt nicht".into()));
    unveraendert(&o, &ort);
    assert_eq!(laden_von(&ort, voll(p.clone()), Some(format!("{}  andere", "0".repeat(64)))), Err("Prüfsumme fehlt".into()));
    unveraendert(&o, &ort);
    assert!(laden_von(&ort, voll(p), None).is_err());
    unveraendert(&o, &ort);
}

#[test]
fn abgebrochener_download_aendert_nichts() {
    let (o, ort) = umgebung("abbruch");
    let p = paket(&(0..400_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect::<Vec<_>>());
    let l = liste_fuer(&p);
    let n = p.len() / 2;
    assert!(laden_von(&ort, (p, n), l).unwrap_err().verbindung);
    unveraendert(&o, &ort);
}

#[test]
fn zu_grosse_datei_wird_abgelehnt() {
    let s = server(HashMap::from([("/x".to_string(), voll(vec![0; 5000]))]));
    let adresse = s.q.api.replace("/latest", "/x");
    assert!(holen(&adresse, false, 4999).is_err());
    assert_eq!(holen(&adresse, false, 5000).unwrap().len(), 5000);
}

#[cfg(target_os = "linux")]
#[test]
fn archiv_schreibt_nie_ausserhalb() {
    let (o, ort) = umgebung("pfade");
    let p = archiv(&[("../../boese.txt", b"x"), ("/tmp/startpult-boese.txt", b"x"), ("startpult/../../boese.txt", b"x")]);
    assert_eq!(laden_von(&ort, voll(p.clone()), liste_fuer(&p)), Err("Paket beschädigt".into()));
    unveraendert(&o, &ort);
    assert!(!o.0.join("boese.txt").exists() && !o.0.parent().unwrap().join("boese.txt").exists());
    assert!(!Path::new("/tmp/startpult-boese.txt").exists());
}

#[test]
fn nicht_startfaehige_datei_wird_gesperrt() {
    let (o, ort) = umgebung("kaputt");
    let p = paket(b"kein Programm");
    assert_eq!(laden_von(&ort, voll(p.clone()), liste_fuer(&p)), Err("9.9.9 startet hier nicht".into()));
    assert_eq!(ort.laden().gesperrt, ["9.9.9"]);
    unveraendert(&o, &ort);
    // Danach wird sie nicht noch einmal geladen
    let s = server(HashMap::from([("/latest".to_string(), release("v9.9.9", "", &[PAKET, SUMMEN]))]));
    assert_eq!(arbeiten(&ort, &s.q, true, &|_| ()), Lage::Fehler("9.9.9 startet hier nicht".into()));
    assert_eq!(s.anfragen.lock().unwrap().len(), 1);
}

#[test]
fn ohne_automatik_nur_melden_und_hoechstens_taeglich_suchen() {
    let (o, ort) = umgebung("taeglich");
    let u = Updater::neu(ort.clone());
    assert!(u.faellig());
    let tot = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
    let q = Quelle { api: format!("http://{tot}/latest"), dateien: String::new(), nur_https: false };
    assert!(matches!(arbeiten(&ort, &q, true, &|_| ()), Lage::Fehler(_)));
    assert!(u.faellig(), "ohne Verbindung zählt die Suche nicht");
    let s = server(HashMap::from([("/latest".to_string(), release("v9.9.9", "", &[PAKET, SUMMEN]))]));
    assert_eq!(arbeiten(&ort, &s.q, false, &|_| ()), Lage::Verfuegbar(Version([9, 9, 9])));
    assert!(!u.faellig());
    ort.aendern(|z| z.geprueft -= TAG).unwrap();
    assert!(u.faellig());
    ort.aendern(|z| z.geprueft += 3 * TAG).unwrap();
    assert!(u.faellig(), "Uhr wurde zurückgestellt");
    unveraendert(&o, &ort);
}

#[test]
fn zustand_hin_und_zurueck() {
    let z = Zustand {
        geprueft: 5,
        bereit: Some(("1.2.3".into(), "ab".into())),
        probe: Some(("1.2.3".into(), 1)),
        gescheitert: Some("1.0.0".into()),
        gesperrt: vec!["1.0.0".into(), "1.1.0".into()],
        fehlversuche: 2,
    };
    assert_eq!(Zustand::lesen(&z.schreiben()), z);
    assert_eq!(Zustand::lesen("Unsinn\nneu=1\ngeprueft=x\n"), Zustand::default());
}

#[test]
fn nur_einer_laedt() {
    let (_o, ort) = umgebung("sperre");
    let s = ort.sperre("laden.sperre").unwrap();
    assert_eq!(laden_von(&ort, voll("x"), None), Err("Lädt schon woanders".into()));
    drop(s);
    assert!(!ort.wird_eingespielt());
    let s = ort.sperre("einspielen.sperre").unwrap();
    assert!(ort.wird_eingespielt());
    drop(s);
    assert!(!ort.wird_eingespielt());
}

#[test]
fn tausch_und_rueckweg() {
    let (_o, ort) = umgebung("tausch");
    let (neu, vorher) = (ort.datei("neu"), ort.datei("vorher"));
    fs::write(&neu, "neu").unwrap();
    fs::write(&vorher, "uralt").unwrap();
    ersetzen(&neu, &ort.exe, &vorher).unwrap();
    assert_eq!((fs::read(&ort.exe).unwrap(), fs::read(&vorher).unwrap()), (b"neu".to_vec(), b"alt".to_vec()));
    assert!(!neu.exists());
    assert!(zurueckholen(&ort, "9.9.9"));
    assert_eq!(fs::read(&ort.exe).unwrap(), b"alt");
    assert_eq!(ort.laden().gesperrt, ["9.9.9"]);
}

#[test]
fn unterbrochene_updates_beim_start() {
    let (_o, ort) = umgebung("start");
    let mut frei = 0;
    let mut start = || beim_start(&ort, true, &mut || frei += 1);
    // Vor dem Tausch unterbrochen: die Vormerkung verschwindet einfach
    ort.aendern(|z| z.probe = Some(("9.9.9".into(), 0))).unwrap();
    assert_eq!(start(), Ergebnis::Weiter);
    assert_eq!(ort.laden().probe, None);
    // Bereitgelegte Datei inzwischen verändert: verwerfen, nichts tauschen
    fs::write(ort.datei("neu"), "verfälscht").unwrap();
    ort.aendern(|z| z.bereit = Some(("9.9.9".into(), "0".repeat(64)))).unwrap();
    assert_eq!(start(), Ergebnis::Weiter);
    assert!(!ort.datei("neu").exists() && ort.laden().bereit.is_none());
    // Ältere Version bereitgelegt: nie zurückstufen
    fs::write(ort.datei("neu"), "alt").unwrap();
    ort.aendern(|z| z.bereit = Some(("0.0.1".into(), sha256(b"alt")))).unwrap();
    assert_eq!(start(), Ergebnis::Weiter);
    assert_eq!(fs::read(&ort.exe).unwrap(), b"alt");
    assert_eq!(Updater::neu(ort.clone()).lage(), Lage::Ruhe);
    assert_eq!(frei, 0);
}

#[test]
fn meldung_nur_einmal() {
    let (_o, ort) = umgebung("meldung");
    ort.aendern(|z| (z.geprueft, z.probe) = (7, Some((eigene_version().into(), 1)))).unwrap();
    assert_eq!(lebenszeichen(&ort), Some(format!("Aktualisiert auf Version {}", eigene_version())));
    assert_eq!((lebenszeichen(&ort), ort.laden()), (None, Zustand { geprueft: 7, ..Default::default() }));
    ort.sperren("9.9.9");
    assert!(lebenszeichen(&ort).unwrap().starts_with("Version 9.9.9 ließ sich nicht einspielen"));
    assert_eq!((lebenszeichen(&ort), ort.laden().gesperrt), (None, vec!["9.9.9".to_string()]));
}

#[cfg(windows)]
#[test]
fn hintergrund_und_widget_verstehen_sich() {
    let v = Version([1, 20, 3]);
    for l in [Lage::Aktuell, Lage::Verfuegbar(v), Lage::Laedt(v), Lage::Bereit(v), Lage::Hinweis(v), Lage::Fehler("GitHub meldet Fehler 404".into())] {
        assert_eq!(Lage::von_zeile(&l.zeile()), Some(l));
    }
    assert_eq!((Lage::von_zeile("bereit 1.2"), Lage::von_zeile("")), (None, None));
}
