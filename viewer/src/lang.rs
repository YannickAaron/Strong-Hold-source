//! The UI language. The original has no picker: FatControler.Awake takes the locale from the first line of the installed
//! Assets/Text/crusader.txt (enUS, deDE, ...; Steam's game language decides which language depot put it there), and
//! Translate reads that file. Ours: Options > Player Settings > Language (settings.cfg NativeLanguage, a locale code),
//! by default the install's. The game's texts come from that column of strings.tsv (hud.rs `Ui::text_of`, English per
//! key where it has none); the app's own English texts from `de.tsv` (English \t German). SHC_LANG=deDE wins for a run
//! (shots, tests) and is not saved.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};

/// (picked locale, "" = the install's; the texts' locales, strings.tsv's columns: the first is the install's).
static LOCALE: Mutex<(String, Vec<String>)> = Mutex::new((String::new(), Vec::new()));
static GERMAN: AtomicBool = AtomicBool::new(false);

/// The languages the Options list offers first: ours (English, German) in this order; the game's other columns after.
pub const OURS: [&str; 2] = ["enUS", "deDE"];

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
fn update() { GERMAN.store(locale().to_ascii_lowercase().starts_with("de"), Relaxed); }

/// The locale in use: the picked one, else the install's, else enUS.
pub fn locale() -> String {
    let l = LOCALE.lock().unwrap();
    let found = [Some(&l.0), l.1.first()].into_iter().flatten().find(|s| !s.is_empty()).cloned();
    found.unwrap_or_else(|| "enUS".into())
}
/// The Options list: English, German (ours are translated), then the game's other languages.
pub fn choices() -> Vec<String> {
    let mut v: Vec<String> = OURS.map(String::from).into();
    for l in &LOCALE.lock().unwrap().1 { if !v.iter().any(|c| c.eq_ignore_ascii_case(l)) { v.push(l.clone()); } }
    v
}
/// The game's own texts have this language (else they stay in the install's).
pub fn has_texts(code: &str) -> bool { LOCALE.lock().unwrap().1.iter().any(|l| l.eq_ignore_ascii_case(code)) }
pub fn german() -> bool { GERMAN.load(Relaxed) }

/// A locale's name in its own language (the Options list).
pub fn name(code: &str) -> &str {
    match code.to_ascii_lowercase().as_str() {
        "enus" => "English", "dede" => "Deutsch", "frfr" => "Français", "eses" => "Español", "itit" => "Italiano", "plpl" => "Polski",
        "ruru" => "Русский", "ptbr" => "Português", "cscz" => "Čeština", "trtr" => "Türkçe", "huhu" => "Magyar", _ => code,
    }
}

/// The Steam language name DepotDownloader's `-language` takes for `code` (the app's locale code); unknown = english.
/// The game's only language-specific files are its texts (`Assets/Text/crusader.txt`) and help pages: the voice is
/// English only in every depot.
pub fn steam(code: &str) -> &str {
    match code.to_ascii_lowercase().as_str() {
        "dede" => "german", "frfr" => "french", "eses" => "spanish", "itit" => "italian", "plpl" => "polish",
        "ruru" => "russian", "ptbr" => "brazilian", "cscz" => "czech", "trtr" => "turkish", "huhu" => "hungarian",
        _ => "english",
    }
}

fn de() -> &'static HashMap<&'static str, &'static str> {
    static M: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    M.get_or_init(|| include_str!("de.tsv").lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('\t')).collect())
}

/// One of the app's own English texts in the language in use: its German (de.tsv) when German is on and it has one,
/// else as it is. The draw helpers call it (hud.rs `Ui::text`, the paragraph wrappers), so a plain literal needs nothing.
pub fn tr(s: &str) -> &str {
    if !german() { return s; }
    de().get(s).copied().unwrap_or(s)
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

/// de.tsv: two columns, no empty side, every `{}` count kept, no key twice.
#[test]
fn de_table() {
    let mut seen = std::collections::HashSet::new();
    for l in include_str!("de.tsv").lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let (en, de) = l.split_once('\t').unwrap_or_else(|| panic!("no tab: {l}"));
        assert!(!en.is_empty() && !de.is_empty() && !de.contains('\t'), "{l}");
        assert_eq!(en.matches("{}").count(), de.matches("{}").count(), "{l}");
        assert!(seen.insert(en), "twice: {en}");
    }
    // the language is process-wide: the table itself, not `set`, so parallel tests keep English
    assert_eq!(de()["Back"], "Zurück");
    assert_eq!(fill(de()["Version {} is available."], &[&"0.23.0"]), "Version 0.23.0 ist verfügbar.");
    assert_eq!(name("deDE"), "Deutsch");
}
