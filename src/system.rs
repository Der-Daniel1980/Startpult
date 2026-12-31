//! Windows-Dienste ohne eigene Fenster: Programme starten, Symbole, Verknüpfungen, Autostart.
use crate::update::selbst;
use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};
use windows::{
    Win32::{
        Foundation::*,
        Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
        System::{Com::*, Registry::*, Threading::*},
        UI::{
            Controls::{Dialogs::*, IImageList, ILD_TRANSPARENT},
            Shell::*,
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, Interface, PCWSTR, PWSTR, w},
};

pub fn weit(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn schmal(p: &[u16]) -> String {
    String::from_utf16_lossy(&p[..p.iter().position(|&c| c == 0).unwrap_or(p.len())])
}

fn endung(pfad: &str, e: &str) -> bool {
    Path::new(pfad).extension().is_some_and(|x| x.eq_ignore_ascii_case(e))
}

/// Offene Meldungen und gerade startende Programme. Solange darf Startpult sich nicht neu starten.
static OFFEN: AtomicUsize = AtomicUsize::new(0);

pub fn beschaeftigt() -> bool {
    OFFEN.load(Relaxed) > 0
}

pub fn melden(text: &str) {
    let t = weit(text);
    OFFEN.fetch_add(1, Relaxed);
    unsafe { MessageBoxW(None, PCWSTR(t.as_ptr()), w!("Startpult"), MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST) };
    OFFEN.fetch_sub(1, Relaxed);
}

/// Läuft auf dem Hauptbildschirm gerade etwas im Vollbild (Spiel, Film, Vortrag)?
pub fn vollbild() -> bool {
    unsafe { SHQueryUserNotificationState() }.is_ok_and(|z| matches!(z, QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE))
}

/// Ohne eigene Nachrichtenschleife zeigt Windows sekundenlang den Warte-Mauszeiger, sobald ein Programm startet.
pub fn ohne_sanduhr() {
    unsafe {
        let _ = PostThreadMessageW(GetCurrentThreadId(), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = GetMessageW(&mut MSG::default(), None, 0, 0);
    }
}

/// Symbol einer Datei. Programme liefern es direkt, alles andere (Verknüpfungen, HTML) kennt nur die Windows-Shell.
pub fn symbol(pfad: &str, groesse: i32) -> Option<HICON> {
    let p = weit(pfad);
    unsafe {
        if endung(pfad, "exe") && p.len() <= 260 {
            let mut fest = [0u16; 260];
            fest[..p.len()].copy_from_slice(&p);
            let mut s = [HICON::default()];
            if PrivateExtractIconsW(&fest, 0, groesse, groesse, Some(&mut s), None, 0) == 1 && !s[0].is_invalid() {
                return Some(s[0]);
            }
        }
        let mut info = SHFILEINFOW::default();
        let n = size_of::<SHFILEINFOW>() as u32;
        let da = if Path::new(pfad).exists() { SHGFI_SYSICONINDEX } else { SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES };
        if SHGetFileInfoW(PCWSTR(p.as_ptr()), FILE_ATTRIBUTE_NORMAL, Some(&mut info), n, da) == 0 {
            return None;
        }
        let liste: IImageList = SHGetImageList(SHIL_EXTRALARGE as i32).ok()?;
        liste.GetIcon(info.iIcon, ILD_TRANSPARENT.0).ok()
    }
}

/// Ziel und Zusatzangaben einer Verknüpfung
fn verknuepfung(pfad: &str) -> Option<(String, String)> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        l.cast::<IPersistFile>().ok()?.Load(PCWSTR(weit(pfad).as_ptr()), STGM_READ).ok()?;
        let (mut ziel, mut zusatz) = ([0u16; 1024], [0u16; 1024]);
        l.GetPath(&mut ziel, std::ptr::null_mut(), 0).ok()?;
        let _ = l.GetArguments(&mut zusatz);
        let ziel = schmal(&ziel);
        (!ziel.is_empty()).then(|| (ziel, schmal(&zusatz)))
    }
}

/// Name und Pfad für einen neuen Eintrag. Einfache Verknüpfungen auf ein Programm werden durch das Programm selbst ersetzt.
pub fn eintrag(pfad: &str) -> (String, String) {
    let name = Path::new(pfad).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| pfad.into());
    // „index.html“ sagt nichts, der Ordnername schon
    let ordner = Path::new(pfad).parent().and_then(|o| o.file_name()).map(|s| s.to_string_lossy().into_owned());
    let name = if name.eq_ignore_ascii_case("index") { ordner.unwrap_or(name) } else { name };
    let name = name.strip_suffix(" - Verknüpfung").map(str::to_owned).unwrap_or(name);
    if endung(pfad, "lnk") {
        if let Some((ziel, zusatz)) = verknuepfung(pfad) {
            if zusatz.trim().is_empty() && endung(&ziel, "exe") && Path::new(&ziel).exists() {
                return (name, ziel);
            }
        }
    }
    (name, pfad.into())
}

