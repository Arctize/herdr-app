//! What the desktop says about its look: its interface and monospace fonts,
//! its accent color, and (on KDE) its whole color scheme. Read when a
//! `"system"` font or a `system-light` / `system-dark` theme asks for it.
//!
//! Linux reads KDE's kdeglobals, then GNOME's gsettings, then fontconfig;
//! the accent comes from the desktop portal. macOS and Windows name their
//! own fonts and have no scheme to read here.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// A KDE color scheme's colors, `0xrrggbb`.
#[derive(Clone, Debug, PartialEq)]
pub struct Scheme {
    /// Where text sits: views, lists, the terminal.
    pub view: u32,
    pub view_text: u32,
    /// Around views: window and sidebar backgrounds.
    pub window: u32,
    pub inactive_text: u32,
    pub selection: u32,
    pub selection_text: u32,
    pub focus: u32,
    pub negative: u32,
    pub neutral: u32,
    pub positive: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Desktop {
    /// Font family names in order of preference; the first installed one wins.
    pub ui_fonts: Vec<String>,
    pub mono_fonts: Vec<String>,
    pub accent: Option<u32>,
    pub scheme: Option<Scheme>,
}

static CURRENT: Mutex<Option<Desktop>> = Mutex::new(None);
static CHANGED: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);

/// The desktop's look (read the first time it's asked for).
pub fn get() -> Desktop {
    let mut current = CURRENT.lock().unwrap();
    current.get_or_insert_with(read).clone()
}

/// Keeps reading the desktop in the background, so a change there (a new
/// accent, another KDE scheme, another font) shows without a restart.
/// Started only once something uses the desktop's look.
pub fn watch() {
    if WATCHING.swap(true, Ordering::Relaxed) {
        return;
    }
    let _ = std::thread::Builder::new().name("desktop-look".into()).spawn(|| {
        loop {
            std::thread::sleep(Duration::from_secs(3));
            let now = read();
            let mut current = CURRENT.lock().unwrap();
            if current.as_ref() != Some(&now) {
                *current = Some(now);
                CHANGED.store(true, Ordering::Relaxed);
            }
        }
    });
}

/// Whether the desktop's look changed since this was last asked.
pub fn take_changed() -> bool {
    CHANGED.swap(false, Ordering::Relaxed)
}

#[cfg(target_os = "linux")]
fn read() -> Desktop {
    linux::read()
}

#[cfg(target_os = "macos")]
fn read() -> Desktop {
    Desktop { ui_fonts: vec![".SystemUIFont".into(), "Helvetica Neue".into()], mono_fonts: vec!["SF Mono".into(), "Menlo".into()], ..Default::default() }
}

