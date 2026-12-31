//! Widget, Schnellstartleiste und Menü. Widget und Leiste mischen ihren Hintergrund selbst mit dem Desktop. Alles wird nur
//! bei Ereignissen gezeichnet. Der einzige dauernde Zeitgeber sieht stündlich nach, ob die tägliche Update-Suche dran ist.
//!
//! Widget und Leiste gehören (als „owned window“) dem Desktopfenster des Explorers. Dadurch liegen sie hinter allen
//! Programmen, bleiben aber bei „Desktop anzeigen“ sichtbar. Startet der Explorer neu, verschwinden sie mit ihm und
//! werden bei der Meldung „TaskbarCreated“ neu angelegt.
use crate::{
    kern::*,
    system,
    update::{self, Ergebnis, Ort, Updater},
};
use std::{cell::RefCell, collections::HashMap, fs, path::PathBuf};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{Com::*, LibraryLoader::GetModuleHandleW, SystemInformation::GetTickCount, Threading::CreateMutexW},
        UI::{Controls::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
    core::{HSTRING, PCWSTR, PWSTR, w},
};

const FLAECHE: PCWSTR = w!("StartpultFlaeche");
const MENUE: PCWSTR = w!("StartpultMenue");
const HINWEIS: PCWSTR = w!("StartpultHinweis");
const M_MENUE: u32 = WM_APP + 1;
const M_ANORDNEN: u32 = WM_APP + 2;
const M_VOLLBILD: u32 = WM_APP + 3;
const M_UPDATE: u32 = WM_APP + 4;
const M_LEBT: u32 = WM_APP + 5;

/// Zeitgeber der Steuerung: stündlicher Blick auf die Uhr, und „gleich noch einmal“, solange ein Update warten muss
const T_SUCHE: usize = 1;
const T_WARTET: usize = 2;
/// Nach dem Start erst Windows und das Netz in Ruhe hochfahren lassen
fn erste_suche() -> u32 {
    #[cfg(feature = "testbau")]
    if let Some(n) = std::env::var("STARTPULT_TESTTAKT").ok().and_then(|n| n.parse().ok()) {
        return n;
    }
    120_000
}
const STUNDE: u32 = if cfg!(feature = "testbau") { 4000 } else { 3_600_000 };

/// Namen der Einzelinstanz-Sperre und der Fensterklasse. Prüfbauten heißen anders, damit sie dem echten Startpult nicht
/// in die Quere kommen.
fn sperrname() -> HSTRING {
    if cfg!(feature = "testbau") { format!("Local\\{}", steuerung()).into() } else { "Local\\Startpult".into() }
}

fn steuerung() -> HSTRING {
    if cfg!(feature = "testbau") {
        return format!("StartpultPruefung-{}", update::selbst().file_stem().unwrap_or_default().display()).into();
    }
    "StartpultSteuerung".into()
}

#[derive(Clone, Copy)]
struct Farben {
    grund: u32,
    rand: u32,
    text: u32,
    leise: u32,
    hover: u32,
    akzent: u32,
}

const DUNKEL: Farben = Farben { grund: 0x242424, rand: 0x404040, text: 0xf2f2f2, leise: 0xa8a8a8, hover: 0x3a3a3a, akzent: 0x7db4ff };
const HELL: Farben = Farben { grund: 0xf7f7f7, rand: 0xcfcfcf, text: 0x1b1b1b, leise: 0x5f5f5f, hover: 0xe2e2e2, akzent: 0x1a5fb4 };

/// 0xRRGGBB in die Reihenfolge von Windows
fn farbe(c: u32) -> COLORREF {
    COLORREF((c & 0xff) << 16 | c & 0xff00 | c >> 16)
}

struct Druck {
    platz: Option<usize>,
    maus: (i32, i32),
    fenster: (i32, i32),
    zieht: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Punkt {
    Name(usize),
    Widget(usize),
    Leiste(usize),
    Weg(usize),
    /// Nur der Rahmen um die Knöpfe
    Kanten,
    Kante(usize),
    /// Kacheln im Widget, Platz in KACHELN
    Kachel(usize),
    /// Schieberegler: 0 = Widget, 1 = Leiste
    Klar(usize),
    Option(usize),
    Hinzu,
    Suchen,
    Aktualisieren,
    Ende,
}

struct App {
    e: Einstellungen,
    datei: PathBuf,
    farben: Farben,
    symbole: HashMap<(String, i32), Option<HICON>>,
    steuerung: HWND,
    /// [Widget, Leiste]
    flaechen: [HWND; 2],
    hover: [Option<usize>; 2],
    druck: Option<Druck>,
    tipps: HWND,
    vollbild_dienst: bool,
    menue: HWND,
    menue_hover: Option<Punkt>,
    menue_druck: Option<Punkt>,
    menue_ab: usize,
    dialog: bool,
    autostart: bool,
    update: Updater,
    /// „Jetzt aktualisieren“ gedrückt
    sofort: bool,
    /// Nach dem Schließen aller Fenster das Update einspielen
    neustart: bool,
    /// Kleiner Hinweis, der von selbst verschwindet
    hinweis: HWND,
    hinweis_text: String,
    /// Eingabe-Uhr von Windows, als der Hinweis erschien
    hinweis_seit: u32,
    /// Seitdem war niemand am Rechner
    niemand_da: bool,
    /// „Hier geht kein Austausch“ nur einmal je Programmstart melden
    gemeldet: bool,
}

thread_local!(static APP: RefCell<Option<App>> = const { RefCell::new(None) });

/// Zugriff auf den Zustand. In `f` nie etwas aufrufen, das Fenstermeldungen auslöst (Verschieben, Zerstören, Fangen der Maus).
fn app<R>(f: impl FnOnce(&mut App) -> R) -> R {
    APP.with_borrow_mut(|a| f(a.as_mut().expect("Zustand")))
}

fn px(v: i32, dpi: u32) -> i32 {
    v * dpi as i32 / 96
}

fn maus(l: LPARAM) -> (i32, i32) {
    (l.0 as i16 as i32, (l.0 >> 16) as i16 as i32)
}

/// Arbeitsbereich und Auflösung des Bildschirms bei `p` (ohne Angabe: Hauptbildschirm)
fn bildschirm(p: Option<(i32, i32)>) -> (Flaeche, u32) {
    unsafe {
        let (x, y) = p.unwrap_or_default();
        let m = MonitorFromPoint(POINT { x, y }, if p.is_some() { MONITOR_DEFAULTTONEAREST } else { MONITOR_DEFAULTTOPRIMARY });
        let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(m, &mut i);
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        ((i.rcWork.left, i.rcWork.top, i.rcWork.right, i.rcWork.bottom), dx)
    }
}

fn raster(e: &Einstellungen, leiste: bool, dpi: u32) -> Raster {
    if leiste {
        let n = e.sichtbar(true).len().max(1) as i32;
        let (spalten, zeilen) = if matches!(e.kante, Kante::Oben | Kante::Unten) { (n, 1) } else { (1, n) };
        Raster { spalten, zeilen, breite: px(44, dpi), hoehe: px(44, dpi), rand: px(5, dpi) }
    } else {
        let (spalten, zeilen) = e.kacheln_jetzt();
        Raster { spalten, zeilen, breite: px(108, dpi), hoehe: px(84, dpi), rand: px(8, dpi) }
    }
}

/// So viele Kacheln passen auf den Bildschirm, auf dem das Widget liegt
fn kacheln_platz(e: &Einstellungen) -> (i32, i32) {
    let (a, dpi) = bildschirm(e.widget_pos);
    let r = raster(e, false, dpi);
    ((a.2 - a.0 - 2 * r.rand) / r.breite, (a.3 - a.1 - 2 * r.rand) / r.hoehe)
}

fn speichern() {
    if let Err(f) = app(|a| a.e.speichern(&a.datei)) {
        system::melden(&format!("Die Einstellungen ließen sich nicht speichern:\n{f}"));
    }
}

fn neu_zeichnen(h: HWND) {
    if let Some(i) = app(|a| a.flaechen.iter().position(|&f| f == h && !f.is_invalid())) {
        flaeche_zeichnen(h, i == 1);
    } else if !h.is_invalid() {
        let _ = unsafe { InvalidateRect(Some(h), None, false) };
    }
}

// ---------------------------------------------------------------- Zeichnen

struct Blatt {
    dc: HDC,
    dpi: u32,
    f: Farben,
    /// Auf durchsichtigem Grund: Text ohne Farbsäume und mit Schatten, damit er auf jedem Bild lesbar bleibt
    frei: bool,
    schatten: bool,
}

impl Blatt {
    fn px(&self, v: i32) -> i32 {
        px(v, self.dpi)
    }