struct Suche {
    ziel: String,
    fund: HWND,
}

unsafe extern "system" fn pruefen(h: HWND, l: LPARAM) -> BOOL {
    unsafe {
        let s = &mut *(l.0 as *mut Suche);
        let stil = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
        if !IsWindowVisible(h).as_bool() || GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) || stil & WS_EX_TOOLWINDOW.0 != 0 || GetWindowTextLengthW(h) == 0 {
            return true.into();
        }
        let mut pid = 0;
        GetWindowThreadProcessId(h, Some(&mut pid));
        let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return true.into() };
        let (mut puffer, mut n) = ([0u16; 1024], 1024u32);
        let ok = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(puffer.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(p);
        if ok && schmal(&puffer).to_lowercase() == s.ziel {
            s.fund = h;
            return false.into();
        }
        true.into()
    }
}

/// Holt das Fenster nach vorn, wenn das Programm schon offen ist, sonst wird es gestartet.
/// Läuft in einem eigenen Faden: Die Adminabfrage von Windows würde sonst das Widget anhalten.
pub fn starten(name: String, pfad: String) {
    OFFEN.fetch_add(1, Relaxed);
    std::thread::spawn(move || unsafe {
        let com = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let ziel = if endung(&pfad, "lnk") { verknuepfung(&pfad).map(|v| v.0).unwrap_or_default() } else { pfad.clone() };
        let mut s = Suche { ziel: ziel.to_lowercase(), fund: HWND::default() };
        if endung(&ziel, "exe") {
            let _ = EnumWindows(Some(pruefen), LPARAM(&mut s as *mut Suche as isize));
        }
        if !s.fund.is_invalid() {
            if IsIconic(s.fund).as_bool() {
                let _ = ShowWindowAsync(s.fund, SW_RESTORE);
            }
            let _ = SetForegroundWindow(s.fund);
        } else if !Path::new(&pfad).exists() {
            melden(&format!("„{name}“ wurde nicht gefunden:\n{pfad}"));
        } else {
            let datei = weit(&pfad);
            let ordner = weit(&Path::new(&pfad).parent().unwrap_or(Path::new("")).to_string_lossy());
            let mut i = SHELLEXECUTEINFOW {
                cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
                fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
                lpFile: PCWSTR(datei.as_ptr()),
                lpDirectory: PCWSTR(ordner.as_ptr()),
                nShow: SW_SHOWNORMAL.0,
                ..Default::default()
            };
            if let Err(f) = ShellExecuteExW(&mut i) {
                // Wer die Adminabfrage ablehnt, braucht keine Fehlermeldung
                if f.code() != ERROR_CANCELLED.to_hresult() {
                    melden(&format!("„{name}“ ließ sich nicht starten:\n{}", f.message()));
                }
            }
        }
        if com.is_ok() {
            CoUninitialize();
        }
        OFFEN.fetch_sub(1, Relaxed);
    });
}

/// Seite im Browser des Nutzers öffnen
pub fn seite_oeffnen(adresse: PCWSTR) {
    unsafe { ShellExecuteW(None, w!("open"), adresse, None, None, SW_SHOWNORMAL) };
}

