//! The UI language. The original has no picker: FatControler.Awake takes the locale from the first line of the installed
//! Assets/Text/crusader.txt (enUS, deDE, ...; Steam's game language decides which language depot put it there), and
//! Translate reads that file. Ours: Options > Player Settings > Language (settings.cfg NativeLanguage, a locale code),
//! by default the install's. The game's texts come from that column of strings.tsv (hud.rs `Ui::text_of`, English per
//! key where it has none). Native strings come from de.tsv and pl.tsv. SHC_LANG overrides the saved choice for one run.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// (picked locale, "" = the install's; the texts' locales, strings.tsv's columns: the first is the install's).
static LOCALE: Mutex<(String, Vec<String>)> = Mutex::new((String::new(), Vec::new()));

/// The native UI falls back to English for other game locales.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
enum UiLanguage {
    English,
    German,
    Polish,
}

static LANGUAGE: AtomicU8 = AtomicU8::new(UiLanguage::English as u8);

impl UiLanguage {
    fn current() -> Self {
        match LANGUAGE.load(Relaxed) {
            code if code == Self::German as u8 => Self::German,
            code if code == Self::Polish as u8 => Self::Polish,
            _ => Self::English,
        }
    }
}

/// Scan once at startup. A language download restarts the viewer.
static VOICES: OnceLock<HashMap<&'static str, std::path::PathBuf>> = OnceLock::new();

pub fn voice_folder() -> Option<&'static std::path::Path> {
    let code = match UiLanguage::current() {
        UiLanguage::Polish => "plPL",
        UiLanguage::German => "deDE",
        UiLanguage::English => return None,
    };
    VOICES.get_or_init(|| {
        let game = crate::paths::game();
        OURS.into_iter().filter(|&locale| locale != "enUS").filter_map(|locale| {
            let folder = crate::setup::speech_in(&crate::setup::pack_dir(locale), locale)
                .or_else(|| crate::setup::speech_in(&game, locale))?;
            Some((locale, folder))
        }).collect()
    }).get(code).map(|p| p.as_path())
}

/// The languages the Options list offers first: ours (English, German, Polish) in this order; the game's other columns after.
pub const OURS: [&str; 3] = ["enUS", "deDE", "plPL"];

/// At start (hud.rs `Ui::load`): the texts' locales, the saved pick (or SHC_LANG).
pub fn init(langs: &[String]) {
    let pick = std::env::var("SHC_LANG").ok().filter(|v| !v.is_empty()).or_else(|| crate::menu::opt_text("NativeLanguage")).unwrap_or_default();
    *LOCALE.lock().unwrap() = (pick, langs.to_vec());
    update();
}
/// Options > Language picked `code` (the caller saves settings.cfg).
pub fn set(code: &str) {
    LOCALE.lock().unwrap().0 = code.to_string();
    update();
}
fn update() {
    let language = match steam(&locale()) {
        "german" => UiLanguage::German,
        "polish" => UiLanguage::Polish,
        _ => UiLanguage::English,
    };
    LANGUAGE.store(language as u8, Relaxed);
}

/// The locale in use: the picked one, else the install's, else enUS.
pub fn locale() -> String {
    let l = LOCALE.lock().unwrap();
    let found = [Some(&l.0), l.1.first()].into_iter().flatten().find(|s| !s.is_empty()).cloned();
    found.unwrap_or_else(|| "enUS".into())
}
/// The Options list: English, German, Polish (ours are translated), then the game's other languages.
pub fn choices() -> Vec<String> {
    let mut v: Vec<String> = OURS.map(String::from).into();
    for l in &LOCALE.lock().unwrap().1 { if !v.iter().any(|c| c.eq_ignore_ascii_case(l)) { v.push(l.clone()); } }
    v
}
/// The game's own texts have this language (else they stay in the install's).
pub fn has_texts(code: &str) -> bool { LOCALE.lock().unwrap().1.iter().any(|l| l.eq_ignore_ascii_case(code)) }
pub fn german() -> bool { UiLanguage::current() == UiLanguage::German }
/// A locale's name in its own language (the Options list).
pub fn name(code: &str) -> &str {
    match code.to_ascii_lowercase().as_str() {
        "enus" => "English", "dede" => "Deutsch", "frfr" => "Français", "eses" => "Español", "itit" => "Italiano", "plpl" => "Polski",
        "ruru" => "Русский", "ptbr" => "Português", "cscz" => "Čeština", "trtr" => "Türkçe", "huhu" => "Magyar", _ => code,
    }
}