    fn fuellen(&self, r: RECT, c: u32) {
        unsafe {
            let p = CreateSolidBrush(farbe(c));
            FillRect(self.dc, &r, p);
            let _ = DeleteObject(p.into());
        }
    }

    fn rund(&self, r: RECT, c: u32) {
        unsafe {
            let p = CreateSolidBrush(farbe(c));
            let (ap, ab) = (SelectObject(self.dc, GetStockObject(NULL_PEN)), SelectObject(self.dc, p.into()));
            let e = self.px(10);
            let _ = RoundRect(self.dc, r.left, r.top, r.right + 1, r.bottom + 1, e, e);
            SelectObject(self.dc, ap);
            SelectObject(self.dc, ab);
            let _ = DeleteObject(p.into());
        }
    }

    fn text(&self, t: &str, mut r: RECT, groesse: i32, c: u32, wie: DRAW_TEXT_FORMAT, schrift: PCWSTR) {
        if t.is_empty() {
            // Mit einem leeren Puffer stürzt DrawTextW ab
            return;
        }
        unsafe {
            let s = CreateFontW(-self.px(groesse), 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, if self.frei { ANTIALIASED_QUALITY } else { CLEARTYPE_QUALITY }, 0, schrift);
            let alt = SelectObject(self.dc, s.into());
            SetBkMode(self.dc, TRANSPARENT);
            let mut t: Vec<u16> = t.encode_utf16().collect();
            if self.schatten {
                SetTextColor(self.dc, farbe(0));
                for (x, y) in [(1, 1), (-1, 1), (1, -1), (-1, -1), (0, 2)] {
                    let mut s = RECT { left: r.left + x, top: r.top + y, right: r.right + x, bottom: r.bottom + y };
                    DrawTextW(self.dc, &mut t, &mut s, wie | DT_NOPREFIX);
                }
            }
            SetTextColor(self.dc, farbe(c));
            DrawTextW(self.dc, &mut t, &mut r, wie | DT_NOPREFIX);
            SelectObject(self.dc, alt);
            let _ = DeleteObject(s.into());
        }
    }

    fn zeile(&self, t: &str, r: RECT, c: u32, wie: DRAW_TEXT_FORMAT) {
        self.text(t, r, 13, c, wie | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS, w!("Segoe UI"));
    }

    fn haken(&self, an: bool, r: RECT) {
        let (z, c) = if an { ("\u{E73A}", self.f.akzent) } else { ("\u{E739}", self.f.leise) };
        self.text(z, r, 16, c, DT_SINGLELINE | DT_VCENTER | DT_CENTER, w!("Segoe MDL2 Assets"));
    }

    fn symbol(&self, s: Option<HICON>, name: &str, x: i32, y: i32, g: i32) {
        match s {
            Some(s) => _ = unsafe { DrawIconEx(self.dc, x, y, s, g, g, 0, None, DI_NORMAL) },
            None => {
                let r = RECT { left: x, top: y, right: x + g, bottom: y + g };
                self.rund(r, self.f.rand);
                self.zeile(&name.chars().take(1).collect::<String>(), r, self.f.text, DT_CENTER);
            }
        }
    }
}

/// Zeichnet erst in den Speicher und dann in einem Rutsch aufs Fenster, damit nichts flackert
fn malen(h: HWND, f: impl FnOnce(&Blatt, RECT)) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &mut ps);
        let mut r = RECT::default();
        let _ = GetClientRect(h, &mut r);
        let mem = CreateCompatibleDC(Some(dc));
        let bild = CreateCompatibleBitmap(dc, r.right.max(1), r.bottom.max(1));
        let alt = SelectObject(mem, bild.into());
        let b = Blatt { dc: mem, dpi: GetDpiForWindow(h), f: app(|a| a.farben), frei: false, schatten: false };
        b.fuellen(r, b.f.grund);
        f(&b, r);
        let _ = BitBlt(dc, 0, 0, r.right, r.bottom, Some(mem), 0, 0, SRCCOPY);
        SelectObject(mem, alt);
        let _ = DeleteObject(bild.into());
        let _ = DeleteDC(mem);
        let _ = EndPaint(h, &ps);
    }
}

/// Zeichnet mit durchscheinendem Hintergrund. GDI kennt keine Durchsichtigkeit; darum wird der Inhalt einmal auf Schwarz und
/// einmal auf Weiß gezeichnet: Der Unterschied verrät, wie deckend jeder Bildpunkt ist.
fn malen_klar(h: HWND, klar: u8, f: impl Fn(&Blatt, RECT)) {
    unsafe {
        let mut r = RECT::default();
        let _ = GetClientRect(h, &mut r);
        let (br, ho) = (r.right.max(1), r.bottom.max(1));
        let farben = if klar > 40 { DUNKEL } else { app(|a| a.farben) };
        let dpi = GetDpiForWindow(h);
        let schirm = GetDC(None);
        let mem = CreateCompatibleDC(Some(schirm));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: br, biHeight: -ho, biPlanes: 1, biBitCount: 32, ..Default::default() },
            ..Default::default()
        };
        let mut punkte = std::ptr::null_mut();
        if let Ok(bild) = CreateDIBSection(Some(mem), &info, DIB_RGB_COLORS, &mut punkte, None, 0) {
            let alt = SelectObject(mem, bild.into());
            let b = Blatt { dc: mem, dpi, f: farben, frei: true, schatten: klar > 40 };
            let bild_punkte = std::slice::from_raw_parts_mut(punkte as *mut u32, (br * ho) as usize);
            b.fuellen(r, 0xffffff);
            f(&b, r);
            let _ = GdiFlush();
            let weiss = bild_punkte.to_vec();
            b.fuellen(r, 0);
            f(&b, r);
            let _ = GdiFlush();
            let (radius, linie) = (px(8, dpi) as f32, px(1, dpi) as f32);
            let deckend = 1.0 - klar as f32 / 100.0;
            for (i, p) in bild_punkte.iter_mut().enumerate() {
                let (x, y) = (i as i32 % br, i as i32 / br);
                let kanal = |c: u32, k: u32| (c >> k & 0xff) as f32;
                let a = 255.0 - (kanal(weiss[i], 8) - kanal(*p, 8)).max(0.0);
                let aussen = deckung(x, y, br, ho, radius, 0.0);
                let innen = deckung(x, y, br, ho, radius - linie, linie);
                // Auch ganz durchsichtig bleibt eine Spur stehen, sonst gingen Klicks durch das Fenster hindurch
                let grund = (255.0 * aussen * deckend).max(if aussen > 0.5 { 1.0 } else { 0.0 });
                let rest = 1.0 - a / 255.0;
                let mut neu = ((a + grund * rest).round().min(255.0) as u32) << 24;
                for k in [0, 8, 16] {
                    let flaeche = kanal(farben.grund, k) * innen + kanal(farben.rand, k) * (1.0 - innen);
                    neu |= ((kanal(*p, k) + flaeche * grund / 255.0 * rest).round().min((neu >> 24) as f32) as u32) << k;
                }
                *p = neu;
            }
            let (groesse, null) = (SIZE { cx: br, cy: ho }, POINT::default());
            let mischen = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
            let _ = UpdateLayeredWindow(h, None, None, Some(&groesse), Some(mem), Some(&null), COLORREF(0), Some(&mischen), ULW_ALPHA);
            SelectObject(mem, alt);
            let _ = DeleteObject(bild.into());
        }
        let _ = DeleteDC(mem);
        ReleaseDC(None, schirm);
    }
}

