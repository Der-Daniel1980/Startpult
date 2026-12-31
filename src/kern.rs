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
    /// Kacheln im Widget: Spalten und Zeilen. Reicht der Platz nicht, kommen Zeilen dazu.
    pub kacheln: (i32, i32),
    /// Linke obere Ecke des Widgets
    pub widget_pos: Option<(i32, i32)>,
    /// Mitte der Leiste
    pub leiste_pos: Option<(i32, i32)>,
}

impl Default for Einstellungen {
    fn default() -> Self {
        Einstellungen { programme: Vec::new(), widget_an: true, leiste_an: true, leiste_vorn: false, aktualisieren: true, kante: Kante::Unten, klar: [50; 2], kacheln: (3, 1), widget_pos: None, leiste_pos: None }
    }
}

/// Mehr Kacheln je Richtung bietet das Menü nicht an
pub const KACHELN_MAX: i32 = 12;

/// Knöpfe im Menü für die Kacheln
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Schritt {
    Schmaler,
    Breiter,
    Flacher,
    Hoeher,
    /// Breit- und Hochformat tauschen
    Drehen,
}

fn kacheln_lesen(t: &str) -> Option<(i32, i32)> {
    let (s, z) = t.split_once('x')?;
    let zahl = |t: &str| t.trim().parse::<i32>().ok().filter(|z| (1..=KACHELN_MAX).contains(z));
    Some((zahl(s)?, zahl(z)?))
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
                ("kacheln", v) => e.kacheln = kacheln_lesen(v).unwrap_or(e.kacheln),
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
        let mut t = format!("widget={}\nleiste={}\nleiste_vorn={}\naktualisieren={}\nkante={kante}\nwidget_klar={}\nleiste_klar={}\nkacheln={}x{}\n", self.widget_an as u8, self.leiste_an as u8, self.leiste_vorn as u8, self.aktualisieren as u8, self.klar[0], self.klar[1], self.kacheln.0, self.kacheln.1);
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

impl Einstellungen {
    /// Spalten und Zeilen des Widgets, so dass jedes angehakte Programm Platz hat
    pub fn kacheln_jetzt(&self) -> (i32, i32) {
        let n = self.sichtbar(false).len() as i32;
        let (s, z) = self.kacheln;
        (s, z.max((n + s - 1) / s))
    }

    /// Neue Kacheln nach einem Knopfdruck. `max` ist, was auf den Bildschirm passt; ohne Ergebnis geht es nicht weiter.
    pub fn kacheln_nach(&self, was: Schritt, max: (i32, i32)) -> Option<(i32, i32)> {
        let n = self.sichtbar(false).len() as i32;
        let (s, z) = self.kacheln_jetzt();
        let neu = match was {
            Schritt::Schmaler => (s - 1, self.kacheln.1),
            Schritt::Breiter => (s + 1, self.kacheln.1),
            // Weniger Zeilen, als die Programme brauchen: dafür breiter
            Schritt::Flacher if z > 1 => (s.max((n + z - 2) / (z - 1)), z - 1),
            Schritt::Flacher => return None,
            Schritt::Hoeher => (s, z + 1),
            Schritt::Drehen => (z, s),
        };
        if neu.0 < 1 {
            return None;
        }
        let hoehe = neu.1.max((n + neu.0 - 1) / neu.0);
        // Kleiner werden geht immer, auch wenn es gerade zu groß für den Bildschirm ist
        let passt = |neu: i32, alt: i32, max: i32| neu <= max.min(KACHELN_MAX) || neu <= alt;
        (neu != (s, z) && passt(neu.0, s, max.0) && passt(hoehe, z, max.1)).then_some(neu)
    }
}

/// Anordnung gleich großer Kacheln in Reihen
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Raster {
    pub spalten: i32,
    pub zeilen: i32,
    pub breite: i32,
    pub hoehe: i32,
    pub rand: i32,
}

impl Raster {
    pub fn groesse(&self) -> (i32, i32) {
        (2 * self.rand + self.spalten * self.breite, 2 * self.rand + self.zeilen * self.hoehe)
    }

    pub fn ecke(&self, i: usize) -> (i32, i32) {
        (self.rand + i as i32 % self.spalten * self.breite, self.rand + i as i32 / self.spalten * self.hoehe)
    }

    pub fn treffer(&self, x: i32, y: i32, anzahl: usize) -> Option<usize> {
        (0..anzahl).find(|&i| {
            let (l, o) = self.ecke(i);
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
        let mut e = Einstellungen { leiste_vorn: true, aktualisieren: false, kante: Kante::Rechts, klar: [0, 85], kacheln: (4, 2), widget_pos: Some((-2500, 40)), leiste_pos: Some((3, -7)), ..Default::default() };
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
    fn kacheln_fassen_immer_alle_programme() {
        use Schritt::*;
        let mut e = Einstellungen::default();
        for i in 0..8 {
            e.aufnehmen("P", &i.to_string());
        }
        let max = (KACHELN_MAX, KACHELN_MAX);
        assert_eq!(e.kacheln_jetzt(), (3, 3));
        let mut drueck = |was| {
            e.kacheln = e.kacheln_nach(was, max).unwrap();
            e.kacheln_jetzt()
        };
        assert_eq!(drueck(Flacher), (4, 2));
        assert_eq!(drueck(Drehen), (2, 4));
        assert_eq!(drueck(Breiter), (3, 4));
        assert_eq!(drueck(Flacher), (3, 3));
        assert_eq!(drueck(Flacher), (4, 2));
        assert_eq!(drueck(Flacher), (8, 1));
        assert_eq!(drueck(Drehen), (1, 8));
        assert_eq!(drueck(Hoeher), (1, 9));
        // Am Anschlag und am Bildschirmrand ist Schluss
        assert_eq!((e.kacheln_nach(Schmaler, max), e.kacheln_nach(Hoeher, (20, 9)), e.kacheln_nach(Drehen, (8, 20))), (None, None, None));
        // Quadratisch: Drehen ändert nichts
        e.kacheln = (3, 3);
        assert_eq!((e.kacheln_nach(Drehen, max), e.kacheln_nach(Schmaler, (20, 3))), (None, None));
        // Aus jeder Lage und mit jeder Anzahl passt nach jedem Knopf alles hinein
        for n in 0..=30 {
            e.programme = (0..n).map(|i| Programm { name: String::new(), pfad: i.to_string(), widget: true, leiste: false }).collect();
            for s in 1..=KACHELN_MAX {
                for z in 1..=KACHELN_MAX {
                    e.kacheln = (s, z);
                    for was in [Schmaler, Breiter, Flacher, Hoeher, Drehen] {
                        if let Some(neu) = e.kacheln_nach(was, max) {
                            let f = Einstellungen { kacheln: neu, ..e.clone() };
                            let (a, b) = f.kacheln_jetzt();
                            assert!(a >= 1 && b >= 1 && a * b >= n && (a, b) != e.kacheln_jetzt(), "{n} {s}x{z} {was:?} {neu:?}");
                        }
                    }
                }
            }
        }
        for t in ["0x3", "3x13", "3", "axb", "-1x2"] {
            assert_eq!(Einstellungen::lesen(&format!("kacheln={t}")).kacheln, (3, 1));
        }
    }

    #[test]
    fn raster_trifft_eigene_kacheln() {
        let r = Raster { spalten: 3, zeilen: 3, breite: 92, hoehe: 84, rand: 10 };
        assert_eq!(r.groesse(), (296, 272));
        for n in 1..9 {
            for i in 0..n {
                let (x, y) = r.ecke(i);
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
