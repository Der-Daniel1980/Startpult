//! Gemeinsamer Kern für Windows und Linux: Programmliste, Einstellungen, Maße. Ohne Betriebssystem-Aufrufe.
use std::{fs, io, path::Path};

#[derive(Clone, Debug, PartialEq)]
pub struct Programm {
    pub name: String,
    pub pfad: String,
    pub widget: bool,
    pub leiste: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kante {
    Oben,
    Unten,
    Links,
    Rechts,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Einstellungen {
    pub programme: Vec<Programm>,
    pub widget_an: bool,
    pub leiste_an: bool,
    pub leiste_vorn: bool,
    /// Neue Versionen von selbst laden und einspielen
    pub aktualisieren: bool,
    pub kante: Kante,
    /// Durchsichtigkeit des Hintergrunds in Prozent: [Widget, Leiste]
    pub klar: [u8; 2],
    /// Linke obere Ecke des Widgets
    pub widget_pos: Option<(i32, i32)>,
    /// Mitte der Leiste
    pub leiste_pos: Option<(i32, i32)>,
}

impl Default for Einstellungen {
    fn default() -> Self {
        Einstellungen { programme: Vec::new(), widget_an: true, leiste_an: true, leiste_vorn: false, aktualisieren: true, kante: Kante::Unten, klar: [50; 2], widget_pos: None, leiste_pos: None }
    }
}

fn punkt(t: &str) -> Option<(i32, i32)> {
    let (x, y) = t.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

impl Einstellungen {
    /// Unbekannte oder kaputte Zeilen werden übergangen, der Rest bleibt erhalten.
    pub fn lesen(text: &str) -> Self {
        let mut e = Einstellungen::default();
        for zeile in text.trim_start_matches('\u{feff}').lines() {
            if let Some(rest) = zeile.strip_prefix("programm\t") {
                let mut t = rest.splitn(4, '\t');
                if let (Some(w), Some(l), Some(name), Some(pfad)) = (t.next(), t.next(), t.next(), t.next()) {
                    if !pfad.is_empty() {
                        e.programme.push(Programm { name: name.into(), pfad: pfad.into(), widget: w == "1", leiste: l == "1" });
                    }
                }
                continue;
            }
            let Some((k, v)) = zeile.split_once('=') else { continue };
            match (k.trim(), v.trim()) {
                ("widget", v) => e.widget_an = v == "1",
                ("leiste", v) => e.leiste_an = v == "1",
                ("leiste_vorn", v) => e.leiste_vorn = v == "1",
                ("aktualisieren", v) => e.aktualisieren = v == "1",
                ("kante", "oben") => e.kante = Kante::Oben,
                ("kante", "unten") => e.kante = Kante::Unten,
                ("kante", "links") => e.kante = Kante::Links,
                ("kante", "rechts") => e.kante = Kante::Rechts,
                ("widget_klar", v) => e.klar[0] = v.parse().map_or(e.klar[0], |k: u8| k.min(100)),
                ("leiste_klar", v) => e.klar[1] = v.parse().map_or(e.klar[1], |k: u8| k.min(100)),
                ("widget_pos", v) => e.widget_pos = punkt(v),
                ("leiste_pos", v) => e.leiste_pos = punkt(v),
                _ => {}
            }
        }
        e
    }

    pub fn schreiben(&self) -> String {
        let kante = match self.kante {
            Kante::Oben => "oben",
            Kante::Unten => "unten",
            Kante::Links => "links",
            Kante::Rechts => "rechts",
        };
        let mut t = format!("widget={}\nleiste={}\nleiste_vorn={}\naktualisieren={}\nkante={kante}\nwidget_klar={}\nleiste_klar={}\n", self.widget_an as u8, self.leiste_an as u8, self.leiste_vorn as u8, self.aktualisieren as u8, self.klar[0], self.klar[1]);
        if let Some((x, y)) = self.widget_pos {
            t += &format!("widget_pos={x},{y}\n");
        }
        if let Some((x, y)) = self.leiste_pos {
            t += &format!("leiste_pos={x},{y}\n");
        }
        for p in &self.programme {
            let name = p.name.replace(['\t', '\n', '\r'], " ");
            t += &format!("programm\t{}\t{}\t{name}\t{}\n", p.widget as u8, p.leiste as u8, p.pfad);
        }
        t
    }

    /// Erst daneben schreiben, dann umbenennen: ein Absturz hinterlässt nie eine halbe Datei.
    pub fn speichern(&self, datei: &Path) -> io::Result<()> {
        if let Some(o) = datei.parent() {
            fs::create_dir_all(o)?;
        }
        let neu = datei.with_extension("neu");
        fs::write(&neu, self.schreiben())?;
        fs::rename(&neu, datei)
    }

    /// Nimmt ein Programm auf und zeigt es überall an. Steht es schon in der Liste, bleibt es bei einem Eintrag.
    pub fn aufnehmen(&mut self, name: &str, pfad: &str) {
        let klein = pfad.to_lowercase();
        match self.programme.iter_mut().find(|p| p.pfad.to_lowercase() == klein) {
            Some(p) => (p.widget, p.leiste) = (true, true),
            None => self.programme.push(Programm { name: name.into(), pfad: pfad.into(), widget: true, leiste: true }),
        }
    }

    /// Plätze in der Programmliste, die Widget bzw. Leiste zeigen
    pub fn sichtbar(&self, leiste: bool) -> Vec<usize> {
        (0..self.programme.len()).filter(|&i| if leiste { self.programme[i].leiste } else { self.programme[i].widget }).collect()
    }
}

/// Anordnung gleich großer Kacheln in Reihen
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Raster {
    pub spalten: i32,
    pub breite: i32,
    pub hoehe: i32,
    pub rand: i32,
}

impl Raster {
    pub fn groesse(&self, anzahl: usize) -> (i32, i32) {
        let n = (anzahl as i32).max(1);
        let s = self.spalten.clamp(1, n);
        let z = (n + s - 1) / s;
        (2 * self.rand + s * self.breite, 2 * self.rand + z * self.hoehe)
    }

    pub fn ecke(&self, i: usize, anzahl: usize) -> (i32, i32) {
        let s = self.spalten.clamp(1, (anzahl as i32).max(1));
        (self.rand + i as i32 % s * self.breite, self.rand + i as i32 / s * self.hoehe)
    }

    pub fn treffer(&self, x: i32, y: i32, anzahl: usize) -> Option<usize> {
        (0..anzahl).find(|&i| {
            let (l, o) = self.ecke(i, anzahl);
            (l..l + self.breite).contains(&x) && (o..o + self.hoehe).contains(&y)
        })
    }
}

/// Rechteck: links, oben, rechts, unten
pub type Flaeche = (i32, i32, i32, i32);

/// Schiebt ein Fenster ganz in den Arbeitsbereich
pub fn einpassen((x, y): (i32, i32), (b, h): (i32, i32), a: Flaeche) -> (i32, i32) {
    (x.min(a.2 - b).max(a.0), y.min(a.3 - h).max(a.1))
}

pub fn naechste_kante((x, y): (i32, i32), a: Flaeche) -> Kante {
    [(y - a.1, Kante::Oben), (a.3 - y, Kante::Unten), (x - a.0, Kante::Links), (a.2 - x, Kante::Rechts)].into_iter().min_by_key(|k| k.0).unwrap().1
}

/// Wie viel eines Bildpunkts (0..1) in einem Rechteck mit runden Ecken liegt
pub fn deckung(x: i32, y: i32, b: i32, h: i32, radius: f32, einzug: f32) -> f32 {
    let achse = |v: i32, l: i32| ((v as f32 + 0.5 - l as f32 / 2.0).abs() - (l as f32 / 2.0 - einzug - radius)).max(0.0);
    (radius - achse(x, b).hypot(achse(y, h)) + 0.5).clamp(0.0, 1.0)
}

/// Linke obere Ecke der Leiste, wenn ihre Mitte bei `mitte` liegen soll
pub fn leiste_ort(kante: Kante, mitte: (i32, i32), (b, h): (i32, i32), a: Flaeche, abstand: i32) -> (i32, i32) {
    let (x, y) = (mitte.0 - b / 2, mitte.1 - h / 2);
    let ort = match kante {
        Kante::Oben => (x, a.1 + abstand),
        Kante::Unten => (x, a.3 - h - abstand),
        Kante::Links => (a.0 + abstand, y),
        Kante::Rechts => (a.2 - b - abstand, y),
    };
    einpassen(ort, (b, h), a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beispiel() -> Einstellungen {
        let mut e = Einstellungen { leiste_vorn: true, aktualisieren: false, kante: Kante::Rechts, klar: [0, 85], widget_pos: Some((-2500, 40)), leiste_pos: Some((3, -7)), ..Default::default() };
        e.aufnehmen("Größe = \"Ä\"", r"C:\Ein Ordner\ü.exe");
        e.aufnehmen("Zwei", "/opt/zwei");
        e.programme[1].widget = false;
        e
    }

    #[test]
    fn hin_und_zurueck() {
        let e = beispiel();
        assert_eq!(Einstellungen::lesen(&e.schreiben()), e);
    }

    #[test]
    fn kaputte_zeilen_schaden_nicht() {
        let e = Einstellungen::lesen("\u{feff}widget=0\r\nUnsinn\nkante=quer\nwidget_klar=200\nleiste_klar=-3\nwidget_pos=a,b\nprogramm\t1\nprogramm\t1\t0\tA\t\nprogramm\t1\t0\tA\tB\r\n");
        assert!(!e.widget_an && e.leiste_an);
        assert_eq!((e.kante, e.widget_pos, e.programme.len()), (Kante::Unten, None, 1));
        assert_eq!(e.programme[0].pfad, "B");
        assert_eq!(e.klar, [100, 50]);
        assert_eq!(Einstellungen::lesen(""), Einstellungen::default());
        // Aus der Zeit vor dem Updater: Automatik an
        assert!(Einstellungen::lesen("widget=0").aktualisieren);
    }

    #[test]
    fn speichern_ersetzt() {
        let d = std::env::temp_dir().join(format!("startpult-{}", std::process::id()));
        let datei = d.join("daten").join("startpult.txt");
        Einstellungen::default().speichern(&datei).unwrap();
        beispiel().speichern(&datei).unwrap();
        assert_eq!(Einstellungen::lesen(&fs::read_to_string(&datei).unwrap()), beispiel());
        assert_eq!(fs::read_dir(datei.parent().unwrap()).unwrap().count(), 1);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn kein_doppelter_eintrag() {
        let mut e = beispiel();
        e.aufnehmen("Zwei", "/OPT/zwei");
        assert_eq!(e.programme.len(), 2);
        assert!(e.programme[1].widget);
    }

    #[test]
    fn haken_bestimmen_die_anzeige() {
        let e = beispiel();
        assert_eq!((e.sichtbar(false), e.sichtbar(true)), (vec![0], vec![0, 1]));
    }

    #[test]
    fn raster_trifft_eigene_kacheln() {
        let r = Raster { spalten: 3, breite: 92, hoehe: 84, rand: 10 };
        assert_eq!((r.groesse(0), r.groesse(2), r.groesse(7)), ((112, 104), (204, 104), (296, 272)));
        for n in 1..9 {
            for i in 0..n {
                let (x, y) = r.ecke(i, n);
                assert_eq!(r.treffer(x, y, n), Some(i));
                assert_eq!(r.treffer(x + 91, y + 83, n), Some(i));
            }
        }
        assert_eq!((r.treffer(5, 5, 6), r.treffer(200, 100, 4)), (None, None));
    }

    #[test]
    fn runde_ecken() {
        assert_eq!((deckung(0, 0, 100, 60, 8.0, 0.0), deckung(50, 30, 100, 60, 8.0, 0.0), deckung(50, 0, 100, 60, 8.0, 0.0)), (0.0, 1.0, 1.0));
        assert_eq!(deckung(50, 0, 100, 60, 7.0, 1.0), 0.0);
        assert_eq!(deckung(3, 1, 100, 60, 8.0, 0.0), deckung(96, 58, 100, 60, 8.0, 0.0));
    }

    #[test]
    fn leiste_bleibt_im_bild() {
        let a = (-2560, 5, 0, 1397);
        assert_eq!(leiste_ort(Kante::Unten, (-1280, 900), (200, 56), a, 8), (-1380, 1333));
        assert_eq!(leiste_ort(Kante::Rechts, (0, 9999), (56, 200), a, 8), (-64, 1197));
        assert_eq!(naechste_kante((-20, 700), a), Kante::Rechts);
        assert_eq!(naechste_kante((-1200, 30), a), Kante::Oben);
        assert_eq!(einpassen((5000, -50), (100, 100), a), (-100, 5));
    }
}