/// Auswahlfenster „Programm hinzufügen“
pub fn auswaehlen(besitzer: HWND) -> Option<String> {
    let mut puffer = [0u16; 2048];
    let mut o = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: besitzer,
        lpstrFilter: w!("Programme und Verknüpfungen\0*.exe;*.lnk;*.bat;*.cmd;*.html;*.url\0Alle Dateien\0*.*\0"),
        lpstrFile: PWSTR(puffer.as_mut_ptr()),
        nMaxFile: puffer.len() as u32,
        lpstrTitle: w!("Programm hinzufügen"),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_HIDEREADONLY | OFN_NOCHANGEDIR | OFN_NODEREFERENCELINKS,
        ..Default::default()
    };
    unsafe { GetOpenFileNameW(&mut o) }.as_bool().then(|| schmal(&puffer))
}

pub fn abgelegt(h: HDROP) -> Vec<String> {
    unsafe {
        let n = DragQueryFileW(h, u32::MAX, None);
        let v = (0..n)
            .map(|i| {
                let mut p = vec![0u16; DragQueryFileW(h, i, None) as usize + 1];
                DragQueryFileW(h, i, Some(&mut p));
                schmal(&p)
            })
            .collect();
        DragFinish(h);
        v
    }
}

fn wert_u32(schluessel: PCWSTR, name: PCWSTR) -> Option<u32> {
    let (mut v, mut n) = (0u32, 4u32);
    unsafe { RegGetValueW(HKEY_CURRENT_USER, schluessel, name, RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut _), Some(&mut n)) }.is_ok().then_some(v)
}

pub fn hell() -> bool {
    wert_u32(w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"), w!("AppsUseLightTheme")) != Some(0)
}

const START: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");

fn startbefehl() -> String {
    format!("\"{}\"", selbst().display())
}

pub fn autostart() -> bool {
    let mut p = [0u16; 2048];
    let mut n = size_of_val(&p) as u32;
    let r = unsafe { RegGetValueW(HKEY_CURRENT_USER, START, w!("Startpult"), RRF_RT_REG_SZ, None, Some(p.as_mut_ptr() as *mut _), Some(&mut n)) };
    r.is_ok() && schmal(&p).eq_ignore_ascii_case(&startbefehl())
}

pub fn autostart_setzen(an: bool) -> windows::core::Result<()> {
    unsafe {
        if an {
            let t = weit(&startbefehl());
            RegSetKeyValueW(HKEY_CURRENT_USER, START, w!("Startpult"), REG_SZ.0, Some(t.as_ptr() as *const _), (t.len() * 2) as u32).ok()
        } else {
            RegDeleteKeyValueW(HKEY_CURRENT_USER, START, w!("Startpult")).ok()
        }
    }
}

pub fn datenordner() -> PathBuf {
    match std::env::var_os("STARTPULT_DATEN") {
        Some(d) => d.into(),
        None => selbst().with_file_name("daten"),
    }
}

/// Eigene Programme, die beim ersten Start gleich in der Liste stehen: (Name, Pfad, Widget, Leiste)
pub fn bekannte() -> Vec<(&'static str, String, bool, bool)> {
    let neben = selbst().ancestors().nth(2).unwrap_or(Path::new("")).to_path_buf();
    let installiert = std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Programs")).unwrap_or_default();
    [
        ("Ableton Sync", neben.join(r"Ableton-Sync\AbletonSync.exe"), true, true),
        ("Tonfang", neben.join(r"Tonfang\Tonfang.exe"), true, true),
        ("Netzschalter", neben.join(r"Netzschalter\Netzschalter.exe"), true, false),
        ("Stimmpult", neben.join(r"Stimmpult\Stimmpult.exe"), true, true),
        ("NeoBinz", installiert.join(r"NeoBinz\NeoBinz.exe"), true, false),
        ("Remote Manager", installiert.join(r"RemoteManagerIntegriert\remote-manager-integriert.exe"), true, false),
        ("Flutlicht Manager", neben.join(r"FlutlichtManager\index.html"), false, false),
    ]
    .into_iter()
    .filter(|p| p.1.exists())
    .map(|(n, p, w, l)| (n, p.to_string_lossy().into_owned(), w, l))
    .collect()
}