fn symbol(pfad: &str, g: i32) -> Option<HICON> {
    if let Some(s) = app(|a| a.symbole.get(&(pfad.to_owned(), g)).copied()) {
        return s;
    }
    let s = system::symbol(pfad, g);
    app(|a| a.symbole.insert((pfad.to_owned(), g), s));
    s
}

fn symbole_leeren() {
    for s in app(|a| std::mem::take(&mut a.symbole)).into_values().flatten() {
        let _ = unsafe { DestroyIcon(s) };
    }
}

fn fenster_abrunden(h: HWND) {
    let (rund, rand) = (DWMWCP_ROUND, farbe(app(|a| a.farben.rand)));
    unsafe {
        let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &rund as *const _ as *const _, 4);
        let _ = DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, &rand as *const _ as *const _, 4);
    }
}

// ---------------------------------------------------------------- Widget und Leiste

fn aufbauen() {
    let (alt, tipps, an, vorn) = app(|a| {
        a.druck = None;
        a.hover = [None; 2];
        (std::mem::take(&mut a.flaechen), std::mem::take(&mut a.tipps), [a.e.widget_an, a.e.leiste_an], a.e.leiste_vorn)
    });
    unsafe {
        for h in [tipps, alt[0], alt[1]] {
            if !h.is_invalid() && IsWindow(Some(h)).as_bool() {
                let _ = DestroyWindow(h);
            }
        }
        let desktop = FindWindowW(w!("Progman"), None).ok();
        for i in 0..2 {
            if !an[i] {
                continue;
            }
            let oben = i == 1 && vorn;
            let art = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | if oben { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) };
            let titel = if i == 0 { w!("Startpult Widget") } else { w!("Startpult Leiste") };
            // 1 = Widget, 2 = Leiste; +4 = nach hinten legen
            let zeichen = (i + 1 + if oben { 0 } else { 4 }) as *const _;
            let Ok(h) = CreateWindowExW(art, FLAECHE, titel, WS_POPUP, 0, 0, 1, 1, if oben { None } else { desktop }, None, None, Some(zeichen)) else { continue };
            app(|a| a.flaechen[i] = h);
            DragAcceptFiles(h, true);
        }
    }
    vollbild_dienst(an[1] && vorn);
    anordnen();
    unsafe {
        for h in app(|a| a.flaechen) {
            if !h.is_invalid() {
                let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
            }
        }
    }
}

/// Größe und Ort neu bestimmen. Gemerkte Orte bleiben erhalten, auch wenn ihr Bildschirm gerade fehlt.
fn anordnen() {
    let (e, fl, alt) = app(|a| (a.e.clone(), a.flaechen, std::mem::take(&mut a.tipps)));
    unsafe {
        if !alt.is_invalid() {
            let _ = DestroyWindow(alt);
        }
        for (i, h) in fl.into_iter().enumerate() {
            if h.is_invalid() {
                continue;
            }
            let n = e.sichtbar(i == 1).len();
            let pos = if i == 0 { e.widget_pos } else { e.leiste_pos };
            let (a, dpi) = bildschirm(pos);
            let (b, ho) = raster(&e, i == 1, dpi).groesse();
            let (b, ho) = if n == 0 { (px(210, dpi), px(if i == 0 { 56 } else { 44 }, dpi)) } else { (b, ho) };
            let (x, y) = if i == 0 {
                einpassen(pos.unwrap_or((a.2 - b - px(24, dpi), a.1 + px(24, dpi))), (b, ho), a)
            } else {
                leiste_ort(e.kante, pos.unwrap_or(((a.0 + a.2) / 2, (a.1 + a.3) / 2)), (b, ho), a, px(8, dpi))
            };
            let _ = SetWindowPos(h, None, x, y, b, ho, SWP_NOACTIVATE | SWP_NOZORDER);
            neu_zeichnen(h);
        }
        if !fl[1].is_invalid() {
            tipps_anlegen(fl[1], &e);
        }
    }
}

/// Die Leiste zeigt nur Symbole, darum die Namen als Hinweis beim Draufzeigen
fn tipps_anlegen(h: HWND, e: &Einstellungen) {
    unsafe {
        let stil = WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX);
        let Ok(t) = CreateWindowExW(WS_EX_TOPMOST, TOOLTIPS_CLASSW, None, stil, 0, 0, 0, 0, Some(h), None, None, None) else { return };
        if app(|a| a.farben.grund) == DUNKEL.grund {
            let _ = SetWindowTheme(t, w!("DarkMode_Explorer"), None);
        }
        let r = raster(e, true, GetDpiForWindow(h));
        let v = e.sichtbar(true);
        for (i, &p) in v.iter().enumerate() {
            let (x, y) = r.ecke(i);
            let mut name = system::weit(&e.programme[p].name);
            let info = TTTOOLINFOW {
                cbSize: size_of::<TTTOOLINFOW>() as u32,
                uFlags: TTF_SUBCLASS,
                hwnd: h,
                uId: i,
                rect: RECT { left: x, top: y, right: x + r.breite, bottom: y + r.hoehe },
                lpszText: PWSTR(name.as_mut_ptr()),
                ..Default::default()
            };
            SendMessageW(t, TTM_ADDTOOLW, None, Some(LPARAM(&info as *const _ as isize)));
        }
        app(|a| a.tipps = t);
    }
}

/// Windows meldet Vollbildprogramme nur an angemeldete Leisten. Platz auf dem Bildschirm wird dabei nicht belegt.
fn vollbild_dienst(an: bool) {
    let (war, h) = app(|a| (std::mem::replace(&mut a.vollbild_dienst, an), a.steuerung));
    if war != an {
        let mut d = APPBARDATA { cbSize: size_of::<APPBARDATA>() as u32, hWnd: h, uCallbackMessage: M_VOLLBILD, ..Default::default() };
        unsafe { SHAppBarMessage(if an { ABM_NEW } else { ABM_REMOVE }, &mut d) };
    }
}

fn flaeche_zeichnen(h: HWND, leiste: bool) {
    let (e, hover) = app(|a| (a.e.clone(), a.hover[leiste as usize]));
    let v = e.sichtbar(leiste);
    malen_klar(h, e.klar[leiste as usize], |b, ganz| {
        if v.is_empty() {
            b.zeile("Rechtsklick öffnet das Menü", ganz, b.f.leise, DT_CENTER);
            return;
        }
        let r = raster(&e, leiste, b.dpi);
        let g = b.px(if leiste { 28 } else { 40 });
        for (i, &nr) in v.iter().enumerate() {
            let p = &e.programme[nr];
            let (x, y) = r.ecke(i);
            let s = b.px(2);
            if hover == Some(i) {
                b.rund(RECT { left: x + s, top: y + s, right: x + r.breite - s, bottom: y + r.hoehe - s }, b.f.hover);
            }
            let oben = if leiste { (r.hoehe - g) / 2 } else { b.px(10) };
            b.symbol(symbol(&p.pfad, g), &p.name, x + (r.breite - g) / 2, y + oben, g);
            if !leiste {
                let t = RECT { left: x + b.px(5), top: y + b.px(54), right: x + r.breite - b.px(5), bottom: y + r.hoehe - b.px(6) };
                b.text(&p.name, t, 12, b.f.text, DT_SINGLELINE | DT_VCENTER | DT_CENTER | DT_END_ELLIPSIS, w!("Segoe UI"));
            }
        }
    });
}

