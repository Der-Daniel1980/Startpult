//! Fälle, die es nur unter Windows gibt: Startpult läuft durch und startet sich selbst neu.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use windows::{
    Win32::{
        Foundation::*,
        System::{SystemInformation::GetTickCount, Threading::*},
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::{BOOL, PWSTR},
};

pub fn anstossen(f: &Fall) -> Child {
    f.starten()
}

pub fn faelle() -> Vec<Pruefung> {
    vec![("normal", normal), ("knopf", knopf), ("menue", menue), ("ziehen", ziehen), ("offen", beim_start)]
}

fn programm(h: HWND) -> String {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let (mut t, mut n) = ([0u16; 1024], 1024);
        let _ = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(t.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        String::from_utf16_lossy(&t[..n as usize])
    }
}

/// Passt die ganze Zeit auf, dass kein Prüfling den Fokus bekommt
pub fn waechter() -> impl FnOnce() -> bool {
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let (fertig, gestohlen) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(Vec::new())));
    let (f, g) = (fertig.clone(), gestohlen.clone());
    let faden = std::thread::spawn(move || {
        let mut zuletzt = HWND::default();
        while !f.load(Relaxed) {
            let h = unsafe { GetForegroundWindow() };
            if h != zuletzt && programm(h).contains("startpult-probe-") {
                let mut t = [0u16; 100];
                let n = unsafe { GetWindowTextW(h, &mut t) };
                g.lock().unwrap().push(String::from_utf16_lossy(&t[..n as usize]));
            }
            zuletzt = h;
            sleep(ms(3));
        }
    });
    move || {
        fertig.store(true, Relaxed);
        let _ = faden.join();
        // Ein geöffnetes Menü darf und soll nach vorn kommen
        let g: Vec<_> = gestohlen.lock().unwrap().iter().filter(|t| *t != "Startpult Menü").cloned().collect();
        println!("{} Fokus     Kein Update hat einem Programm den Fokus genommen {g:?}", if g.is_empty() { "OK    " } else { "FEHLER" });
        g.is_empty()
    }
}

struct Suche<'a> {
    titel: &'a str,
    ordner: String,
    fund: Option<HWND>,
}

unsafe extern "system" fn vergleichen(h: HWND, l: LPARAM) -> BOOL {
    unsafe {
        let s = &mut *(l.0 as *mut Suche);
        let mut t = [0u16; 100];
        let n = GetWindowTextW(h, &mut t);
        if String::from_utf16_lossy(&t[..n as usize]) == s.titel && IsWindowVisible(h).as_bool() && programm(h).to_lowercase().starts_with(&s.ordner) {
            s.fund = Some(h);
        }
        s.fund.is_none().into()
    }
}

impl Fall {
    pub fn fenster(&self, titel: &str) -> Option<HWND> {
        // temp_dir liefert manchmal den kurzen Namen, Windows meldet den langen
        let ordner = fs::canonicalize(&self.ordner).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_lowercase();
        let mut s = Suche { titel, ordner, fund: None };
        let _ = unsafe { EnumWindows(Some(vergleichen), LPARAM(&mut s as *mut Suche as isize)) };
        s.fund
    }

    /// Orte von Widget und Leiste
    fn orte(&self) -> [Option<RECT>; 2] {
        ["Startpult Widget", "Startpult Leiste"].map(|t| {
            let mut r = RECT::default();
            unsafe { GetWindowRect(self.fenster(t)?, &mut r) }.ok()?;
            Some(r)
        })
    }

    fn beide_da(&self) -> bool {
        self.bis(10, |s| s.orte().iter().all(|o| o.is_some()))
    }

    fn menue_auf(&self) -> Option<HWND> {
        pause();
        self.menue_sofort_auf()
    }

    fn menue_sofort_auf(&self) -> Option<HWND> {
        senden(self.fenster("Startpult Widget")?, WM_RBUTTONUP, 3, 3);
        self.bis(5, |s| s.fenster("Startpult Menü").is_some());
        self.fenster("Startpult Menü")
    }

    /// Klick in die `nr`-te Menüzeile von unten
    fn klick(&self, nr: i32) -> bool {
        let Some(h) = self.fenster("Startpult Menü") else { return false };
        let mut r = RECT::default();
        let _ = unsafe { GetClientRect(h, &mut r) };
        let d = unsafe { GetDpiForWindow(h) } as i32;
        let y = r.bottom - (8 + 34 * nr + 17) * d / 96;
        senden(h, WM_LBUTTONDOWN, 60 * d / 96, y);
        senden(h, WM_LBUTTONUP, 60 * d / 96, y);
        true
    }
}

