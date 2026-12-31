//! HTTPS und Prüfsummen für den Updater. Windows bringt beides mit; unter Linux machen es Bibliotheken.
use std::time::{Duration, Instant};

/// Mehr verrät eine Anfrage nicht über den Rechner
fn kennung() -> String {
    format!("Startpult/{}", crate::update::eigene_version())
}

/// Länger als das darf kein Download dauern
const FRIST: Duration = Duration::from_secs(600);

#[derive(Clone, Debug, PartialEq)]
pub struct Fehler {
    /// Kurz genug für eine Menüzeile
    pub text: String,
    /// Nur keine Verbindung: bald noch einmal versuchen statt erst morgen
    pub verbindung: bool,
}

impl From<String> for Fehler {
    fn from(text: String) -> Self {
        Fehler { verbindung: text == WEG || text == ABBRUCH, text }
    }
}

impl From<&str> for Fehler {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

/// Lädt eine Adresse in den Speicher, höchstens `grenze` Bytes. Zertifikate werden immer geprüft.
pub fn holen(adresse: &str, nur_https: bool, grenze: usize) -> Result<Vec<u8>, Fehler> {
    if nur_https && !adresse.starts_with("https://") {
        return Err("Nur HTTPS ist erlaubt".into());
    }
    laden(adresse, nur_https, grenze, Instant::now() + FRIST)
}

const WEG: &str = "GitHub nicht erreichbar";
const ABBRUCH: &str = "Download abgebrochen";
const GROSS: &str = "Datei unerwartet groß";

#[cfg(windows)]
fn laden(adresse: &str, nur_https: bool, grenze: usize, ende: Instant) -> Result<Vec<u8>, Fehler> {
    use windows::{Win32::Networking::WinHttp::*, core::{HSTRING, PCWSTR, w}};

    struct Griff(*mut core::ffi::c_void);
    impl Drop for Griff {
        fn drop(&mut self) {
            let _ = unsafe { WinHttpCloseHandle(self.0) };
        }
    }
    let griff = |g: *mut core::ffi::c_void| if g.is_null() { Err(Fehler::from(WEG)) } else { Ok(Griff(g)) };

    let (art, rest) = adresse.split_once("://").ok_or(WEG)?;
    let (rechner, pfad) = rest.split_once('/').ok_or(WEG)?;
    let (rechner, tor) = match rechner.split_once(':') {
        Some((r, t)) => (r, t.parse().map_err(|_| WEG)?),
        None => (rechner, if art == "https" { 443 } else { 80 }),
    };
    let (rechner, pfad) = (HSTRING::from(rechner), HSTRING::from(format!("/{pfad}")));
    let geheim = if art == "https" { WINHTTP_FLAG_SECURE } else { WINHTTP_OPEN_REQUEST_FLAGS(0) };
    unsafe {
        let sitzung = griff(WinHttpOpen(&HSTRING::from(kennung()), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(sitzung.0, 15_000, 15_000, 30_000, 30_000).map_err(|_| WEG)?;
        let verbindung = griff(WinHttpConnect(sitzung.0, &rechner, tor, 0))?;
        let anfrage = griff(WinHttpOpenRequest(verbindung.0, w!("GET"), &pfad, PCWSTR::null(), PCWSTR::null(), std::ptr::null(), geheim))?;
        // Weiterleitungen (GitHub liefert Dateien von einem anderen Rechner aus) dürfen nie von HTTPS wegführen
        let weiter = if nur_https { WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP } else { WINHTTP_OPTION_REDIRECT_POLICY_ALWAYS };
        for (was, wert) in [(WINHTTP_OPTION_REDIRECT_POLICY, weiter), (WINHTTP_OPTION_MAX_HTTP_AUTOMATIC_REDIRECTS, 5)] {
            WinHttpSetOption(Some(anfrage.0), was, Some(&wert.to_ne_bytes())).map_err(|_| WEG)?;
        }
        WinHttpSendRequest(anfrage.0, None, None, 0, 0, 0).map_err(|_| WEG)?;
        WinHttpReceiveResponse(anfrage.0, std::ptr::null_mut()).map_err(|_| WEG)?;
        let zahl = |was: u32| {
            let (mut z, mut n) = (0u32, 4u32);
            WinHttpQueryHeaders(anfrage.0, was | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some(&mut z as *mut u32 as *mut _), &mut n, std::ptr::null_mut()).is_ok().then_some(z as usize)
        };
        match zahl(WINHTTP_QUERY_STATUS_CODE) {
            Some(200) => {}
            Some(c) => return Err(format!("GitHub meldet Fehler {c}").into()),
            None => return Err(WEG.into()),
        }
        let laenge = zahl(WINHTTP_QUERY_CONTENT_LENGTH);
        if laenge.is_some_and(|l| l > grenze) {
            return Err(GROSS.into());
        }
        let (mut aus, mut puffer) = (Vec::new(), vec![0u8; 1 << 16]);
        loop {
            let mut n = 0;
            WinHttpReadData(anfrage.0, puffer.as_mut_ptr() as *mut _, puffer.len() as u32, &mut n).map_err(|_| ABBRUCH)?;
            if n == 0 {
                return if laenge.is_some_and(|l| l != aus.len()) { Err(ABBRUCH.into()) } else { Ok(aus) };
            }
            aus.extend_from_slice(&puffer[..n as usize]);
            if aus.len() > grenze {
                return Err(GROSS.into());
            }
            if Instant::now() > ende {
                return Err(ABBRUCH.into());
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn laden(adresse: &str, nur_https: bool, grenze: usize, ende: Instant) -> Result<Vec<u8>, Fehler> {
    use ureq::Error::*;
    let netz: ureq::Agent = ureq::Agent::config_builder()
        .https_only(nur_https)
        .user_agent(kennung())
        .max_redirects(5)
        .timeout_connect(Some(Duration::from_secs(15)))
        .timeout_recv_response(Some(Duration::from_secs(30)))
        .timeout_global(Some(ende - Instant::now()))
        .build()
        .into();
    let antwort = netz.get(adresse).call().map_err(|e| match e {
        StatusCode(c) => Fehler::from(format!("GitHub meldet Fehler {c}")),
        _ => WEG.into(),
    })?;
    antwort.into_body().into_with_config().limit(grenze as u64).read_to_vec().map_err(|e| match e {
        BodyExceedsLimit(_) => GROSS.into(),
        _ => ABBRUCH.into(),
    })
}

/// SHA-256 als 64 kleine Hexziffern
pub fn sha256(daten: &[u8]) -> String {
    #[cfg(windows)]
    let h = {
        use windows::Win32::Security::Cryptography::*;
        let mut h = [0u8; 32];
        let r = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, daten, &mut h) };
        assert!(r.is_ok(), "SHA-256 fehlt");
        h
    };
    #[cfg(target_os = "linux")]
    let h = <sha2::Sha256 as sha2::Digest>::digest(daten);
    h.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bekannte_pruefsumme() {
        assert_eq!(sha256(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(sha256(b""), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    }

    /// Braucht Internet: cargo test -- --ignored falsche_zertifikate
    #[test]
    #[ignore]
    fn falsche_zertifikate() {
        assert!(holen("https://api.github.com/zen", true, 1000).is_ok());
        for r in ["wrong.host", "expired", "self-signed", "untrusted-root"] {
            assert_eq!(holen(&format!("https://{r}.badssl.com/"), true, 1 << 20), Err(WEG.into()), "{r}");
        }
        // Echte Weiterleitung auf einen anderen Rechner, wie bei jedem Release
        let t = holen("https://github.com/Der-Daniel1980/Stimmpult/releases/download/v0.3.0/SHA256SUMS", true, 1000).unwrap();
        assert!(String::from_utf8(t).unwrap().contains("Stimmpult-windows-x64.zip"));
    }
}