unsafe extern "system" fn flaeche_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if m == WM_NCCREATE {
            let c = &*(lp.0 as *const CREATESTRUCTW);
            SetWindowLongPtrW(h, GWLP_USERDATA, c.lpCreateParams as isize);
        }
        let zeichen = GetWindowLongPtrW(h, GWLP_USERDATA);
        let leiste = zeichen & 3 == 2;
        let platz = |l: LPARAM| {
            let (x, y) = maus(l);
            let dpi = GetDpiForWindow(h);
            app(|a| raster(&a.e, leiste, dpi).treffer(x, y, a.e.sichtbar(leiste).len()))
        };
        match m {
            WM_WINDOWPOSCHANGING if zeichen & 4 != 0 => {
                let p = &mut *(lp.0 as *mut WINDOWPOS);
                if !p.flags.contains(SWP_NOZORDER) {
                    p.hwndInsertAfter = HWND_BOTTOM;
                }
            }
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_LBUTTONDOWN => {
                let (x, y) = maus(lp);
                let mut p = POINT { x, y };
                let _ = ClientToScreen(h, &mut p);
                let mut r = RECT::default();
                let _ = GetWindowRect(h, &mut r);
                let platz = platz(lp);
                SetCapture(h);
                app(|a| a.druck = Some(Druck { platz, maus: (p.x, p.y), fenster: (r.left, r.top), zieht: false }));
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                let (x, y) = maus(lp);
                let mut p = POINT { x, y };
                let _ = ClientToScreen(h, &mut p);
                let grenze = GetSystemMetrics(SM_CXDRAG).max(px(6, GetDpiForWindow(h)));
                let ziel = app(|a| {
                    let d = a.druck.as_mut()?;
                    let (dx, dy) = (p.x - d.maus.0, p.y - d.maus.1);
                    d.zieht |= dx.abs() > grenze || dy.abs() > grenze;
                    d.zieht.then_some((d.fenster.0 + dx, d.fenster.1 + dy))
                });
                if let Some((x, y)) = ziel {
                    let _ = SetWindowPos(h, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER);
                }
                let neu = if ziel.is_some() { None } else { platz(lp) };
                if app(|a| std::mem::replace(&mut a.hover[leiste as usize], neu)) != neu {
                    neu_zeichnen(h);
                }
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                if app(|a| a.hover[leiste as usize].take()).is_some() {
                    neu_zeichnen(h);
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let druck = app(|a| a.druck.take());
                let _ = ReleaseCapture();
                let Some(d) = druck else { return LRESULT(0) };
                if d.zieht {
                    let mut r = RECT::default();
                    let _ = GetWindowRect(h, &mut r);
                    let mitte = ((r.left + r.right) / 2, (r.top + r.bottom) / 2);
                    let (a, _) = bildschirm(Some(mitte));
                    app(|z| {
                        if leiste {
                            (z.e.leiste_pos, z.e.kante) = (Some(mitte), naechste_kante(mitte, a));
                        } else {
                            z.e.widget_pos = Some(einpassen((r.left, r.top), (r.right - r.left, r.bottom - r.top), a));
                        }
                    });
                    speichern();
                    anordnen();
                } else if d.platz.is_some() && d.platz == platz(lp) {
                    let p = app(|a| a.e.sichtbar(leiste).get(d.platz.unwrap()).map(|&i| a.e.programme[i].clone()));
                    if let Some(p) = p {
                        system::starten(p.name, p.pfad);
                    }
                }
                return LRESULT(0);
            }
            WM_CAPTURECHANGED => {
                if app(|a| a.druck.take()).is_some_and(|d| d.zieht) {
                    anordnen();
                }
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let (x, y) = maus(lp);
                let mut p = POINT { x, y };
                let _ = ClientToScreen(h, &mut p);
                menue_oeffnen((p.x, p.y));
                return LRESULT(0);
            }
            WM_DROPFILES => {
                hinzufuegen(system::abgelegt(HDROP(wp.0 as *mut _)));
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let _ = PostMessageW(Some(app(|a| a.steuerung)), M_ANORDNEN, WPARAM(0), LPARAM(0));
                return LRESULT(0);
            }
            // Alt+F4 oder „Fenster schließen“ von außen beendet nichts
            WM_CLOSE => return LRESULT(0),
            _ => {}
        }
        DefWindowProcW(h, m, wp, lp)
    }
}

fn hinzufuegen(pfade: Vec<String>) {
    if pfade.is_empty() {
        return;
    }
    for p in pfade {
        let (name, pfad) = system::eintrag(&p);
        app(|a| a.e.aufnehmen(&name, &pfad));
    }
    speichern();
    anordnen();
    menue_anordnen(None);
}

// ---------------------------------------------------------------- Menü

const BREITE: i32 = 372;
const ZEILE: i32 = 34;
const KOPF: i32 = 32;
const RAND: i32 = 8;
const TRENNER: i32 = 11;
const OPTIONEN: [&str; 5] = ["Widget anzeigen", "Leiste anzeigen", "Leiste immer im Vordergrund", "Mit Windows starten", "Automatisch aktualisieren"];

/// Vier Knöpfe für den Bildschirmrand
const KNOPF: i32 = 36;
const KNOPF_AB: i32 = BREITE - 20 - 4 * KNOPF;
const KANTEN: [(Kante, &str); 4] = [(Kante::Links, "\u{E72B}"), (Kante::Oben, "\u{E74A}"), (Kante::Unten, "\u{E74B}"), (Kante::Rechts, "\u{E72A}")];
/// Knöpfe für die Kacheln: linker Rand, Wirkung, Zeichen. Zwischen Minus und Plus steht jeweils die Zahl.
const KACHEL: i32 = 28;
const KACHELN: [(i32, Schritt, &str); 5] = [
    (140, Schritt::Drehen, "\u{E8AB}"),
    (176, Schritt::Schmaler, "\u{E738}"),
    (228, Schritt::Breiter, "\u{E710}"),
    (272, Schritt::Flacher, "\u{E738}"),
    (324, Schritt::Hoeher, "\u{E710}"),
];
/// Zeilen im Teil „Ansicht“: Rand, Kacheln, zwei Regler
const ANSICHT: usize = 4;
/// Schieberegler
const REGLER: (i32, i32) = (KNOPF_AB + 4, BREITE - 66);

/// Prozent an der Stelle `x`, in Fünferschritten
fn regler_wert(x: i32) -> u8 {
    let anteil = (x - REGLER.0) as f32 / (REGLER.1 - REGLER.0) as f32;
    ((anteil * 20.0).round() as i32 * 5).clamp(0, 100) as u8
}

/// Lage aller Menüteile in Bildpunkten bei 96 dpi
#[derive(Clone, Copy)]
struct Lage {
    anzahl: usize,
    ab: usize,
    zeilen: usize,
    /// Eine neue Version ist da: Zeile „Jetzt aktualisieren“ zeigen
    neue: bool,
}

impl Lage {
    fn neu(anzahl: usize, ab: usize, platz: i32, neue: bool) -> Lage {
        let fest = 2 * RAND + KOPF + 3 * TRENNER + (OPTIONEN.len() + ANSICHT + 3 + neue as usize) as i32 * ZEILE;
        let zeilen = anzahl.min(((platz - fest) / ZEILE).max(3) as usize);
        Lage { anzahl, ab: ab.min(anzahl - zeilen), zeilen, neue }
    }

    /// Die Zeilen im untersten Teil
    fn unten(&self) -> &'static [Punkt] {
        if self.neue { &[Punkt::Hinzu, Punkt::Suchen, Punkt::Aktualisieren, Punkt::Ende] } else { &[Punkt::Hinzu, Punkt::Suchen, Punkt::Ende] }
    }

    fn optionen(&self) -> i32 {
        RAND + KOPF + self.zeilen as i32 * ZEILE + TRENNER
    }

    fn ansicht(&self) -> i32 {
        self.optionen() + OPTIONEN.len() as i32 * ZEILE + TRENNER
    }

    fn befehle(&self) -> i32 {
        self.ansicht() + ANSICHT as i32 * ZEILE + TRENNER
    }

    fn hoehe(&self) -> i32 {
        self.befehle() + self.unten().len() as i32 * ZEILE + RAND
    }

    fn treffer(&self, x: i32, y: i32) -> Option<Punkt> {
        if !(RAND..BREITE - RAND).contains(&x) {
            return None;
        }
        let in_liste = |oben: i32, n: usize| (y >= oben && y < oben + n as i32 * ZEILE).then(|| ((y - oben) / ZEILE) as usize);
        if let Some(i) = in_liste(RAND + KOPF, self.zeilen) {
            let i = i + self.ab;
            return Some(match x {
                _ if x >= BREITE - 44 => Punkt::Weg(i),
                _ if x >= BREITE - 104 => Punkt::Leiste(i),
                _ if x >= BREITE - 164 => Punkt::Widget(i),
                _ => Punkt::Name(i),
            });
        }
        if let Some(i) = in_liste(self.optionen(), OPTIONEN.len()) {
            return Some(Punkt::Option(i));
        }
        if let Some(i) = in_liste(self.ansicht(), ANSICHT) {
            return Some(match i {
                0 if (KNOPF_AB..KNOPF_AB + 4 * KNOPF).contains(&x) => Punkt::Kante(((x - KNOPF_AB) / KNOPF) as usize),
                1 => KACHELN.iter().position(|k| (k.0..k.0 + KACHEL).contains(&x)).map_or(Punkt::Kanten, Punkt::Kachel),
                0 => Punkt::Kanten,
                _ => Punkt::Klar(i - 2),
            });
        }
        in_liste(self.befehle(), self.unten().len()).map(|i| self.unten()[i])
    }
}

