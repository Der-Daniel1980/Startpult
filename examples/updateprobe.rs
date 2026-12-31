//! Spielt Updates mit echten Programmen gegen einen lokalen Server durch. Aufruf über tools/updateprobe.sh.
//! Braucht im angegebenen Ordner die Prüfbauten 9.0.0 (alt), 9.1.0 (neu), 9.2.0 (stürzt beim Start ab), 9.3.0 (bleibt
//! hängen) und 9.4.0 (scheitert schon am Selbsttest). Hinter dem Ordner lassen sich einzelne Fälle nennen.
//! Unter Windows erscheinen dabei für etwa eine Minute mehrere Widgets und Hinweise; der Fokus bleibt, wo er ist.
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    thread::sleep,
    time::{Duration, Instant},
};

const WIN: bool = cfg!(windows);
const PAKET: &str = if WIN { "Startpult.exe" } else { "startpult-linux-x64.tar.gz" };

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn einstellungen(automatisch: bool) -> String {
    let programm = if WIN { r"C:\Windows\notepad.exe" } else { "/bin/true" };
    format!("widget=1\nleiste=1\nleiste_vorn=0\naktualisieren={}\nkante=links\nwidget_klar=35\nleiste_klar=65\nwidget_pos=333,222\nleiste_pos=20,611\nprogramm\t1\t1\tPrüfling\t{programm}\n", automatisch as u8)
}

fn endung(n: &str) -> String {
    if WIN { format!("{n}.exe") } else { n.into() }
}

#[cfg(windows)]
fn packen(programm: &[u8]) -> Vec<u8> {
    programm.into()
}

#[cfg(target_os = "linux")]
fn packen(programm: &[u8]) -> Vec<u8> {
    let mut t = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
    let mut h = tar::Header::new_gnu();
    h.set_size(programm.len() as u64);
    h.set_mode(0o755);
    t.append_data(&mut h, "startpult/startpult", programm).unwrap();
    t.into_inner().unwrap().finish().unwrap()
}

#[derive(Clone, Copy, PartialEq)]
enum Server {
    Gut,
    FalscheSumme,
    Abbruch,
}

struct Fall {
    name: String,
    bauten: PathBuf,
    ordner: PathBuf,
    exe: PathBuf,
    server: String,
    abrufe: Arc<Mutex<Vec<String>>>,
    probleme: usize,
    daten: String,
}

impl Fall {
    fn neu(bauten: &Path, name: &str, angebot: &str) -> Fall {
        Fall::mit(bauten, name, angebot, Server::Gut, true)
    }