/// Steam language name for a locale code.
pub fn steam(code: &str) -> &str {
    match code.to_ascii_lowercase().as_str() {
        "dede" => "german", "frfr" => "french", "eses" => "spanish", "itit" => "italian", "plpl" => "polish",
        "ruru" => "russian", "ptbr" => "brazilian", "cscz" => "czech", "trtr" => "turkish", "huhu" => "hungarian",
        _ => "english",
    }
}

type Table = HashMap<&'static str, &'static str>;

fn translations(language: UiLanguage) -> Option<&'static Table> {
    static GERMAN: OnceLock<Table> = OnceLock::new();
    static POLISH: OnceLock<Table> = OnceLock::new();
    let (table, data) = match language {
        UiLanguage::German => (&GERMAN, include_str!("de.tsv")),
        UiLanguage::Polish => (&POLISH, include_str!("pl.tsv")),
        UiLanguage::English => return None,
    };
    Some(table.get_or_init(|| data.lines().filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('\t')).collect()))
}

pub fn tr(s: &str) -> &str {
    translations(UiLanguage::current()).and_then(|table| table.get(s).copied()).unwrap_or(s)
}

/// `tr` of a text with `{}` holes, filled in order: tr("Version {} is available.", [v]).
pub fn trf(s: &str, args: &[&dyn std::fmt::Display]) -> String { fill(tr(s), args) }
fn fill(s: &str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = String::new();
    let mut parts = s.split("{}");
    out.push_str(parts.next().unwrap_or(""));
    for (k, p) in parts.enumerate() {
        if let Some(a) = args.get(k) { out.push_str(&a.to_string()); }
        out.push_str(p);
    }
    out
}

/// Validate the raw rows before collecting them into a map can hide duplicate keys.
#[test]
fn translation_tables() {
    for (file, data) in [("de.tsv", include_str!("de.tsv")), ("pl.tsv", include_str!("pl.tsv"))] {
        let mut seen = std::collections::HashSet::new();
        for (i, row) in data.lines().enumerate() {
            if row.starts_with('#') || row.is_empty() { continue; }
            let at = format!("{file}:{}", i + 1);
            let (en, value) = row.split_once('\t').unwrap_or_else(|| panic!("{at}: no tab"));
            assert!(!en.trim().is_empty() && !value.trim().is_empty() && !value.contains('\t'), "{at}: {row}");
            assert_eq!(en.matches("{}").count(), value.matches("{}").count(), "{at}: {en}");
            assert!(seen.insert(en), "{at}: repeated key {en}");
        }
    }
    let de = translations(UiLanguage::German).unwrap();
    let pl = translations(UiLanguage::Polish).unwrap();
    for key in de.keys() { assert!(pl.contains_key(key), "pl.tsv: missing {key}"); }
    for key in pl.keys() { assert!(de.contains_key(key), "de.tsv: missing {key}"); }
    for a in &crate::achievements::LIST {
        assert!(pl.contains_key(a.title) && pl.contains_key(a.text), "pl.tsv: incomplete achievement {}", a.title);
    }
    assert_eq!(de["Back"], "Zurück");
    assert_eq!(fill(de["Version {} is available."], &[&"0.23.0"]), "Version 0.23.0 ist verfügbar.");
    assert_eq!(name("deDE"), "Deutsch");
    assert_eq!(pl["Back"], "Wstecz");
    assert_eq!(fill(pl["{}: {} points ({} min on the hill)"], &[&"Krótka", &300, &5]), "Krótka: 300 pkt (5 min na wzgórzu)");
    for (code, table, title, download) in [
        ("plPL", pl, "Pakiet językowy · Polski", "Pobierz ze Steam"),
        ("deDE", de, "Sprachpaket · Deutsch", "Von Steam herunterladen"),
    ] {
        assert_eq!(fill(table["Language pack · {}"], &[&name(code)]), title);
        assert_eq!(table["Download from Steam"], download);
    }
    assert_eq!(steam("plPL"), "polish");
    assert_eq!(name("plPL"), "Polski");
}