fn senden(h: HWND, m: u32, x: i32, y: i32) {
    let _ = unsafe { PostMessageW(Some(h), m, WPARAM(0), LPARAM((y << 16 | x & 0xffff) as isize)) };
}

/// Ein Menü kann nach vorn kommen: nur öffnen, wenn gerade niemand tippt
fn pause() {
    let ende = Instant::now() + Duration::from_secs(90);
    while Instant::now() < ende {
        let mut i = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        let _ = unsafe { GetLastInputInfo(&mut i) };
        if unsafe { GetTickCount() }.wrapping_sub(i.dwTime) > 4000 {
            return;
        }
        sleep(ms(200));
    }
    println!("       (keine Eingabepause gefunden)");
}

fn normal(b: &Path) -> bool {
    let mut f = Fall::neu(b, "normal", "9.1.0");
    let mut k = f.starten();
    let da = f.beide_da();
    let vorher = f.orte();
    f.pruefe("Widget und Leiste stehen", da);
    // Ohne Zutun: suchen, laden, prüfen, tauschen, neu starten. Dabei die Lücke messen, in der kein Widget zu sehen ist
    let (ende, mut weg, mut luecke) = (Instant::now() + Duration::from_secs(30), None, Duration::ZERO);
    while Instant::now() < ende && !(f.ist("9.1.0") && !f.hat("probe=") && weg.is_none()) {
        match (f.fenster("Startpult Widget").is_some(), weg) {
            (false, None) => weg = Some(Instant::now()),
            (true, Some(s)) => (luecke, weg) = (luecke.max(s.elapsed()), None),
            _ => {}
        }
        sleep(ms(5));
    }
    sleep(ms(1000));
    let da = f.fertig("9.1.0") && k.try_wait().is_ok_and(|s| s.is_some_and(|s| s.success()));
    f.pruefe("Von selbst eingespielt, alte Version beendet, neue hat sich gemeldet", da);
    println!("       {:<11} Widget war {} ms nicht zu sehen", "", luecke.as_millis());
    let da = f.beide_da();
    let nachher = f.orte();
    f.pruefe(&format!("Widget und Leiste am selben Ort {:?}", nachher.map(|o| o.map(|r| (r.left, r.top)))), da && vorher == nachher);
    let sichtbar = f.bis(3, |s| s.fenster("Startpult Hinweis").is_some());
    f.pruefe("Hinweis „Aktualisiert auf Version …“ erscheint", sichtbar);
    let laeuft = f.eine_laeuft();
    let gleich = fs::read(f.update("spnormal-vorher.exe")).ok() == fs::read(b.join("9.0.0.exe")).ok();
    f.pruefe("Genau eine läuft, alte Version aufgehoben", laeuft && gleich);
    let n = f.abrufe.lock().unwrap().len();
    let wieder = f.bis(12, |s| s.abrufe.lock().unwrap().len() > n);
    f.pruefe("Neue Version sucht weiter und lädt nichts erneut", wieder && f.pakete() == 1);
    f.daten_unveraendert();
    f.ende()
}

/// Automatik aus: „Jetzt suchen“ findet, „Jetzt aktualisieren“ lädt und spielt ein
fn knopf(b: &Path) -> bool {
    let mut f = Fall::mit(b, "knopf", "9.1.0", Server::Gut, false);
    let _k = f.starten();
    f.beide_da();
    sleep(ms(3000));
    let still = f.abrufe.lock().unwrap().is_empty();
    f.pruefe("Automatik aus: von selbst wird nichts gesucht", still);
    let hoehe = |f: &Fall| {
        let mut r = RECT::default();
        f.fenster("Startpult Menü").map(|h| unsafe { GetClientRect(h, &mut r) }.map(|_| r.bottom).unwrap_or(0)).unwrap_or(0)
    };
    f.menue_auf();
    let klein = hoehe(&f);
    let gefragt = f.klick(1) && f.bis(10, |s| s.abrufe.lock().unwrap().len() == 1 && hoehe(s) > klein);
    f.pruefe("„Jetzt suchen“: gefunden, Zeile „Jetzt aktualisieren“ erscheint, nichts geladen", gefragt && f.pakete() == 0);
    if f.fenster("Startpult Menü").is_none() {
        // Der Nutzer hat nebenbei geklickt, dann schließt sich das Menü wie gewollt
        f.menue_auf();
    }
    let da = f.klick(1) && f.bis(25, |s| s.fertig("9.1.0")) && f.beide_da();
    f.pruefe("„Jetzt aktualisieren“: geladen, Menü zu, eingespielt, neu gestartet", da);
    f.daten_unveraendert();
    f.ende()
}