#[cfg(windows)]
fn read() -> Desktop {
    Desktop { ui_fonts: vec!["Segoe UI Variable Text".into(), "Segoe UI".into()], mono_fonts: vec!["Cascadia Mono".into(), "Consolas".into()], ..Default::default() }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn read() -> Desktop {
    Desktop::default()
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Desktop, Scheme};
    use std::collections::HashMap;

    pub fn read() -> Desktop {
        let kde = std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.split(':').any(|p| p.eq_ignore_ascii_case("kde")));
        let globals = kde.then(kdeglobals).flatten();
        let mut d = Desktop::default();
        if let Some(g) = &globals {
            d.ui_fonts.extend(g.get("General").and_then(|s| s.get("font")).and_then(|f| kde_family(f)));
            d.mono_fonts.extend(g.get("General").and_then(|s| s.get("fixed")).and_then(|f| kde_family(f)));
            d.scheme = scheme(g);
        }
        d.ui_fonts.extend(gsetting("font-name").and_then(|f| pango_family(&f)));
        d.mono_fonts.extend(gsetting("monospace-font-name").and_then(|f| pango_family(&f)));
        d.ui_fonts.extend(fc_match("sans-serif"));
        d.mono_fonts.extend(fc_match("monospace"));
        d.ui_fonts.dedup();
        d.mono_fonts.dedup();
        d.accent = portal_accent()
            .or_else(|| globals.as_ref().and_then(|g| g.get("General")?.get("AccentColor").and_then(|c| kde_color(c))))
            .or_else(|| gsetting("accent-color").and_then(|n| gnome_accent(n.trim_matches('\''))));
        d
    }

    fn run(cmd: &str, args: &[&str]) -> Option<String> {
        let out = crate::spawn::command(cmd).args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned()).filter(|s| !s.is_empty())
    }

    fn gsetting(key: &str) -> Option<String> {
        run("gsettings", &["get", "org.gnome.desktop.interface", key])
    }

    fn fc_match(pattern: &str) -> Option<String> {
        run("fc-match", &["-f", "%{family[0]}", pattern])
    }

    /// The portal's accent: `(<(0.23, 0.68, 0.91)>,)`, each channel 0..1
    /// (out of range when the desktop has none).
    fn portal_accent() -> Option<u32> {
        let out = run(
            "gdbus",
            &[
                "call", "--session", "--dest", "org.freedesktop.portal.Desktop", "--object-path", "/org/freedesktop/portal/desktop",
                "--method", "org.freedesktop.portal.Settings.ReadOne", "org.freedesktop.appearance", "accent-color",
            ],
        )?;
        parse_portal_accent(&out)
    }

    pub(super) fn parse_portal_accent(out: &str) -> Option<u32> {
        let inner = out.rsplit('(').next()?.split(')').next()?;
        let ch: Vec<f32> = inner.split(',').filter_map(|v| v.trim().parse().ok()).collect();
        if ch.len() != 3 || ch.iter().any(|c| !(0.0..=1.0).contains(c)) {
            return None;
        }
        Some(ch.iter().fold(0, |acc, c| (acc << 8) | (c * 255.0).round() as u32))
    }

    /// GNOME's named accents (libadwaita's values).
    fn gnome_accent(name: &str) -> Option<u32> {
        Some(match name {
            "blue" => 0x3584e4,
            "teal" => 0x2190a4,
            "green" => 0x3a944a,
            "yellow" => 0xc88800,
            "orange" => 0xed5b00,
            "red" => 0xe62d42,
            "pink" => 0xd56199,
            "purple" => 0x9141ac,
            "slate" => 0x6f8396,
            _ => return None,
        })
    }

    type Ini = HashMap<String, HashMap<String, String>>;

    fn kdeglobals() -> Option<Ini> {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config")))?;
        Some(parse_ini(&std::fs::read_to_string(base.join("kdeglobals")).ok()?))
    }

    pub(super) fn parse_ini(text: &str) -> Ini {
        let mut out = Ini::new();
        let mut section = String::new();
        for line in text.lines().map(str::trim) {
            if let Some(s) = line.strip_prefix('[') {
                // `[Colors:Header][Inactive]` stays one name.
                section = s.strip_suffix(']').unwrap_or(s).to_owned();
            } else if let Some((k, v)) = line.split_once('=') {
                // `font[$e]=...`: KDE's flags after the key.
                let k = k.split('[').next().unwrap_or(k).trim();
                out.entry(section.clone()).or_default().insert(k.to_owned(), v.trim().to_owned());
            }
        }
        out
    }

    fn scheme(g: &Ini) -> Option<Scheme> {
        let c = |section: &str, key: &str| g.get(section)?.get(key).and_then(|v| kde_color(v));
        Some(Scheme {
            view: c("Colors:View", "BackgroundNormal")?,
            view_text: c("Colors:View", "ForegroundNormal")?,
            window: c("Colors:Window", "BackgroundNormal")?,
            inactive_text: c("Colors:View", "ForegroundInactive")?,
            selection: c("Colors:Selection", "BackgroundNormal")?,
            selection_text: c("Colors:Selection", "ForegroundNormal")?,
            focus: c("Colors:View", "DecorationFocus")?,
            negative: c("Colors:View", "ForegroundNegative")?,
            neutral: c("Colors:View", "ForegroundNeutral")?,
            positive: c("Colors:View", "ForegroundPositive")?,
        })
    }

    /// `61,174,233` (or `#3daee9`).
    pub(super) fn kde_color(v: &str) -> Option<u32> {
        if let Some(h) = v.strip_prefix('#') {
            return u32::from_str_radix(h.get(h.len().checked_sub(6)?..)?, 16).ok();
        }
        let ch: Vec<u32> = v.split(',').map(|c| c.trim().parse().ok()).collect::<Option<_>>()?;
        (ch.len() >= 3 && ch[..3].iter().all(|c| *c < 256)).then(|| (ch[0] << 16) | (ch[1] << 8) | ch[2])
    }

    /// `Noto Sans,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1`: Qt's font string.
    pub(super) fn kde_family(v: &str) -> Option<String> {
        v.split(',').next().map(str::trim).filter(|f| !f.is_empty()).map(str::to_owned)
    }

    /// `'Cantarell Bold 11'`: a Pango description; family, styles, size.
    pub(super) fn pango_family(v: &str) -> Option<String> {
        const STYLES: &[&str] = &[
            "thin", "ultra-light", "extra-light", "light", "semi-light", "book", "regular", "normal", "medium", "semi-bold", "demi-bold",
            "bold", "ultra-bold", "extra-bold", "heavy", "black", "italic", "oblique", "condensed", "semi-condensed", "expanded",
        ];
        let v = v.trim().trim_matches('\'').trim();
        let mut words: Vec<&str> = v.split_whitespace().collect();
        if words.last().is_some_and(|w| w.trim_end_matches("px").parse::<f32>().is_ok()) {
            words.pop();
        }
        while words.len() > 1 && words.last().is_some_and(|w| STYLES.contains(&w.to_lowercase().as_str())) {
            words.pop();
        }
        (!words.is_empty()).then(|| words.join(" ").trim_end_matches(',').to_owned())
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::linux::*;

    #[test]
    fn reads_font_names() {
        assert_eq!(pango_family("'Noto Sans  10'").as_deref(), Some("Noto Sans"));
        assert_eq!(pango_family("'Cantarell Bold Italic 11'").as_deref(), Some("Cantarell"));
        assert_eq!(pango_family("'Adwaita Mono 11'").as_deref(), Some("Adwaita Mono"));
        assert_eq!(pango_family("'Hack'").as_deref(), Some("Hack"));
        assert_eq!(kde_family("Noto Sans,10,-1,5,400,0,0,0,0,0,0,0,0,0,0,1").as_deref(), Some("Noto Sans"));
    }

    #[test]
    fn reads_colors() {
        assert_eq!(kde_color("61,174,233"), Some(0x3daee9));
        assert_eq!(kde_color("#3daee9"), Some(0x3daee9));
        assert_eq!(kde_color("300,0,0"), None);
        assert_eq!(parse_portal_accent("(<(0.23921568691730499, 0.68235296010971069, 0.91372549533843994)>,)"), Some(0x3daee9));
        assert_eq!(parse_portal_accent("(<(-1.0, -1.0, -1.0)>,)"), None);
        let ini = parse_ini("[General]\nfont[$e]=Noto Sans,10\n[Colors:Header][Inactive]\nBackgroundNormal=1,2,3\n");
        assert_eq!(ini["General"]["font"], "Noto Sans,10");
        assert_eq!(ini["Colors:Header][Inactive"]["BackgroundNormal"], "1,2,3");
    }
}