fn lage(h: HWND) -> Lage {
    unsafe {
        let mut r = RECT::default();
        let _ = GetWindowRect(h, &mut r);
        let (a, dpi) = bildschirm(Some((r.left, r.top)));
        app(|z| Lage::neu(z.e.programme.len(), z.menue_ab, (a.3 - a.1) * 96 / dpi as i32 - 20, z.update.lage().neue().is_some()))
    }
}

fn menue_oeffnen(ort: (i32, i32)) {
    unsafe {
        let mut h = app(|a| a.menue);
        if h.is_invalid() {
            app(|a| a.autostart = system::autostart());
            let Ok(neu) = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, MENUE, w!("Startpult Menü"), WS_POPUP, ort.0, ort.1, 1, 1, None, None, None, None) else { return };
            h = neu;
            app(|a| {
                (a.menue, a.menue_hover, a.menue_druck, a.menue_ab) = (h, None, None, 0);
            });
            fenster_abrunden(h);
            DragAcceptFiles(h, true);
        }
        menue_anordnen(Some(ort));
        let _ = ShowWindow(h, SW_SHOW);
        let _ = SetForegroundWindow(h);
    }
}

fn menue_anordnen(ort: Option<(i32, i32)>) {
    let h = app(|a| a.menue);
    if h.is_invalid() {
        return;
    }
    unsafe {
        let ort = ort.unwrap_or_else(|| {
            let mut r = RECT::default();
            let _ = GetWindowRect(h, &mut r);
            (r.left, r.top)
        });
        let (a, dpi) = bildschirm(Some(ort));
        let _ = SetWindowPos(h, None, ort.0, ort.1, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        let g = (px(BREITE, dpi), px(lage(h).hoehe(), dpi));
        let (x, y) = einpassen(ort, g, a);
        let _ = SetWindowPos(h, None, x, y, g.0, g.1, SWP_NOZORDER | SWP_NOACTIVATE);
        neu_zeichnen(h);
    }
}

fn menue_zeichnen(h: HWND) {
    let l = lage(h);
    let (e, hover, autostart, update) = app(|a| (a.e.clone(), a.menue_hover, a.autostart, a.update.lage()));
    let platz = kacheln_platz(&e);
    malen(h, |b, _| {
        let feld = |x0: i32, y: i32, x1: i32, hoehe: i32| RECT { left: b.px(x0), top: b.px(y), right: b.px(x1), bottom: b.px(y + hoehe) };
        let (sw, sl, sx) = (BREITE - 164, BREITE - 104, BREITE - 44);
        b.zeile("Programm", feld(18, RAND, sw, KOPF - 4), b.f.leise, DT_LEFT);
        b.zeile("Widget", feld(sw, RAND, sl, KOPF - 4), b.f.leise, DT_CENTER);
        b.zeile("Leiste", feld(sl, RAND, sx, KOPF - 4), b.f.leise, DT_CENTER);
        for k in 0..l.zeilen {
            let i = k + l.ab;
            let p = &e.programme[i];
            let y = RAND + KOPF + k as i32 * ZEILE;
            let hier = matches!(hover, Some(Punkt::Name(j) | Punkt::Widget(j) | Punkt::Leiste(j) | Punkt::Weg(j)) if j == i);
            if hier {
                b.rund(feld(RAND, y + 1, BREITE - RAND, ZEILE - 2), b.f.hover);
            }
            b.symbol(symbol(&p.pfad, b.px(20)), &p.name, b.px(18), b.px(y + 7), b.px(20));
            b.zeile(&p.name, feld(48, y, sw - 4, ZEILE), b.f.text, DT_LEFT);
            b.haken(p.widget, feld(sw, y, sl, ZEILE));
            b.haken(p.leiste, feld(sl, y, sx, ZEILE));
            if hier {
                let c = if hover == Some(Punkt::Weg(i)) { b.f.text } else { b.f.leise };
                b.text("\u{E711}", feld(sx, y, BREITE - RAND - 4, ZEILE), 10, c, DT_SINGLELINE | DT_VCENTER | DT_CENTER, w!("Segoe MDL2 Assets"));
            }
        }
        if l.zeilen < l.anzahl {
            // Schmaler Balken rechts: es gibt mehr Einträge, als auf den Bildschirm passen
            let ganz = l.zeilen as i32 * ZEILE;
            let (o, n) = (ganz * l.ab as i32 / l.anzahl as i32, ganz * l.zeilen as i32 / l.anzahl as i32);
            b.fuellen(feld(BREITE - 5, RAND + KOPF + o, BREITE - 2, n), b.f.leise);
        }
        for y in [l.optionen(), l.ansicht(), l.befehle()] {
            b.fuellen(RECT { bottom: b.px(y - TRENNER / 2 - 1) + 1, ..feld(RAND, y - TRENNER / 2 - 1, BREITE - RAND, 1) }, b.f.rand);
        }
        for (i, t) in OPTIONEN.iter().enumerate() {
            let y = l.optionen() + i as i32 * ZEILE;
            if hover == Some(Punkt::Option(i)) {
                b.rund(feld(RAND, y + 1, BREITE - RAND, ZEILE - 2), b.f.hover);
            }
            b.haken([e.widget_an, e.leiste_an, e.leiste_vorn, autostart, e.aktualisieren][i], feld(14, y, 42, ZEILE));
            b.zeile(t, feld(48, y, BREITE - RAND, ZEILE), b.f.text, DT_LEFT);
            if i < 2 {
                b.text("mit der Maus verschieben", feld(160, y, BREITE - 16, ZEILE), 12, b.f.leise, DT_SINGLELINE | DT_VCENTER | DT_RIGHT, w!("Segoe UI"));
            }
        }
        let y = l.ansicht();
        b.zeile("Rand für die Leiste", feld(18, y, KNOPF_AB, ZEILE), b.f.text, DT_LEFT);
        for (i, (k, z)) in KANTEN.into_iter().enumerate() {
            let r = feld(KNOPF_AB + i as i32 * KNOPF + 1, y + 2, KNOPF_AB + (i as i32 + 1) * KNOPF - 1, ZEILE - 4);
            if hover == Some(Punkt::Kante(i)) || k == e.kante {
                b.rund(r, b.f.hover);
            }
            b.text(z, r, 12, if k == e.kante { b.f.akzent } else { b.f.leise }, DT_SINGLELINE | DT_VCENTER | DT_CENTER, w!("Segoe MDL2 Assets"));
        }
        let yk = y + ZEILE;
        b.zeile("Kacheln im Widget", feld(18, yk, KACHELN[0].0, ZEILE), b.f.text, DT_LEFT);
        for (i, (x, was, z)) in KACHELN.into_iter().enumerate() {
            let r = feld(x, yk + 2, x + KACHEL, ZEILE - 4);
            let geht = e.kacheln_nach(was, platz).is_some();
            if geht && hover == Some(Punkt::Kachel(i)) {
                b.rund(r, b.f.hover);
            }
            b.text(z, r, 11, if geht { b.f.leise } else { b.f.rand }, DT_SINGLELINE | DT_VCENTER | DT_CENTER, w!("Segoe MDL2 Assets"));
        }
        let (s, z) = e.kacheln_jetzt();
        for (t, x, bis, c) in [(s.to_string(), 204, 228, b.f.text), ("×".into(), 256, 272, b.f.leise), (z.to_string(), 300, 324, b.f.text)] {
            b.zeile(&t, feld(x, yk, bis, ZEILE), c, DT_CENTER);
        }
        for (i, t) in ["Widget durchsichtig", "Leiste durchsichtig"].into_iter().enumerate() {
            let y = y + (i as i32 + 2) * ZEILE;
            b.zeile(t, feld(18, y, REGLER.0 - 8, ZEILE), b.f.text, DT_LEFT);
            let x = REGLER.0 + (REGLER.1 - REGLER.0) * e.klar[i] as i32 / 100;
            b.fuellen(feld(REGLER.0, y + ZEILE / 2 - 1, REGLER.1, 3), b.f.rand);
            b.fuellen(feld(REGLER.0, y + ZEILE / 2 - 1, x, 3), b.f.akzent);
            b.rund(feld(x - 4, y + 9, x + 4, ZEILE - 18), if hover == Some(Punkt::Klar(i)) { b.f.text } else { b.f.akzent });
            b.zeile(&format!("{} %", e.klar[i]), feld(REGLER.1 + 8, y, BREITE - 16, ZEILE), b.f.leise, DT_RIGHT);
        }
        for (i, &p) in l.unten().iter().enumerate() {
            let (z, t, rechts) = match p {
                Punkt::Hinzu => ("\u{E710}", "Programm hinzufügen …", String::new()),
                Punkt::Suchen => ("\u{E72C}", "Jetzt suchen", update.text()),
                Punkt::Aktualisieren => {
                    let t = if matches!(update, update::Lage::Hinweis(_)) { "Neue Version ansehen" } else { "Jetzt aktualisieren" };
                    ("\u{E896}", t, update.neue().map(|v| format!("Version {v}")).unwrap_or_default())
                }
                _ => ("\u{E7E8}", "Startpult beenden", String::new()),
            };
            let y = l.befehle() + i as i32 * ZEILE;
            if hover == Some(p) {
                b.rund(feld(RAND, y + 1, BREITE - RAND, ZEILE - 2), b.f.hover);
            }
            b.text(z, feld(14, y, 42, ZEILE), 14, b.f.leise, DT_SINGLELINE | DT_VCENTER | DT_CENTER, w!("Segoe MDL2 Assets"));
            b.zeile(t, feld(48, y, BREITE - RAND, ZEILE), b.f.text, DT_LEFT);
            b.zeile(&rechts, feld(140, y, BREITE - 16, ZEILE), if p == Punkt::Aktualisieren { b.f.akzent } else { b.f.leise }, DT_RIGHT);
        }
    });
}

fn ausfuehren(h: HWND, p: Punkt) {
    match p {
        Punkt::Name(_) | Punkt::Kanten | Punkt::Klar(_) => {}
        Punkt::Kante(i) => {
            // Mitte des gewählten Rands auf dem Bildschirm, auf dem die Leiste gerade liegt
            let (a, _) = bildschirm(app(|z| z.e.leiste_pos));
            app(|z| (z.e.kante, z.e.leiste_pos) = (KANTEN[i].0, Some(((a.0 + a.2) / 2, (a.1 + a.3) / 2))));
        }
        Punkt::Kachel(i) => {
            let e = app(|a| a.e.clone());
            let Some(neu) = e.kacheln_nach(KACHELN[i].1, kacheln_platz(&e)) else { return };
            app(|a| a.e.kacheln = neu);
        }
        Punkt::Widget(i) => app(|a| a.e.programme[i].widget ^= true),
        Punkt::Leiste(i) => app(|a| a.e.programme[i].leiste ^= true),
        Punkt::Weg(i) => _ = app(|a| a.e.programme.remove(i)),
        Punkt::Option(3) => {
            let an = !app(|a| a.autostart);
            match system::autostart_setzen(an) {
                Ok(()) => app(|a| a.autostart = an),
                Err(f) => {
                    app(|a| a.dialog = true);
                    system::melden(&format!("Der Autostart ließ sich nicht ändern:\n{}", f.message()));
                    app(|a| a.dialog = false);
                }
            }
            return neu_zeichnen(h);
        }
        Punkt::Option(4) => {
            app(|a| a.e.aktualisieren ^= true);
            speichern();
            // Eine schon gefundene Version jetzt auch holen
            if app(|a| a.e.aktualisieren && matches!(a.update.lage(), update::Lage::Verfuegbar(_))) {
                suchen(false);
            }
            einspielen_wenn_frei();
            return neu_zeichnen(h);
        }
        Punkt::Suchen => return suchen(true),
        Punkt::Aktualisieren => {
            match app(|a| a.update.lage()) {
                update::Lage::Hinweis(_) => system::seite_oeffnen(PCWSTR(system::weit(update::SEITE).as_ptr())),
                l => {
                    app(|a| a.sofort = true);
                    if matches!(l, update::Lage::Bereit(_)) { einspielen_wenn_frei() } else { suchen(true) }
                }
            }
            return;
        }
        Punkt::Option(i) => {
            app(|a| match i {
                0 => a.e.widget_an ^= true,
                1 => a.e.leiste_an ^= true,
                _ => a.e.leiste_vorn ^= true,
            });
            speichern();
            aufbauen();
            return neu_zeichnen(h);
        }
        Punkt::Hinzu => {
            app(|a| a.dialog = true);
            let wahl = system::auswaehlen(h);
            app(|a| a.dialog = false);
            return hinzufuegen(wahl.into_iter().collect());
        }
        Punkt::Ende => {
            let _ = unsafe { DestroyWindow(app(|a| a.steuerung)) };
            return;
        }
    }
    speichern();
    anordnen();
    menue_anordnen(None);
}

/// Schieberegler folgt der gedrückten Maus, das Ergebnis ist sofort zu sehen
fn regeln(h: HWND, lp: LPARAM) -> bool {
    let Some(Punkt::Klar(i)) = app(|a| a.menue_druck) else { return false };
    let v = regler_wert(maus(lp).0 * 96 / unsafe { GetDpiForWindow(h) } as i32);
    let (alt, f) = app(|a| (std::mem::replace(&mut a.e.klar[i], v), a.flaechen[i]));
    if alt != v {
        neu_zeichnen(f);
        neu_zeichnen(h);
    }
    true
}

unsafe extern "system" fn menue_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let treffer = |lp: LPARAM| {
            let ((x, y), dpi) = (maus(lp), GetDpiForWindow(h) as i32);
            lage(h).treffer(x * 96 / dpi, y * 96 / dpi)
        };
        match m {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT => {
                menue_zeichnen(h);
                return LRESULT(0);
            }
            WM_ACTIVATE => {
                if wp.0 & 0xffff == WA_INACTIVE as usize && !app(|a| a.dialog) {
                    let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize => {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            WM_LBUTTONDOWN => {
                let p = treffer(lp);
                SetCapture(h);
                app(|a| a.menue_druck = p);
                regeln(h, lp);
                return LRESULT(0);
            }
            WM_MOUSEMOVE => {
                if regeln(h, lp) {
                    return LRESULT(0);
                }
                let neu = treffer(lp);
                // Eintrag am Namen gezogen: Reihenfolge ändern
                let verschoben = app(|a| match (a.menue_druck, neu) {
                    (Some(Punkt::Name(von)), Some(Punkt::Name(nach) | Punkt::Widget(nach) | Punkt::Leiste(nach) | Punkt::Weg(nach))) if von != nach => {
                        let p = a.e.programme.remove(von);
                        a.e.programme.insert(nach, p);
                        a.menue_druck = Some(Punkt::Name(nach));
                        true
                    }
                    _ => false,
                });
                if app(|a| std::mem::replace(&mut a.menue_hover, neu)) != neu || verschoben {
                    neu_zeichnen(h);
                }
                if verschoben {
                    speichern();
                    anordnen();
                }
                let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                return LRESULT(0);
            }
            WM_MOUSELEAVE => {
                app(|a| a.menue_hover = None);
                neu_zeichnen(h);
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let druck = app(|a| a.menue_druck.take());
                let _ = ReleaseCapture();
                if matches!(druck, Some(Punkt::Klar(_))) {
                    speichern();
                    return LRESULT(0);
                }
                if let Some(p) = druck.filter(|_| druck == treffer(lp)) {
                    ausfuehren(h, p);
                }
                return LRESULT(0);
            }
            WM_CAPTURECHANGED => {
                if matches!(app(|a| a.menue_druck.take()), Some(Punkt::Klar(_))) {
                    speichern();
                }
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let l = lage(h);
                let hoch = (wp.0 >> 16) as i16 > 0;
                app(|a| a.menue_ab = if hoch { l.ab.saturating_sub(1) } else { (l.ab + 1).min(l.anzahl - l.zeilen) });
                neu_zeichnen(h);
                return LRESULT(0);
            }
            WM_DROPFILES => {
                hinzufuegen(system::abgelegt(HDROP(wp.0 as *mut _)));
                return LRESULT(0);
            }
            WM_DESTROY => app(|a| a.menue = HWND::default()),
            _ => {}
        }
        DefWindowProcW(h, m, wp, lp)
    }
}

// ---------------------------------------------------------------- Update

/// Sucht im Hintergrund; jede Änderung kommt als M_UPDATE zurück
fn suchen(von_hand: bool) {
    let (u, laden, h) = app(|a| (a.update.clone(), a.e.aktualisieren || a.sofort, a.steuerung.0 as isize));
    u.suchen(von_hand, laden, move || {
        let _ = unsafe { PostMessageW(Some(HWND(h as *mut _)), M_UPDATE, WPARAM(0), LPARAM(0)) };
    });
}

/// Liegt ein geprüftes Update bereit, startet Startpult sich neu, sobald es niemanden stört: kein Menü offen, nichts wird
/// gezogen oder gestartet, die Maus ist nicht gerade auf Widget oder Leiste unterwegs, und kein Vollbild.
fn einspielen_wenn_frei() {
    let ruhig = unsafe { GetTickCount() }.wrapping_sub(letzte_eingabe()) > 30_000;
    let (h, menue, sofort, los, frei) = app(|a| {
        let los = matches!(a.update.lage(), update::Lage::Bereit(_)) && (a.sofort || a.e.aktualisieren);
        (a.steuerung, a.menue, a.sofort, los, a.druck.is_none() && !a.dialog && (a.sofort || ruhig || a.hover == [None; 2]))
    });
    unsafe {
        let _ = KillTimer(Some(h), T_WARTET);
        if !los {
            return;
        }
        if frei && menue.is_invalid() && !system::beschaeftigt() && (sofort || !system::vollbild()) {
            app(|a| a.neustart = true);
            let _ = DestroyWindow(h);
            return;
        }
        if sofort && !menue.is_invalid() {
            let _ = PostMessageW(Some(menue), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        SetTimer(Some(h), T_WARTET, if sofort { 100 } else { 5000 }, None);
    }
}

/// Kleines Fenster unten rechts, das den Fokus nie nimmt und nach einigen Sekunden verschwindet
fn hinweis(text: String) {
    unsafe {
        let alt = app(|a| {
            a.hinweis_text = text;
            (a.hinweis_seit, a.niemand_da) = (letzte_eingabe(), false);
            std::mem::take(&mut a.hinweis)
        });
        if !alt.is_invalid() {
            let _ = DestroyWindow(alt);
        }
        let (a, dpi) = bildschirm(None);
        let (b, ho) = (px(330, dpi), px(62, dpi));
        let art = WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE;
        let Ok(h) = CreateWindowExW(art, HINWEIS, w!("Startpult Hinweis"), WS_POPUP, a.2 - b - px(16, dpi), a.3 - ho - px(16, dpi), b, ho, None, None, None, None) else { return };
        app(|a| a.hinweis = h);
        fenster_abrunden(h);
        SetTimer(Some(h), 1, 8000, None);
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
    }
}

fn letzte_eingabe() -> u32 {
    let mut i = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    let _ = unsafe { GetLastInputInfo(&mut i) };
    i.dwTime
}

unsafe extern "system" fn hinweis_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_ERASEBKGND => return LRESULT(1),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_PAINT => {
                let text = app(|a| a.hinweis_text.clone());
                malen(h, |b, r| {
                    let mut r = RECT { left: r.left + b.px(16), right: r.right - b.px(16), ..r };
                    // Eine Zeile in die Mitte, zwei Zeilen füllen das Fenster
                    r.top = b.px(if text.chars().count() > 42 { 13 } else { 22 });
                    b.text(&text, r, 13, b.f.text, DT_WORDBREAK | DT_LEFT, w!("Segoe UI"));
                });
                return LRESULT(0);
            }
            // War seitdem niemand am Rechner, bleibt der Hinweis stehen, bis jemand zurück ist
            WM_TIMER => {
                let da = letzte_eingabe();
                let fertig = app(|a| if a.hinweis_seit == da { a.niemand_da = true; false } else { !std::mem::take(&mut a.niemand_da) });
                if fertig {
                    let _ = DestroyWindow(h);
                }
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let _ = DestroyWindow(h);
                return LRESULT(0);
            }
            WM_DESTROY => app(|a| a.hinweis = HWND::default()),
            _ => {}
        }
        DefWindowProcW(h, m, wp, lp)
    }
}

// ---------------------------------------------------------------- Steuerung

/// Unsichtbares Fenster: nimmt Meldungen von Windows und vom zweiten Programmstart entgegen
unsafe extern "system" fn steuer_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    thread_local!(static NEUER_EXPLORER: u32 = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
    unsafe {
        match m {
            M_MENUE => {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                menue_oeffnen((p.x, p.y));
            }
            M_ANORDNEN => {
                // Beim Ziehen nicht dazwischenfunken, nach dem Loslassen wird ohnehin neu angeordnet
                if !app(|a| a.druck.as_ref().is_some_and(|d| d.zieht)) {
                    anordnen();
                }
            }
            M_VOLLBILD => {
                let l = app(|a| a.flaechen[1]);
                if wp.0 as u32 == ABN_FULLSCREENAPP && !l.is_invalid() {
                    let _ = ShowWindow(l, if lp.0 != 0 { SW_HIDE } else { SW_SHOWNOACTIVATE });
                }
            }
            M_LEBT => {
                if let Some(t) = update::lebenszeichen(&Ort::hier()) {
                    hinweis(t);
                }
            }
            M_UPDATE => {
                menue_anordnen(None);
                let l = app(|a| a.update.lage());
                if !matches!(l, update::Lage::Sucht | update::Lage::Laedt(_) | update::Lage::Bereit(_)) {
                    app(|a| a.sofort = false);
                }
                if let update::Lage::Hinweis(v) = l {
                    if app(|a| a.e.aktualisieren && !std::mem::replace(&mut a.gemeldet, true)) {
                        hinweis(format!("Startpult {v} ist da. Es lässt sich hier nicht selbst austauschen, bitte von Hand laden."));
                    }
                }
                einspielen_wenn_frei();
            }
            WM_TIMER if wp.0 == T_SUCHE => {
                SetTimer(Some(h), T_SUCHE, STUNDE, None);
                if app(|a| a.e.aktualisieren && a.update.faellig()) {
                    suchen(false);
                }
            }
            WM_TIMER => einspielen_wenn_frei(),
            WM_DISPLAYCHANGE => anordnen(),
            WM_SETTINGCHANGE => {
                let f = if system::hell() { HELL } else { DUNKEL };
                let fl = app(|a| {
                    a.farben = f;
                    [a.flaechen[0], a.flaechen[1], a.menue]
                });
                if !fl[2].is_invalid() {
                    fenster_abrunden(fl[2]);
                    neu_zeichnen(fl[2]);
                }
                anordnen();
            }
            WM_DESTROY => PostQuitMessage(0),
            _ if m == NEUER_EXPLORER.with(|n| *n) => {
                app(|a| a.vollbild_dienst = false);
                aufbauen();
            }
            _ => return DefWindowProcW(h, m, wp, lp),
        }
        LRESULT(0)
    }
}

/// Sperre gegen Doppelstart
struct Einmal(HANDLE);

impl Drop for Einmal {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn sperren(versuche: u32) -> Option<Einmal> {
    (0..versuche).find_map(|i| unsafe {
        if i > 0 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let m = CreateMutexW(None, false, &sperrname());
        let schon_da = GetLastError() == ERROR_ALREADY_EXISTS;
        // Ohne Sperre lieber doppelt laufen als gar nicht
        let m = Einmal(m.unwrap_or_default());
        (!schon_da).then_some(m)
    })
}

pub fn laufen() {
    unsafe {
        // Der überwachte erste Start wartet, bis die alte Version die Sperre freigibt
        let nach_update = std::env::args().any(|a| a == update::NACH_UPDATE);
        let mut einmal = sperren(if nach_update { 100 } else { 1 });
        if einmal.is_none() {
            if let Ok(h) = FindWindowW(&steuerung(), None) {
                let _ = AllowSetForegroundWindow(ASFW_ANY);
                let _ = PostMessageW(Some(h), M_MENUE, WPARAM(0), LPARAM(0));
            }
            return;
        }
        let ort = Ort::hier();
        if !nach_update && ort.wird_eingespielt() {
            // Die neue Version erscheint gleich von selbst
            return;
        }
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let datei = system::datenordner().join("startpult.txt");
        let (e, neu) = match fs::read_to_string(&datei) {
            Ok(t) => (Einstellungen::lesen(&t), false),
            Err(f) if f.kind() == std::io::ErrorKind::NotFound => (Einstellungen::default(), true),
            // Vorhandene, aber unlesbare Liste nicht überschreiben
            Err(f) => return system::melden(&format!("Die Einstellungen ließen sich nicht lesen:\n{}\n{f}", datei.display())),
        };
        if !nach_update {
            if update::beim_start(&ort, e.aktualisieren, &mut || einmal = None) == Ergebnis::Beenden {
                return;
            }
            if einmal.is_none() {
                einmal = sperren(50);
                if einmal.is_none() {
                    return;
                }
            }
        }
        update::testfehler();
        fenster_zeigen(e, datei, neu, &ort);
        let neustart = app(|a| a.neustart);
        if neustart && update::einspielen(&ort, &mut || einmal = None) == Ergebnis::Weiter {
            einmal = None;
            ort.programm_starten();
        }
        drop(einmal);
    }
}

fn fenster_zeigen(mut e: Einstellungen, datei: PathBuf, neu: bool, ort: &Ort) {
    unsafe {
        if neu {
            e.programme = system::bekannte().into_iter().map(|(n, pfad, widget, leiste)| Programm { name: n.into(), pfad, widget, leiste }).collect();
        }
        let modul = GetModuleHandleW(None).unwrap_or_default().into();
        let zeiger = LoadCursorW(None, IDC_ARROW).unwrap_or_default();
        let name = steuerung();
        for (name, proc) in [(PCWSTR(name.as_ptr()), steuer_proc as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT), (FLAECHE, flaeche_proc), (MENUE, menue_proc), (HINWEIS, hinweis_proc)] {
            let stil = if name == MENUE || name == HINWEIS { CS_DROPSHADOW } else { WNDCLASS_STYLES(0) };
            RegisterClassW(&WNDCLASSW { style: stil, lpfnWndProc: Some(proc), hInstance: modul, hCursor: zeiger, lpszClassName: name, ..Default::default() });
        }
        APP.set(Some(App {
            e,
            datei,
            farben: if system::hell() { HELL } else { DUNKEL },
            symbole: HashMap::new(),
            steuerung: HWND::default(),
            flaechen: [HWND::default(); 2],
            hover: [None; 2],
            druck: None,
            tipps: HWND::default(),
            vollbild_dienst: false,
            menue: HWND::default(),
            menue_hover: None,
            menue_druck: None,
            menue_ab: 0,
            dialog: false,
            autostart: false,
            update: Updater::neu(ort.clone()),
            sofort: false,
            neustart: false,
            hinweis: HWND::default(),
            hinweis_text: String::new(),
            hinweis_seit: 0,
            niemand_da: false,
            gemeldet: false,
        }));
        let Ok(h) = CreateWindowExW(WS_EX_TOOLWINDOW, &name, w!("Startpult"), WS_POPUP, 0, 0, 0, 0, None, None, Some(modul), None) else { return };
        app(|a| a.steuerung = h);
        if neu {
            speichern();
        }
        aufbauen();
        // Kommt erst an, wenn die Fenster stehen und Meldungen bearbeitet werden
        let _ = PostMessageW(Some(h), M_LEBT, WPARAM(0), LPARAM(0));
        SetTimer(Some(h), T_SUCHE, erste_suche(), None);

        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        vollbild_dienst(false);
        symbole_leeren();
        // Beim Neustart nach einem Update sollen alte und neue Fenster nicht übereinander liegen
        for h in app(|a| [a.tipps, a.flaechen[0], a.flaechen[1], a.menue, a.hinweis]) {
            if !h.is_invalid() && IsWindow(Some(h)).as_bool() {
                let _ = DestroyWindow(h);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menue_trifft_was_gezeichnet_wird() {
        let l = Lage::neu(6, 0, 1000, false);
        assert_eq!(l.zeilen, 6);
        let y = RAND + KOPF + 2 * ZEILE + 5;
        assert_eq!(l.treffer(60, y), Some(Punkt::Name(2)));
        assert_eq!(l.treffer(BREITE - 130, y), Some(Punkt::Widget(2)));
        assert_eq!(l.treffer(BREITE - 70, y), Some(Punkt::Leiste(2)));
        assert_eq!(l.treffer(BREITE - 20, y), Some(Punkt::Weg(2)));
        assert_eq!(l.treffer(60, l.optionen() + 3 * ZEILE), Some(Punkt::Option(3)));
        assert_eq!(l.treffer(60, l.ansicht()), Some(Punkt::Kanten));
        assert_eq!(l.treffer(KNOPF_AB + 4 * KNOPF - 1, l.ansicht()), Some(Punkt::Kante(3)));
        for (i, k) in KACHELN.iter().enumerate() {
            assert_eq!(l.treffer(k.0, l.ansicht() + ZEILE), Some(Punkt::Kachel(i)));
            assert_eq!(l.treffer(k.0 + KACHEL - 1, l.ansicht() + ZEILE), Some(Punkt::Kachel(i)));
        }
        assert_eq!(l.treffer(210, l.ansicht() + ZEILE), Some(Punkt::Kanten));
        assert_eq!(l.treffer(REGLER.0, l.ansicht() + 2 * ZEILE), Some(Punkt::Klar(0)));
        assert_eq!(l.treffer(REGLER.0, l.ansicht() + 3 * ZEILE), Some(Punkt::Klar(1)));
        assert_eq!((regler_wert(0), regler_wert(REGLER.0 + 1), regler_wert((REGLER.0 + REGLER.1) / 2), regler_wert(999)), (0, 0, 50, 100));
        assert_eq!(l.treffer(60, l.befehle()), Some(Punkt::Hinzu));
        assert_eq!(l.treffer(60, l.hoehe() - RAND - 1), Some(Punkt::Ende));
        assert_eq!(l.treffer(60, l.befehle() + ZEILE), Some(Punkt::Suchen));
        let neu = Lage::neu(6, 0, 1000, true);
        assert_eq!(neu.hoehe(), l.hoehe() + ZEILE);
        assert_eq!(neu.treffer(60, neu.befehle() + 2 * ZEILE), Some(Punkt::Aktualisieren));
        assert_eq!(neu.treffer(60, neu.hoehe() - RAND - 1), Some(Punkt::Ende));
        assert_eq!((l.treffer(60, 10), l.treffer(60, l.optionen() - 3)), (None, None));
    }

    #[test]
    fn lange_liste_rollt() {
        let l = Lage::neu(40, 99, 800, false);
        assert!(l.hoehe() <= 800 && l.zeilen < 40);
        assert_eq!(l.ab + l.zeilen, 40);
        assert_eq!(l.treffer(60, RAND + KOPF), Some(Punkt::Name(l.ab)));
        assert_eq!(Lage::neu(0, 0, 700, true).zeilen, 0);
    }
}
