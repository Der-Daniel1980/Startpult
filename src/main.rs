#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg_attr(not(windows), allow(dead_code))]
mod kern;
mod netz;
mod update;

#[cfg(windows)]
mod fenster;
#[cfg(windows)]
mod system;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
mod menueeintrag;

#[cfg(windows)]
fn main() {
    update::selbst();
    // Mit Angaben startet sich nur Startpult selbst
    if std::env::args().len() > 1 {
        system::ohne_sanduhr();
    }
    match update::ohne_fenster() {
        Some(code) => std::process::exit(code),
        None => fenster::laufen(),
    }
}

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    update::selbst();
    match update::ohne_fenster() {
        Some(code) => std::process::ExitCode::from(code as u8),
        None => linux::laufen(),
    }
}
