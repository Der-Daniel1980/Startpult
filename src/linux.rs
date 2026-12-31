//! Fenster mit den Haken. Es läuft nur, solange es offen ist; das Rechtsklick-Menü kommt ohne Startpult aus.
use crate::{
    kern::{Einstellungen, Programm},
    menueeintrag::{self, BEKANNTE},
    update::{self, Ergebnis, Lage, Ort, Updater, selbst},
};
use eframe::egui::{self, *};
use std::{
    env, fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, ExitCode, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc::{Receiver, channel},
    },
};

const GRUND: Color32 = Color32::from_rgb(20, 23, 29);
const KARTE: Color32 = Color32::from_rgb(30, 34, 42);
const FELD: Color32 = Color32::from_rgb(44, 50, 61);
const TEXT: Color32 = Color32::from_rgb(226, 230, 238);
const LEISE: Color32 = Color32::from_rgb(158, 166, 182);
const AKZENT: Color32 = Color32::from_rgb(74, 122, 214);
const FEHLER: Color32 = Color32::from_rgb(255, 128, 118);
const GUT: Color32 = Color32::from_rgb(120, 210, 150);

fn datenordner() -> PathBuf {
    match env::var_os("STARTPULT_DATEN") {
        Some(d) => d.into(),
        None => selbst().with_file_name("daten"),
    }
}