/// Erste Suche erst nach vier Sekunden, damit Menü oder Maustaste sicher vorher dran sind
fn spaet_starten(f: &Fall) -> Child {
    let k = f.befehl().env("STARTPULT_TESTTAKT", "4000").spawn().unwrap();
    f.beide_da();
    k
}

/// Solange das Menü offen ist, wird nicht neu gestartet. Kommt zwischendurch ein anderes Programm nach vorn, schließt es
/// sich wie gewollt; dann zählt der Versuch nicht. Durchgefallen ist, wer bei offenem Menü austauscht.
fn menue(b: &Path) -> bool {
    for _ in 0..5 {
        let mut f = Fall::neu(b, "menue", "9.1.0");
        pause();
        let _k = spaet_starten(&f);
        let auf = f.menue_sofort_auf().is_some();
        if auf && f.bis(12, |s| s.fenster("Startpult Menü").is_none()) && f.ist("9.0.0") {
            println!("       menue       Nach vorn kam {}, neuer Versuch", programm(unsafe { GetForegroundWindow() }));
            f.ende();
            continue;
        }
        let bereit = f.hat("bereit=9.1.0") && f.ist("9.0.0");
        f.pruefe("Menü offen: Update liegt bereit, wartet aber", auf && bereit);
        senden(f.fenster("Startpult Menü").unwrap_or_default(), WM_CLOSE, 0, 0);
        let da = f.bis(15, |s| s.fertig("9.1.0")) && f.beide_da();
        f.pruefe("Menü zu: Update wird eingespielt", da);
        return f.ende();
    }
    println!("FEHLER menue       Keine ruhigen zwölf Sekunden gefunden");
    false
}

/// Hält das Fenster die Maus noch fest?
fn haelt_maus(w: HWND) -> bool {
    let mut g = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() };
    unsafe { GetGUIThreadInfo(GetWindowThreadProcessId(w, None), &mut g) }.is_ok() && g.hwndCapture == w
}

/// Solange das Widget gezogen wird, wird nicht neu gestartet. Die Taste ist hier nur nachgemacht: Greift die echte Maus
/// ein, nimmt Windows dem Widget die Maus weg. Damit ist das Ziehen zu Ende, und der Versuch zählt nicht.
fn ziehen(b: &Path) -> bool {
    for _ in 0..5 {
        let mut f = Fall::neu(b, "ziehen", "9.1.0");
        pause();
        let _k = spaet_starten(&f);
        let w = f.fenster("Startpult Widget").unwrap_or_default();
        senden(w, WM_LBUTTONDOWN, 2, 2);
        let fest = f.bis(2, |_| haelt_maus(w));
        if fest && f.bis(12, |_| unsafe { IsWindow(Some(w)) }.as_bool() && !haelt_maus(w)) {
            println!("       ziehen      Windows hat dem Widget die Maus weggenommen, neuer Versuch");
            f.ende();
            continue;
        }
        let gewartet = f.hat("bereit=9.1.0") && f.ist("9.0.0");
        f.pruefe("Maustaste auf dem Widget gedrückt: Update liegt bereit, wartet aber", fest && gewartet);
        senden(w, WM_LBUTTONUP, 2, 2);
        let da = f.bis(15, |s| s.fertig("9.1.0")) && f.beide_da();
        f.pruefe("Losgelassen: Update wird eingespielt", da);
        f.daten_unveraendert();
        return f.ende();
    }
    println!("FEHLER ziehen      Keine ruhigen zwölf Sekunden gefunden");
    false
}

/// Vor dem Einspielen beendet (Rechner aus): Der nächste Start holt es nach
fn beim_start(b: &Path) -> bool {
    let mut f = Fall::neu(b, "offen", "9.1.0");
    f.bereitlegen();
    let _k = f.starten();
    let da = f.bis(20, |s| s.fertig("9.1.0")) && f.beide_da() && f.eine_laeuft();
    f.pruefe("Bereitliegendes Update beim Start eingespielt", da);
    f.daten_unveraendert();
    f.ende()
}