    fn mit(bauten: &Path, name: &str, angebot: &str, art: Server, automatisch: bool) -> Fall {
        let ordner = std::env::temp_dir().join(format!("startpult-probe-{}-{name}", std::process::id()));
        fs::create_dir_all(ordner.join("daten")).unwrap();
        let daten = einstellungen(automatisch);
        fs::write(ordner.join("daten/startpult.txt"), &daten).unwrap();
        fs::write(ordner.join("daten/notiz.txt"), "meine Notiz").unwrap();
        let exe = ordner.join(endung(&format!("sp{name}")));
        fs::copy(bauten.join(endung("9.0.0")), &exe).unwrap();

        // Fehlt der Bau (etwa für „ältere Version“), genügt irgendein Inhalt
        let paket = packen(&fs::read(bauten.join(endung(angebot))).unwrap_or_default());
        let summe: String = Sha256::digest(if art == Server::FalscheSumme { b"anders" } else { &paket[..] }).iter().map(|b| format!("{b:02x}")).collect();
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = format!("http://{}", l.local_addr().unwrap());
        let abrufe: Arc<Mutex<Vec<String>>> = Default::default();
        let (a, v) = (abrufe.clone(), angebot.to_string());
        std::thread::spawn(move || {
            for mut c in l.incoming().flatten() {
                let mut zeile = String::new();
                let mut r = BufReader::new(c.try_clone().unwrap());
                let _ = r.read_line(&mut zeile);
                let mut rest = String::new();
                while r.read_line(&mut rest).is_ok_and(|n| n > 2) {}
                let pfad = zeile.split(' ').nth(1).unwrap_or("").to_string();
                let b = match pfad.rsplit('/').next().unwrap() {
                    "latest" => format!(r#"{{"tag_name":"v{v}","assets":[{{"name":"{PAKET}"}},{{"name":"SHA256SUMS"}}]}}"#).into_bytes(),
                    "SHA256SUMS" => format!("{summe}  {PAKET}\n").into_bytes(),
                    _ => paket.clone(),
                };
                let n = if art == Server::Abbruch && pfad.ends_with(PAKET) { b.len() / 2 } else { b.len() };
                a.lock().unwrap().push(pfad);
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", b.len()).and_then(|_| c.write_all(&b[..n]));
            }
        });
        Fall { name: name.into(), bauten: bauten.into(), ordner, exe, server, abrufe, probleme: 0, daten }
    }

    fn befehl(&self) -> Command {
        let mut c = Command::new(&self.exe);
        c.env("STARTPULT_DATEN", self.ordner.join("daten")).env("XDG_DATA_HOME", self.ordner.join("share"));
        c.env("STARTPULT_TESTSERVER", &self.server).env("STARTPULT_TESTTAKT", "1000").stdout(Stdio::null()).stderr(Stdio::null());
        c
    }

    fn starten(&self) -> Child {
        self.befehl().spawn().unwrap()
    }

    fn pruefe(&mut self, was: &str, ok: bool) {
        println!("{} {:<11} {was}", if ok { "OK    " } else { "FEHLER" }, self.name);
        if !ok {
            println!("       Zustand: {:?}, Abrufe: {:?}", self.zustand(), self.abrufe.lock().unwrap());
            self.probleme += 1;
        }
    }

    fn bis(&self, sek: u64, f: impl Fn(&Fall) -> bool) -> bool {
        let ende = Instant::now() + Duration::from_secs(sek);
        while Instant::now() < ende {
            if f(self) {
                return true;
            }
            sleep(ms(30));
        }
        f(self)
    }

    fn update(&self, datei: &str) -> PathBuf {
        self.ordner.join("Startpult-Update").join(datei)
    }

    fn zustand(&self) -> String {
        fs::read_to_string(self.update("zustand.txt")).unwrap_or_default()
    }

    fn hat(&self, schluessel: &str) -> bool {
        self.zustand().lines().any(|z| z.starts_with(schluessel))
    }

    fn ist(&self, v: &str) -> bool {
        fs::read(&self.exe).ok() == fs::read(self.bauten.join(endung(v))).ok()
    }

    /// Eingespielt, und die neue Version hat sich gemeldet
    fn fertig(&self, v: &str) -> bool {
        self.ist(v) && !self.hat("probe=") && !self.hat("bereit=")
    }

    /// Ohne die kurzen Hintergrundprozesse unter Windows zählt das nur ungefähr, darum immer mit `bis`
    fn laufende(&self) -> usize {
        let n = self.exe.file_name().unwrap().to_str().unwrap();
        let o = if WIN { Command::new("tasklist").args(["/FI", &format!("IMAGENAME eq {n}"), "/FO", "CSV", "/NH"]).output() } else { Command::new("ps").args(["-C", n, "-o", "stat="]).output() }.unwrap();
        String::from_utf8_lossy(&o.stdout).lines().filter(|z| if WIN { z.contains(n) } else { !z.starts_with('Z') }).count()
    }

    fn eine_laeuft(&self) -> bool {
        self.bis(8, |s| s.laufende() == 1)
    }

    fn abschiessen(&self) {
        let n = self.exe.file_name().unwrap().to_str().unwrap();
        // Mehrmals: Ein Vorgänger kann im selben Augenblick noch die neue Version gestartet haben
        self.bis(15, |s| {
            let _ = if WIN { Command::new("taskkill").args(["/F", "/IM", n]).output() } else { Command::new("pkill").args(["-9", "-x", n]).output() };
            sleep(ms(60));
            s.laufende() == 0
        });
    }

    fn pakete(&self) -> usize {
        self.abrufe.lock().unwrap().iter().filter(|p| p.ends_with(PAKET)).count()
    }

    fn daten_unveraendert(&mut self) {
        let d = self.ordner.join("daten");
        let ok = fs::read_to_string(d.join("startpult.txt")).is_ok_and(|t| t == self.daten) && fs::read_to_string(d.join("notiz.txt")).is_ok_and(|t| t == "meine Notiz");
        self.pruefe("Einstellungen Byte für Byte unverändert", ok);
    }

    fn ende(self) -> bool {
        self.abschiessen();
        for _ in 0..20 {
            if fs::remove_dir_all(&self.ordner).is_ok() {
                break;
            }
            sleep(ms(100));
        }
        self.probleme == 0
    }

    /// Update liegt bereit, Programm ist beendet, noch nichts getauscht
    fn bereitlegen(&mut self) {
        fs::create_dir_all(self.update("")).unwrap();
        let neu = self.update(&endung(&format!("sp{}-neu", self.name)));
        let b = fs::read(self.bauten.join(endung("9.1.0"))).unwrap();
        fs::write(&neu, &b).unwrap();
        ausfuehrbar(&neu);
        let s: String = Sha256::digest(&b).iter().map(|b| format!("{b:02x}")).collect();
        fs::write(self.update("zustand.txt"), format!("geprueft=1\nbereit=9.1.0 {s}\n")).unwrap();
    }
}

fn ausfuehrbar(_p: &Path) {
    #[cfg(unix)]
    fs::set_permissions(_p, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
}

// ---------------------------------------------------------------- Fälle für beide Systeme

/// Neue Version besteht den Selbsttest, startet aber nicht
fn rueckweg(b: &Path, name: &str, v: &str) -> bool {
    let mut f = Fall::neu(b, name, v);
    let _k = anstossen(&f);
    let getauscht = f.bis(25, |s| s.ist(v));
    f.pruefe("Neue Version wurde eingesetzt", getauscht);
    if !WIN {
        // Unter Linux wird beim Schließen nur getauscht; hier öffnet der Nutzer das Fenster wieder
        f.bis(5, |s| s.laufende() == 0);
        f.starten();
    }
    let da = f.bis(40, |s| s.ist("9.0.0") && s.hat(&format!("gesperrt={v}")));
    f.pruefe("Kein Lebenszeichen: alte Version automatisch zurück, neue gesperrt", da);
    let ok = f.bis(10, |s| !s.hat("gescheitert=")) && f.eine_laeuft();
    f.pruefe("Alte Version läuft weiter und zeigt die Meldung einmal", ok);
    let wieder = f.bis(12, |s| s.abrufe.lock().unwrap().iter().filter(|p| p.ends_with("latest")).count() > 1);
    sleep(ms(500));
    f.pruefe("Gesperrte Version wird nicht erneut geladen", wieder && f.pakete() == 1);
    f.daten_unveraendert();
    f.ende()
}

fn selbsttest(b: &Path) -> bool {
    let mut f = Fall::neu(b, "selbst", "9.4.0");
    let _k = f.starten();
    let ok = f.bis(25, |s| s.hat("gesperrt=9.4.0"));
    let laeuft = f.eine_laeuft();
    f.pruefe("Am Selbsttest gescheitert: nie eingesetzt, alte Version läuft", ok && f.ist("9.0.0") && laeuft);
    f.ende()
}

/// Stromausfall direkt nach dem Tausch, und die neue Version ist auch noch kaputt
fn ohne_aufsicht(b: &Path) -> bool {
    let mut f = Fall::neu(b, "allein", "9.0.0");
    let vorbereiten = |f: &Fall, starts: u32| {
        fs::create_dir_all(f.update("")).unwrap();
        fs::copy(b.join(endung("9.0.0")), f.update(&endung("spallein-vorher"))).unwrap();
        assert!(f.bis(10, |s| fs::copy(b.join(endung("9.2.0")), &s.exe).is_ok()));
        fs::write(f.update("zustand.txt"), format!("probe=9.2.0 {starts}\n")).unwrap();
    };
    for (starts, was) in [(0, "Erster Start überwacht sich selbst"), (1, "Zweiter Start ohne Lebenszeichen")] {
        vorbereiten(&f, starts);
        let _ = f.starten().wait();
        let ok = f.bis(15, |s| s.ist("9.0.0") && s.hat("gesperrt=9.2.0") && !s.hat("gescheitert="));
        let laeuft = f.eine_laeuft();
        f.pruefe(&format!("{was}: alte Version zurück und gestartet"), ok && laeuft);
        f.abschiessen();
    }
    f.daten_unveraendert();
    f.ende()
}

/// Mitten im Einspielen hart abschießen, immer wieder zu anderer Zeit
fn abbruch(b: &Path) -> bool {
    let mut f = Fall::neu(b, "abbruch", "9.1.0");
    let (mut alt, mut getauscht, mut schlecht) = (0, 0, 0);
    for i in 0..24 {
        // Windows hält Dateien eines abgeschossenen Programms noch kurz fest
        assert!(f.bis(10, |s| fs::copy(b.join(endung("9.0.0")), &s.exe).is_ok()));
        f.bereitlegen();
        let mut k = f.starten();
        sleep(ms(4 + i * 12));
        let _ = k.kill();
        f.abschiessen();
        let _ = k.wait();
        let o = Command::new(&f.exe).arg("--selbsttest").output();
        match o.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).as_deref() {
            Ok("Startpult 9.0.0") => alt += 1,
            Ok("Startpult 9.1.0") => getauscht += 1,
            _ => schlecht += 1,
        }
    }
    f.pruefe(&format!("24 harte Abbrüche: {alt}× alte, {getauscht}× neue Version, {schlecht}× nicht startfähig"), schlecht == 0 && alt > 0 && getauscht > 0);
    let _k = f.starten();
    let ok = f.bis(30, |s| s.fertig("9.1.0")) && f.eine_laeuft();
    f.pruefe("Danach geht es normal weiter", ok);
    f.daten_unveraendert();
    f.ende()
}

fn mehrfach(b: &Path) -> bool {
    let mut f = Fall::neu(b, "mehrfach", "9.1.0");
    f.bereitlegen();
    let _k: Vec<_> = (0..4).map(|_| f.starten()).collect();
    let ok = f.bis(30, |s| s.fertig("9.1.0"));
    sleep(ms(1500));
    let gut = ok && f.ist("9.1.0") && !f.hat("gesperrt=") && f.hat("fehlversuche=0");
    f.pruefe("Vier gleichzeitige Starts: einmal sauber eingespielt", gut && (!WIN || f.laufende() == 1));
    f.daten_unveraendert();
    f.ende()
}

/// Nichts zu tun oder nicht zu gebrauchen: gesucht wird, geändert nichts
fn bleibt(b: &Path, name: &str, angebot: &str, art: Server, was: &str) -> bool {
    let mut f = Fall::mit(b, name, angebot, art, true);
    let mut k = f.starten();
    let gefragt = f.bis(15, |s| s.abrufe.lock().unwrap().iter().any(|p| art == Server::Gut || p.ends_with(PAKET)));
    sleep(ms(1500));
    let ok = gefragt && f.ist("9.0.0") && !f.hat("bereit=") && !f.hat("gesperrt=") && !f.update(&endung(&format!("sp{name}-neu"))).exists();
    f.pruefe(was, ok && (art != Server::Gut || f.pakete() == 0) && matches!(k.try_wait(), Ok(None)));
    if name == "gleich" {
        f.abschiessen();
        let tot = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        f.server = format!("http://{tot}");
        let mut k = f.starten();
        sleep(ms(4000));
        f.pruefe("Kein Internet: läuft still weiter", matches!(k.try_wait(), Ok(None)));
    }
    f.daten_unveraendert();
    f.ende()
}

/// Ordner nicht beschreibbar: nur Hinweis
fn schreibschutz(b: &Path) -> bool {
    let mut f = Fall::neu(b, "schutz", "9.1.0");
    let o = f.ordner.to_str().unwrap().to_string();
    let rechte = |zu: bool| {
        if WIN {
            let a: &[&str] = if zu { &["/deny", "*S-1-1-0:(WD,AD)"] } else { &["/remove:d", "*S-1-1-0"] };
            Command::new("icacls").arg(&o).args(a).output().unwrap().status.success()
        } else {
            Command::new("chmod").arg(if zu { "555" } else { "755" }).arg(&o).status().unwrap().success()
        }
    };
    let zu = rechte(true) && fs::write(f.ordner.join("x"), "").is_err();
    let mut k = f.starten();
    let gefragt = f.bis(15, |s| !s.abrufe.lock().unwrap().is_empty());
    sleep(ms(2000));
    let ok = gefragt && f.pakete() == 0 && f.ist("9.0.0") && matches!(k.try_wait(), Ok(None));
    f.pruefe("Ordner schreibgeschützt: nur suchen, nichts laden, läuft weiter", zu && ok);
    #[cfg(windows)]
    f.pruefe("Hinweis auf die neue Version ist zu sehen", f.fenster("Startpult Hinweis").is_some());
    f.abschiessen();
    rechte(false);
    f.ende()
}

#[cfg(target_os = "linux")]
#[path = "updateprobe/linux.rs"]
mod system;
#[cfg(windows)]
#[path = "updateprobe/windows.rs"]
mod system;
use system::anstossen;

type Pruefung = (&'static str, fn(&Path) -> bool);

fn main() {
    let b = PathBuf::from(std::env::args().nth(1).expect("Ordner mit den Prüfbauten angeben"));
    let nur: Vec<String> = std::env::args().skip(2).collect();
    let mut faelle: Vec<Pruefung> = system::faelle();
    faelle.extend([
        ("haenger", (|b| rueckweg(b, "haenger", "9.3.0")) as fn(&Path) -> bool),
        ("absturz", |b| rueckweg(b, "absturz", "9.2.0")),
        ("abbruch", abbruch),
        ("allein", ohne_aufsicht),
        ("selbst", selbsttest),
        ("mehrfach", mehrfach),
        ("schutz", schreibschutz),
        ("gleich", |b| bleibt(b, "gleich", "9.0.0", Server::Gut, "Gleiche Version: gefragt, nichts geladen")),
        ("aelter", |b| bleibt(b, "aelter", "8.9.9", Server::Gut, "Ältere Version: gefragt, nichts geladen")),
        ("summe", |b| bleibt(b, "summe", "9.1.0", Server::FalscheSumme, "Falsche Prüfsumme: verworfen, nichts geändert")),
        ("halb", |b| bleibt(b, "halb", "9.1.0", Server::Abbruch, "Abgebrochener Download: nichts geändert, läuft weiter")),
    ]);
    faelle.retain(|f| nur.is_empty() || nur.iter().any(|n| n == f.0));
    let beginn = Instant::now();
    let waechter = system::waechter();
    // Mehrere nebeneinander, aber nicht alle, damit sich die Programme nicht gegenseitig ausbremsen
    let faelle = Arc::new(Mutex::new(faelle.into_iter()));
    let faeden: Vec<_> = (0..5)
        .map(|_| {
            let (f, b) = (faelle.clone(), b.clone());
            std::thread::spawn(move || {
                let mut gut = true;
                loop {
                    let Some((_, fall)) = f.lock().unwrap().next() else { return gut };
                    gut &= fall(&b);
                }
            })
        })
        .collect();
    let mut gut = faeden.into_iter().map(|f| f.join().unwrap_or(false)).fold(true, |a, b| a & b);
    gut &= waechter();
    println!("{} nach {} s", if gut { "ALLES OK" } else { "FEHLER GEFUNDEN" }, beginn.elapsed().as_secs());
    std::process::exit(if gut { 0 } else { 1 });
}