fn startbar(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Sucht ein Programm neben Startpult, an üblichen Orten im Benutzerverzeichnis und im Suchpfad.
/// Archive entpacken sich in einen eigenen Ordner, darum zählt auch `<Ort>/tonfang/tonfang`.
fn suchen(datei: &str) -> Option<PathBuf> {
    let mut orte: Vec<PathBuf> = selbst().ancestors().skip(1).take(2).map(Path::to_path_buf).collect();
    if let Some(h) = env::home_dir() {
        orte.extend(["", "Downloads", "Programme", "Programs", "Applications", "Apps", "apps", "bin", ".local/bin", ".local/share", ".local/opt", "Schreibtisch", "Desktop"].map(|o| h.join(o)));
    }
    orte.push("/opt".into());
    orte.extend(env::var_os("PATH").iter().flat_map(env::split_paths).filter(|p| p.is_absolute()));
    orte.iter().flat_map(|o| [o.join(datei).join(datei), o.join(datei)]).find(|p| startbar(p))
}

pub struct App {
    e: Einstellungen,
    daten: PathBuf,
    meldung: Option<String>,
    wahl: Option<Receiver<Option<PathBuf>>>,
    bilder: Vec<(&'static str, TextureHandle)>,
    ort: Ort,
    update: Updater,
    /// „Aktualisiert auf Version …“
    neuigkeit: Option<String>,
    /// Gezeichnete Bilder seit dem Öffnen, zählt nur die ersten
    bild_nr: u8,
    /// „Jetzt aktualisieren“ gedrückt: nach dem Schließen einspielen und neu starten
    neustart: Arc<AtomicBool>,
    /// Schalter „Automatisch aktualisieren“, nach dem Schließen noch lesbar
    automatisch: Arc<AtomicBool>,
}

impl App {
    fn neu(daten: PathBuf, ort: Ort) -> Result<App, String> {
        let datei = daten.join("startpult.txt");
        let mut e = match fs::read_to_string(&datei) {
            Ok(t) => Einstellungen::lesen(&t),
            Err(f) if f.kind() == std::io::ErrorKind::NotFound => Einstellungen::default(),
            // Vorhandene, aber unlesbare Liste nicht überschreiben
            Err(f) => return Err(format!("Die Einstellungen ließen sich nicht lesen: {} ({f})", datei.display())),
        };
        let erster_start = !datei.exists();
        // Verschobene Programme wiederfinden
        for p in e.programme.iter_mut().filter(|p| !startbar(Path::new(&p.pfad))) {
            if let Some(b) = BEKANNTE.iter().find(|b| menueeintrag::dateiname(&p.pfad) == b.1) {
                if let Some(neu) = suchen(b.1) {
                    p.pfad = neu.to_string_lossy().into_owned();
                }
            }
        }
        let mut app = App {
            automatisch: Arc::new(e.aktualisieren.into()),
            e,
            daten,
            meldung: None,
            wahl: None,
            bilder: vec![],
            update: Updater::neu(ort.clone()),
            ort,
            neuigkeit: None,
            bild_nr: 0,
            neustart: Default::default(),
        };
        if erster_start {
            app.bekannte_suchen();
        }
        app.sichern();
        Ok(app)
    }

    /// Bekannte Programme, die noch nicht in der Liste stehen
    fn fehlende(&self) -> Vec<(&'static str, &'static str)> {
        BEKANNTE.iter().filter(|b| !self.e.programme.iter().any(|p| menueeintrag::dateiname(&p.pfad) == b.1)).map(|b| (b.0, b.1)).collect()
    }

    fn bekannte_suchen(&mut self) {
        for (name, datei) in self.fehlende() {
            if let Some(p) = suchen(datei) {
                self.e.aufnehmen(name, &p.to_string_lossy());
            }
        }
    }

    fn sichern(&mut self) {
        self.meldung = None;
        if let Err(f) = self.e.speichern(&self.daten.join("startpult.txt")) {
            self.meldung = Some(format!("Die Einstellungen ließen sich nicht speichern: {f}"));
        }
        if let Err(f) = menueeintrag::anlegen(&self.e, &self.daten) {
            self.meldung = Some(format!("Das Menü ließ sich nicht anlegen: {f}"));
        }
    }

    fn hinzufuegen(&mut self, p: &Path) {
        if !startbar(p) {
            self.meldung = Some(format!("„{}“ ist kein ausführbares Programm.", p.display()));
            return;
        }
        let pfad = p.to_string_lossy().into_owned();
        let datei = menueeintrag::dateiname(&pfad);
        let name = BEKANNTE.iter().find(|b| b.1 == datei).map_or(datei.clone(), |b| b.0.into());
        self.e.aufnehmen(&name, &pfad);
        self.sichern();
    }

    fn starten(&mut self, p: &Programm) {
        let pfad = Path::new(&p.pfad);
        let mut b = Command::new(pfad);
        b.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        if let Some(o) = pfad.parent().filter(|o| o.is_dir()) {
            b.current_dir(o);
        }
        // Eigene Prozessgruppe: Das Programm überlebt, wenn Startpult geschlossen wird
        match b.process_group(0).spawn() {
            Ok(mut kind) => _ = std::thread::spawn(move || kind.wait()),
            Err(f) => self.meldung = Some(format!("„{}“ ließ sich nicht starten: {f}", p.name)),
        }
    }

    fn bild(&mut self, ctx: &egui::Context, datei: &str) -> Option<TextureId> {
        if self.bilder.is_empty() {
            for (name, roh) in [("stimmpult", &include_bytes!("../symbol/linux/stimmpult.rgba")[..]), ("tonfang", &include_bytes!("../symbol/linux/tonfang.rgba")[..])] {
                let b = ColorImage::from_rgba_unmultiplied([64, 64], roh);
                self.bilder.push((name, ctx.load_texture(name, b, TextureOptions::LINEAR)));
            }
        }
        self.bilder.iter().find(|b| b.0 == datei).map(|b| b.1.id())
    }

    fn zeichnen(&mut self, ui: &mut Ui) {
        if let Some(wahl) = self.wahl.as_ref().and_then(|r| r.try_recv().ok()) {
            self.wahl = None;
            if let Some(p) = wahl {
                self.hinzufuegen(&p);
            }
        }
        CentralPanel::default().frame(Frame::new().fill(GRUND).inner_margin(18)).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            ui.label(RichText::new("Programme mit Haken stehen im Rechtsklick-Menü des Startpult-Symbols.").color(LEISE));
            ScrollArea::vertical().max_height((ui.available_height() - 200.0).max(80.0)).show(ui, |ui| self.liste(ui));
            let fehlt: Vec<_> = self.fehlende().iter().map(|f| f.0).collect();
            if !fehlt.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("Noch nicht in der Liste: {}", fehlt.join(", "))).color(LEISE));
                    if ui.button("Suchen").clicked() {
                        self.bekannte_suchen();
                        self.sichern();
                        if !self.fehlende().is_empty() {
                            self.meldung = Some("Nicht alles gefunden. Lege den Programmordner neben den von Startpult oder wähle die Datei selbst aus.".into());
                        }
                    }
                });
            }
            if ui.add_enabled(self.wahl.is_none(), Button::new("Programm hinzufügen …")).clicked() {
                let (tx, rx) = channel();
                let ctx = ui.ctx().clone();
                std::thread::spawn(move || {
                    let _ = tx.send(rfd::FileDialog::new().set_title("Programm hinzufügen").pick_file());
                    ctx.request_repaint();
                });
                self.wahl = Some(rx);
            }
            if let Some(m) = &self.meldung {
                ui.label(RichText::new(m).color(FEHLER));
            }
            ui.label(RichText::new("Symbol in die Taskleiste: Startpult im Startmenü suchen, Rechtsklick, dann „An Fensterleiste anheften“ (KDE) oder „An Dash anheften“ (GNOME).").color(LEISE).size(13.0));
            ui.separator();
            self.aktualisierung(ui);
        });
    }

    fn aktualisierung(&mut self, ui: &mut Ui) {
        let lage = self.update.lage();
        if let Some(t) = &self.neuigkeit {
            ui.label(RichText::new(t).color(GUT));
        }
        ui.horizontal(|ui| {
            if ui.checkbox(&mut self.e.aktualisieren, "Automatisch aktualisieren").on_hover_text("Sucht beim Öffnen, höchstens einmal am Tag, und spielt beim Schließen ein").changed() {
                self.automatisch.store(self.e.aktualisieren, Relaxed);
                self.sichern();
                if self.e.aktualisieren && matches!(lage, Lage::Verfuegbar(_)) {
                    self.suchen(ui.ctx(), false, true);
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ruht = !matches!(lage, Lage::Sucht | Lage::Laedt(_));
                if ui.add_enabled(ruht, Button::new("Jetzt suchen")).clicked() {
                    self.suchen(ui.ctx(), true, self.e.aktualisieren);
                }
                ui.label(RichText::new(lage.text()).color(if matches!(lage, Lage::Fehler(_)) { FEHLER } else { LEISE }));
            });
        });
        match lage {
            Lage::Hinweis(v) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Version {v} ist da, Startpult darf sich hier aber nicht selbst austauschen."));
                    ui.hyperlink_to("Zum Download", update::SEITE);
                });
            }
            Lage::Bereit(v) | Lage::Verfuegbar(v) => {
                if ui.add(Button::new(format!("Jetzt aktualisieren auf Version {v}")).fill(AKZENT)).clicked() {
                    self.gleich_aktualisieren(ui.ctx());
                }
            }
            _ => {}
        }
        if self.neustart.load(Relaxed) {
            match self.update.lage() {
                Lage::Bereit(_) => ui.ctx().send_viewport_cmd(ViewportCommand::Close),
                Lage::Sucht | Lage::Laedt(_) => {}
                _ => self.neustart.store(false, Relaxed),
            }
        }
    }

    /// Laden, falls nötig; danach schließt sich das Fenster und die neue Version öffnet es wieder
    fn gleich_aktualisieren(&self, ctx: &egui::Context) {
        self.neustart.store(true, Relaxed);
        if !matches!(self.update.lage(), Lage::Bereit(_)) {
            self.suchen(ctx, true, true);
        }
    }

    /// Prüfbauten bedienen sich selbst: „bereit“ schließt das Fenster, sobald das Update bereitliegt, „knopf“ sucht und
    /// drückt „Jetzt aktualisieren“
    #[cfg(feature = "testbau")]
    fn testlauf(&self, ctx: &egui::Context) {
        let Ok(was) = env::var("STARTPULT_TESTZU") else { return };
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
        match (was.as_str(), self.update.lage()) {
            ("bereit", Lage::Bereit(_)) => ctx.send_viewport_cmd(ViewportCommand::Close),
            ("knopf", Lage::Ruhe) => self.suchen(ctx, true, false),
            ("knopf", Lage::Verfuegbar(_)) => self.gleich_aktualisieren(ctx),
            _ => {}
        }
    }

    fn suchen(&self, ctx: &egui::Context, von_hand: bool, laden: bool) {
        let ctx = ctx.clone();
        self.update.suchen(von_hand, laden, move || ctx.request_repaint());
    }

    /// Nach dem zweiten Bild steht das Fenster wirklich: Lebenszeichen geben und einmal am Tag nach Neuem sehen
    fn anlaufen(&mut self, ctx: &egui::Context) {
        if self.bild_nr > 2 {
            return;
        }
        self.bild_nr += 1;
        if self.bild_nr == 2 {
            self.neuigkeit = update::lebenszeichen(&self.ort);
            if self.e.aktualisieren && self.update.faellig() {
                self.suchen(ctx, false, true);
            }
        }
        ctx.request_repaint();
    }

    fn liste(&mut self, ui: &mut Ui) {
        let (mut geaendert, mut weg, mut start) = (false, None, None);
        for i in 0..self.e.programme.len() {
            let p = self.e.programme[i].clone();
            let bild = self.bild(ui.ctx(), &menueeintrag::dateiname(&p.pfad));
            let da = startbar(Path::new(&p.pfad));
            Frame::new().fill(KARTE).corner_radius(8).inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    geaendert |= ui.checkbox(&mut self.e.programme[i].leiste, "").on_hover_text("Im Rechtsklick-Menü zeigen").changed();
                    if let Some(b) = bild {
                        ui.image((b, vec2(32.0, 32.0)));
                    }
                    ui.label(RichText::new(&p.name).size(17.0));
                    if !da {
                        ui.label(RichText::new("nicht gefunden").color(FEHLER)).on_hover_text(&p.pfad);
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Entfernen").on_hover_text("Nur aus der Liste, das Programm bleibt").clicked() {
                            weg = Some(i);
                        }
                        if da && ui.add(Button::new("Starten").fill(AKZENT)).clicked() {
                            start = Some(p.clone());
                        }
                    });
                });
            });
        }
        if let Some(i) = weg {
            self.e.programme.remove(i);
            geaendert = true;
        }
        if geaendert {
            self.sichern();
        }
        if let Some(p) = start {
            self.starten(&p);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.anlaufen(ui.ctx());
        #[cfg(feature = "testbau")]
        self.testlauf(ui.ctx());
        self.zeichnen(ui);
    }
}

fn stil(ctx: &egui::Context) {
    ctx.set_theme(Theme::Dark);
    ctx.all_styles_mut(|s| {
        let v = &mut s.visuals;
        v.override_text_color = Some(TEXT);
        v.panel_fill = GRUND;
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = CornerRadius::same(6);
        }
        v.widgets.inactive.weak_bg_fill = FELD;
        v.widgets.inactive.bg_fill = FELD;
        s.spacing.button_padding = vec2(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.icon_width = 20.0;
        for (_, f) in s.text_styles.iter_mut() {
            f.size = f.size.max(15.0);
        }
    });
}

pub fn laufen() -> ExitCode {
    let ergebnis = match env::args().nth(1).as_deref() {
        // Menü ohne Fenster anlegen bzw. wieder entfernen
        Some("--einrichten") => App::neu(datenordner(), Ort::hier()).and_then(|a| {
            for p in &a.e.programme {
                println!("{} {}: {}", if p.leiste { "[x]" } else { "[ ]" }, p.name, p.pfad);
            }
            a.meldung.map_or(Ok(()), Err)
        }),
        Some("--entfernen") => menueeintrag::entfernen().map_err(|f| f.to_string()),
        Some(update::NACH_UPDATE) => fenster(true),
        Some(x) => Err(format!("Unbekannte Angabe: {x}\nMöglich sind --einrichten und --entfernen, ohne Angabe öffnet sich das Fenster.")),
        None => fenster(false),
    };
    match ergebnis {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => {
            eprintln!("{f}");
            ExitCode::FAILURE
        }
    }
}

fn fenster(nach_update: bool) -> Result<(), String> {
    let ort = Ort::hier();
    // Ohne Bildschirm (etwa über SSH) sähe jede neue Version kaputt aus
    let bildschirm = ["WAYLAND_DISPLAY", "WAYLAND_SOCKET", "DISPLAY"].iter().any(|v| env::var_os(v).is_some_and(|v| !v.is_empty()));
    if !nach_update && bildschirm && !ort.wird_eingespielt() {
        let e = Einstellungen::lesen(&fs::read_to_string(datenordner().join("startpult.txt")).unwrap_or_default());
        if update::beim_start(&ort, e.aktualisieren, &mut || ()) == Ergebnis::Beenden {
            return Ok(());
        }
    }
    update::testfehler();
    let app = App::neu(datenordner(), ort.clone())?;
    let (neustart, automatisch) = (app.neustart.clone(), app.automatisch.clone());
    let symbol = egui::IconData { rgba: include_bytes!("../symbol/linux/startpult.rgba").to_vec(), width: 64, height: 64 };
    let o = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Startpult").with_app_id("startpult").with_icon(symbol).with_inner_size([560.0, 460.0]).with_min_inner_size([460.0, 380.0]),
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Startpult",
        o,
        Box::new(|cc| {
            stil(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
    .map_err(|f| f.to_string())?;
    if neustart.load(Relaxed) && matches!(Updater::neu(ort.clone()).lage(), Lage::Bereit(_)) {
        if update::einspielen(&ort, &mut || ()) == Ergebnis::Weiter {
            ort.programm_starten();
        }
    } else if automatisch.load(Relaxed) {
        update::beim_schliessen(&ort);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sammeln(s: &Shape, aus: &mut Vec<(String, Rect)>) {
        match s {
            Shape::Text(t) => aus.push((t.galley.text().to_string(), t.visual_bounding_rect())),
            Shape::Vec(v) => v.iter().for_each(|s| sammeln(s, aus)),
            _ => {}
        }
    }

    /// Zeichnet ohne Fenster und liefert alle Texte mit ihrem Ort
    fn bild(ctx: &egui::Context, app: &mut App, events: Vec<Event>) -> Vec<(String, Rect)> {
        let e = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(560.0, 460.0))), events, focused: true, ..Default::default() };
        let mut o = ctx.run_ui(e, |ui| app.zeichnen(ui));
        o.textures_delta.clear();
        let mut t = vec![];
        o.shapes.iter().for_each(|s| sammeln(&s.shape, &mut t));
        t
    }

    fn klick(ctx: &egui::Context, app: &mut App, p: Pos2) -> Vec<(String, Rect)> {
        let taste = |pressed| Event::PointerButton { pos: p, button: PointerButton::Primary, pressed, modifiers: Modifiers::default() };
        bild(ctx, app, vec![Event::PointerMoved(p)]);
        bild(ctx, app, vec![taste(true)]);
        bild(ctx, app, vec![taste(false)]);
        bild(ctx, app, vec![])
    }

    fn programm(datei: &Path, text: &str) {
        fs::create_dir_all(datei.parent().unwrap()).unwrap();
        fs::write(datei, text).unwrap();
        fs::set_permissions(datei, fs::Permissions::from_mode(0o755)).unwrap();
    }

    // Ein einziger Test, weil er Umgebungsvariablen setzt
    #[test]
    fn bedienen() {
        let d = env::temp_dir().join(format!("startpult-linux-{}", std::process::id()));
        let (heim, marke) = (d.join("heim"), d.join("gestartet"));
        unsafe {
            env::set_var("HOME", &heim);
            env::set_var("XDG_DATA_HOME", d.join("share"));
            env::set_var("PATH", "/usr/bin:/bin");
        }
        programm(&heim.join("Downloads/tonfang/tonfang"), &format!("#!/bin/sh\npwd > '{}'\n", marke.display()));
        programm(&heim.join("stimmpult/stimmpult"), "#!/bin/sh\n");
        let eintrag = || fs::read_to_string(menueeintrag::ort().unwrap()).unwrap();

        // Erster Start findet beide und legt das Menü an
        let mut app = App::neu(d.join("daten"), Ort::hier()).unwrap();
        assert_eq!(app.e.programme.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Stimmpult", "Tonfang"]);
        assert!(eintrag().contains("Actions=p0;p1;\n"));
        assert!(d.join("daten/symbole/tonfang.png").exists());

        // Haken bei Stimmpult weg, dann Tonfang starten
        let ctx = egui::Context::default();
        stil(&ctx);
        bild(&ctx, &mut app, vec![]);
        let t = bild(&ctx, &mut app, vec![]);
        let ort = |t: &[(String, Rect)], s: &str, n: usize| t.iter().filter(|x| x.0 == s).nth(n).unwrap_or_else(|| panic!("„{s}“ fehlt: {t:?}")).1;
        klick(&ctx, &mut app, pos2(40.0, ort(&t, "Stimmpult", 0).center().y));
        assert!(eintrag().contains("Actions=p1;\n") && !eintrag().contains("Name=Stimmpult"));
        klick(&ctx, &mut app, ort(&t, "Starten", 1).center());
        for _ in 0..100 {
            if fs::read_to_string(&marke).is_ok_and(|t| !t.is_empty()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(fs::read_to_string(&marke).unwrap().trim(), heim.join("Downloads/tonfang").to_string_lossy());

        // Entfernte Programme kommen nicht von selbst zurück, „Suchen“ holt sie wieder
        let t = klick(&ctx, &mut app, ort(&t, "Entfernen", 0).center());
        assert!(t.iter().any(|x| x.0 == "Noch nicht in der Liste: Stimmpult"), "{t:?}");
        assert_eq!(App::neu(d.join("daten"), Ort::hier()).unwrap().e.programme.len(), 1);
        let t = klick(&ctx, &mut app, ort(&t, "Suchen", 0).center());
        assert!(t.iter().any(|x| x.0 == "Stimmpult") && app.e.programme.len() == 2);

        // Verschobenes Programm wird wiedergefunden, ein verschwundenes als solches gezeigt
        fs::rename(heim.join("Downloads/tonfang"), heim.join("tonfang")).unwrap();
        fs::remove_dir_all(heim.join("stimmpult")).unwrap();
        let mut app = App::neu(d.join("daten"), Ort::hier()).unwrap();
        assert!(eintrag().contains(&*heim.join("tonfang/tonfang").to_string_lossy()));
        bild(&ctx, &mut app, vec![]);
        assert!(bild(&ctx, &mut app, vec![]).iter().any(|x| x.0 == "nicht gefunden"));
        app.hinzufuegen(Path::new("/etc/passwd"));
        assert!(app.meldung.as_ref().unwrap().contains("kein ausführbares"));

        // Updater: Schalter wird gespeichert, der Knopf erscheint nur bei einer neuen Version
        let mut app = App::neu(d.join("daten"), Ort::hier()).unwrap();
        let drin = |t: &[(String, Rect)]| !t.iter().any(|x| x.1.max.y > 460.0 || x.1.max.x > 560.0);
        bild(&ctx, &mut app, vec![]);
        let t = bild(&ctx, &mut app, vec![]);
        assert!(drin(&t) && t.iter().any(|x| x.0 == format!("Version {}", update::eigene_version())), "{t:?}");
        klick(&ctx, &mut app, ort(&t, "Automatisch aktualisieren", 0).center());
        assert!(!App::neu(d.join("daten"), Ort::hier()).unwrap().e.aktualisieren && !app.automatisch.load(Relaxed));
        app.update.setzen(Lage::Bereit(update::version("99.0.0")));
        app.neuigkeit = Some("Aktualisiert auf Version 1.2.3".into());
        let t = bild(&ctx, &mut app, vec![]);
        let t = if drin(&t) { bild(&ctx, &mut app, vec![]) } else { t };
        assert!(drin(&t) && !app.neustart.load(Relaxed), "{t:?}");
        klick(&ctx, &mut app, ort(&t, "Jetzt aktualisieren auf Version 99.0.0", 0).center());
        assert!(app.neustart.load(Relaxed));
        // Laden misslungen: Das Fenster bleibt offen, der Fehler steht da
        app.update.setzen(Lage::Fehler("GitHub nicht erreichbar".into()));
        let t = bild(&ctx, &mut app, vec![]);
        assert!(!app.neustart.load(Relaxed) && t.iter().any(|x| x.0 == "GitHub nicht erreichbar"));
        app.update.setzen(Lage::Hinweis(update::version("99.0.0")));
        bild(&ctx, &mut app, vec![]);
        let t = bild(&ctx, &mut app, vec![]);
        assert!(drin(&t) && t.iter().any(|x| x.0 == "Zum Download"), "{t:?}");

        menueeintrag::entfernen().unwrap();
        menueeintrag::entfernen().unwrap();
        assert!(!menueeintrag::ort().unwrap().exists());
        fs::remove_dir_all(d).unwrap();
    }
}
