//! Translations.
//!
//! Every text shown on screen (except names: apps, extensions, sites…) is a
//! key looked up here, e.g. `tr!("home.empty")` or
//! `tr!("ext.installed_count", n = 3, names = list)`.
//!
//! Languages are TOML files (`locales/<code>.toml`): a `[meta]` table, then
//! keys grouped in tables. `{name}` is replaced by the argument of that name;
//! a `{ one = "…", other = "…" }` table picks the form for the argument `n`.
//! English, French and Spanish are built in; dropping a file in
//! `~/.config/convergence/locales/` adds a language (or overrides a built-in
//! one) without recompiling. Missing keys fall back to English.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

/// Built-in languages, English first (the default and the fallback).
const BUILT_IN: [(&str, &str); 3] = [
    ("en", include_str!("../locales/en.toml")),
    ("fr", include_str!("../locales/fr.toml")),
    ("es", include_str!("../locales/es.toml")),
];
pub const DEFAULT: &str = "en";

/// Languages offered by Settings › Language › Add: (code, own name). Only
/// scripts the interface font draws (Latin, Greek, Cyrillic), left to right.
pub const CANDIDATES: &[(&str, &str)] = &[
    ("de", "Deutsch"),
    ("it", "Italiano"),
    ("pt", "Português"),
    ("nl", "Nederlands"),
    ("ca", "Català"),
    ("eu", "Euskara"),
    ("gl", "Galego"),
    ("br", "Brezhoneg"),
    ("oc", "Occitan"),
    ("da", "Dansk"),
    ("sv", "Svenska"),
    ("nb", "Norsk bokmål"),
    ("fi", "Suomi"),
    ("is", "Íslenska"),
    ("pl", "Polski"),
    ("cs", "Čeština"),
    ("sk", "Slovenčina"),
    ("sl", "Slovenščina"),
    ("hr", "Hrvatski"),
    ("ro", "Română"),
    ("hu", "Magyar"),
    ("lt", "Lietuvių"),
    ("lv", "Latviešu"),
    ("et", "Eesti"),
    ("el", "Ελληνικά"),
    ("ru", "Русский"),
    ("uk", "Українська"),
    ("bg", "Български"),
    ("sr", "Српски"),
    ("tr", "Türkçe"),
    ("id", "Bahasa Indonesia"),
    ("vi", "Tiếng Việt"),
    ("sw", "Kiswahili"),
];

#[derive(Debug, Clone)]
pub struct Language {
    pub code: String,
    /// In the language itself ("Français"), for the language menu.
    pub name: String,
    /// "0-1": 0 and 1 take the singular (French); otherwise only 1 does.
    plural_zero: bool,
    /// `[meta] translated_by = "pending"`: a machine translation Convergence
    /// started and hasn't finished (files written by hand never have it).
    translation_pending: bool,
    strings: HashMap<String, String>,
}

impl Language {
    pub fn parse(code: &str, text: &str) -> Result<Language, String> {
        let table: toml::Table = text.parse().map_err(|e: toml::de::Error| e.to_string())?;
        let meta = table.get("meta").and_then(|m| m.as_table());
        let get = |k: &str| meta.and_then(|m| m.get(k)).and_then(|v| v.as_str()).map(str::to_string);
        let mut strings = HashMap::new();
        flatten("", &table, &mut strings);
        strings.retain(|k, _| !k.starts_with("meta."));
        Ok(Language {
            code: code.to_string(),
            name: get("name").unwrap_or_else(|| code.to_string()),
            plural_zero: get("plural").as_deref() == Some("0-1"),
            translation_pending: get("translated_by").as_deref() == Some("pending"),
            strings,
        })
    }

    #[cfg(test)]
    fn keys(&self) -> impl Iterator<Item = &String> {
        self.strings.keys()
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.strings.get(key).map(String::as_str)
    }

    /// How much of `self` (English) `other` translates.
    fn progress_of(&self, other: &Language) -> (usize, usize) {
        let done = self.strings.iter().filter(|(k, v)| other.get(k).is_some_and(|t| t != *v)).count();
        (done, self.strings.len())
    }
}

fn flatten(prefix: &str, table: &toml::Table, out: &mut HashMap<String, String>) {
    for (k, v) in table {
        let key = if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") };
        match v {
            toml::Value::String(s) => {
                out.insert(key, s.clone());
            }
            toml::Value::Table(t) => flatten(&key, t, out),
            _ => {}
        }
    }
}

struct State {
    /// Where user languages live (`~/.config/convergence/locales`).
    user_dir: Option<PathBuf>,
    current: Arc<Language>,
    fallback: Arc<Language>,
    available: Vec<Arc<Language>>,
}

static STATE: RwLock<Option<State>> = RwLock::new(None);

/// Load the built-in languages and those in `user_dir`, and use `code`;
/// returns problems with user files (shown as warnings).
pub fn init(user_dir: Option<&Path>, code: &str) -> Vec<String> {
    let (state, warnings) = load(user_dir, code);
    *STATE.write().unwrap() = Some(state);
    warnings
}

fn load(user_dir: Option<&Path>, code: &str) -> (State, Vec<String>) {
    let mut warnings = Vec::new();
    let mut langs: Vec<Language> =
        BUILT_IN.iter().map(|(c, text)| Language::parse(c, text).expect("built-in language")).collect();
    if let Some(dir) = user_dir {
        let mut files: Vec<_> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
        files.sort();
        for path in files.into_iter().filter(|p| p.extension().is_some_and(|e| e == "toml")) {
            let Some(code) = path.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
            match fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| Language::parse(&code, &t)) {
                // A user file for a built-in language completes / overrides it.
                Ok(lang) => match langs.iter_mut().find(|l| l.code == code) {
                    Some(base) => {
                        base.strings.extend(lang.strings);
                        if lang.name != code {
                            base.name = lang.name;
                        }
                    }
                    None => langs.push(lang),
                },
                Err(e) => warnings.push(format!("{} : {e}", path.display())),
            }
        }
    }
    let available: Vec<Arc<Language>> = langs.into_iter().map(Arc::new).collect();
    let fallback = available[0].clone();
    let current = available.iter().find(|l| l.code == code).cloned().unwrap_or_else(|| fallback.clone());
    (State { user_dir: user_dir.map(Path::to_path_buf), current, fallback, available }, warnings)
}

impl State {
    fn select(&mut self, code: &str) -> bool {
        match self.available.iter().find(|l| l.code == code) {
            Some(l) => {
                self.current = l.clone();
                true
            }
            None => false,
        }
    }

    fn translate(&self, key: &str, args: &[(&str, String)]) -> String {
        let n: Option<i64> = args.iter().find(|(k, _)| *k == "n").and_then(|(_, v)| v.parse().ok());
        let lookup = |lang: &Language| -> Option<String> {
            if let Some(s) = lang.get(key) {
                return Some(s.to_string());
            }
            let n = n?;
            let one = n == 1 || (lang.plural_zero && n == 0);
            lang.get(&format!("{key}.{}", if one { "one" } else { "other" })).map(str::to_string)
        };
        let mut text = lookup(&self.current).or_else(|| lookup(&self.fallback)).unwrap_or_else(|| key.to_string());
        for (name, value) in args {
            text = text.replace(&format!("{{{name}}}"), value);
        }
        text
    }
}

fn ensure_init() {
    if STATE.read().unwrap().is_none() {
        init(None, DEFAULT);
    }
}

/// Read the language files again (one may have been edited meanwhile),
/// keeping the language in use. Returns problems with user files.
pub fn reload() -> Vec<String> {
    ensure_init();
    let (dir, code) = {
        let st = STATE.read().unwrap();
        let st = st.as_ref().unwrap();
        (st.user_dir.clone(), st.current.code.clone())
    };
    init(dir.as_deref(), &code)
}

/// Start a new language: `<user dir>/<code>.toml`, a copy of the English
/// texts to translate in place (until then they show in English).
/// `machine`: marked for machine translation, which the caller starts.
pub fn add_language(code: &str, name: &str, machine: bool) -> Result<PathBuf, String> {
    ensure_init();
    let dir = STATE.read().unwrap().as_ref().unwrap().user_dir.clone().ok_or("no locales folder")?;
    let path = dir.join(format!("{code}.toml"));
    if path.exists() {
        return Err(format!("{}: already exists", path.display()));
    }
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    fs::write(&path, template(name, machine)).map_err(|e| format!("{}: {e}", path.display()))?;
    reload();
    Ok(path)
}

/// The English file, renamed, with a header for whoever translates it.
fn template(name: &str, machine: bool) -> String {
    let english = BUILT_IN[0].1;
    let body = &english[english.find("\n[meta]\n").map_or(0, |i| i + 1)..];
    let pending = if machine { "translated_by = \"pending\"   # machine translation under way (Convergence updates it)\n" } else { "" };
    let body = body.replacen(
        "[meta]\nname = \"English\"\n",
        &format!("[meta]\nname = {name:?}\n{pending}# plural = \"0-1\"   # uncomment if 0 takes the singular, as in French\n"),
        1,
    );
    format!(
        "# Convergence — {name}. Started from English in Settings › Language.\n\
         #\n\
         # Translate the texts between quotes, then reopen Settings › Language: the\n\
         # change shows at once, with how much is translated.\n\
         #   - {{name}}, {{n}}…: values filled in by the program. Keep them (in any order).\n\
         #   - {{ one = \"…\", other = \"…\" }}: singular and plural, chosen by {{n}}.\n\
         #   - A text left in English, or deleted, shows in English.\n\
         # Names (apps, extensions, sites) are never translated.\n\n{body}"
    )
}

/// Every English text, by key (what machine translation starts from).
pub fn english() -> HashMap<String, String> {
    Language::parse(DEFAULT, BUILT_IN[0].1).map(|l| l.strings).unwrap_or_default()
}

/// File of a language whose machine translation was started from Settings
/// and not finished (stopped: no key, offline…).
pub fn awaiting_translation(code: &str) -> Option<PathBuf> {
    ensure_init();
    let st = STATE.read().unwrap();
    let st = st.as_ref().unwrap();
    let lang = st.available.iter().find(|l| l.code == code)?;
    if is_built_in(code) || !lang.translation_pending {
        return None;
    }
    let path = st.user_dir.as_ref()?.join(format!("{code}.toml"));
    path.exists().then_some(path)
}

/// For a language added as a file: (texts translated, texts in all), a
/// text counting as translated once it differs from English.
pub fn progress(code: &str) -> Option<(usize, usize)> {
    ensure_init();
    let st = STATE.read().unwrap();
    let st = st.as_ref().unwrap();
    let lang = st.available.iter().find(|l| l.code == code)?;
    Some(st.fallback.progress_of(lang))
}

/// Switch language; false if unknown.
pub fn set(code: &str) -> bool {
    ensure_init();
    STATE.write().unwrap().as_mut().unwrap().select(code)
}

pub fn current() -> String {
    ensure_init();
    STATE.read().unwrap().as_ref().unwrap().current.code.clone()
}

/// (code, native name) of every language, built-in ones first.
pub fn available() -> Vec<(String, String)> {
    ensure_init();
    STATE.read().unwrap().as_ref().unwrap().available.iter().map(|l| (l.code.clone(), l.name.clone())).collect()
}

/// Shipped with the program (a user file may still complete it).
pub fn is_built_in(code: &str) -> bool {
    BUILT_IN.iter().any(|(c, _)| *c == code)
}

/// Text for `key` in the current language.
pub fn t(key: &str) -> String {
    tf(key, &[])
}

/// Text for `key` with `{name}` placeholders filled; an argument `n`
/// selects the plural form of `{ one, other }` keys.
pub fn tf(key: &str, args: &[(&str, String)]) -> String {
    ensure_init();
    STATE.read().unwrap().as_ref().unwrap().translate(key, args)
}

/// `tr!("key")` or `tr!("key", name = value, …)` (values: anything `Display`).
#[macro_export]
macro_rules! tr {
    ($key:expr) => {
        $crate::i18n::t($key)
    };
    ($key:expr, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::tf($key, &[$((stringify!($name), $value.to_string())),+])
    };
}

// ── words built from several keys ──────────────────────────────────────

/// "Thursday, December 3" — the date in the header.
pub fn date(time: &convergence_core::clock::LocalTime) -> String {
    const DAYS: [&str; 7] = ["sunday", "monday", "tuesday", "wednesday", "thursday", "friday", "saturday"];
    const MONTHS: [&str; 12] = [
        "january", "february", "march", "april", "may", "june", "july", "august", "september", "october",
        "november", "december",
    ];
    let weekday = t(&format!("date.weekday.{}", DAYS[(time.weekday % 7) as usize]));
    let month = t(&format!("date.month.{}", MONTHS[(time.month.clamp(1, 12) - 1) as usize]));
    tf("date.format", &[("weekday", weekday), ("day", time.day.to_string()), ("month", month)])
}

/// A tile of config.toml that cannot be used, and why.
pub fn app_error(e: &convergence_core::apps::AppError) -> String {
    use convergence_core::apps::Problem;
    let problem = match &e.problem {
        Problem::NameRequired => t("config.problem.name_required"),
        Problem::EmptyCommand => t("config.problem.empty_command"),
        Problem::WebAppUrl(v) => tf("config.problem.webapp_url", &[("value", v.clone())]),
        Problem::InvalidUrl(v) => tf("config.problem.invalid_url", &[("value", v.clone())]),
        Problem::UnknownKind(v) => tf("config.problem.unknown_kind", &[("value", v.clone())]),
        Problem::UnknownIcon(v) => tf("config.problem.unknown_icon", &[("value", v.clone())]),
        Problem::UnknownColor(v) => tf("config.problem.unknown_color", &[("value", v.clone())]),
        Problem::UnknownController(v) => tf("config.problem.unknown_controller", &[("value", v.clone())]),
        Problem::UnknownBack(v) => tf("config.problem.unknown_back", &[("value", v.clone())]),
        Problem::ExtensionsNotAllowed => t("config.problem.extensions"),
    };
    tf("config.bad_tile", &[("name", e.app.clone()), ("problem", problem)])
}

pub fn launch_error(e: &convergence_core::launch::LaunchError) -> String {
    use convergence_core::launch::LaunchError;
    t(match e {
        LaunchError::NoBrowser => "launch.no_browser",
        LaunchError::EmptyCommand => "launch.empty_command",
        LaunchError::NotAProgram => "launch.not_a_program",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn placeholders(s: &str) -> BTreeSet<String> {
        s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(name, _)| name.to_string())).collect()
    }

    /// Every built-in language has exactly English's keys, with the same
    /// placeholders (plural forms may differ: some languages need only one).
    #[test]
    fn built_in_languages_are_complete() {
        let langs: Vec<Language> = BUILT_IN.iter().map(|(c, t)| Language::parse(c, t).unwrap()).collect();
        let base = |k: &str| k.trim_end_matches(".one").trim_end_matches(".other").to_string();
        let en = &langs[0];
        let en_keys: BTreeSet<String> = en.keys().map(|k| base(k)).collect();
        for lang in &langs[1..] {
            assert_ne!(lang.name, lang.code, "{}: [meta] name", lang.code);
            let keys: BTreeSet<String> = lang.keys().map(|k| base(k)).collect();
            let missing: Vec<_> = en_keys.difference(&keys).collect();
            let extra: Vec<_> = keys.difference(&en_keys).collect();
            assert!(missing.is_empty() && extra.is_empty(), "{}: missing {missing:?}, unknown {extra:?}", lang.code);
            for (k, v) in &lang.strings {
                let en_text = en.get(k).or_else(|| en.get(&format!("{}.other", base(k)))).unwrap_or_default();
                let mut want = placeholders(en_text);
                let mut got = placeholders(v);
                // A singular form may spell the number out ("un", "una").
                if k.ends_with(".one") {
                    want.remove("n");
                    got.remove("n");
                }
                assert_eq!(got, want, "{}: placeholders of {k}", lang.code);
            }
        }
    }

    #[test]
    fn lookup_plural_fallback_and_user_files() {
        let dir = std::env::temp_dir().join(format!("convergence-i18n-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("xx.toml"),
            "[meta]\nname = \"Test\"\nplural = \"0-1\"\n[test]\nhello = \"Salut {who}\"\ncount = { one = \"{n} truc\", other = \"{n} trucs\" }\n",
        )
        .unwrap();
        fs::write(dir.join("fr.toml"), "[meta]\nname = \"Français\"\n[settings]\ntitle = \"Réglages\"\n").unwrap();
        fs::write(dir.join("broken.toml"), "= nope").unwrap();
        let (mut st, warnings) = load(Some(&dir), "xx");
        assert_eq!(warnings.len(), 1, "broken file reported");
        let codes: Vec<&str> = st.available.iter().map(|l| l.code.as_str()).collect();
        assert_eq!(codes, ["en", "fr", "es", "xx"]);
        let t = |st: &State, k: &str, args: &[(&str, String)]| st.translate(k, args);
        assert_eq!(t(&st, "test.hello", &[("who", "toi".into())]), "Salut toi");
        assert_eq!(t(&st, "test.count", &[("n", "0".into())]), "0 truc", "0 is singular in this language");
        assert_eq!(t(&st, "test.count", &[("n", "2".into())]), "2 trucs");
        assert_eq!(t(&st, "settings.title", &[]), "Settings", "missing key: English");
        assert_eq!(t(&st, "no.such.key", &[]), "no.such.key");
        assert!(st.select("fr"));
        assert_eq!(t(&st, "settings.title", &[]), "Réglages", "user file overrides a built-in key");
        assert_eq!(t(&st, "home.empty", &[]), Language::parse("fr", BUILT_IN[1].1).unwrap().get("home.empty").unwrap());
        assert!(!st.select("zz"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn new_language_template() {
        let text = template("Deutsch", true);
        let de = Language::parse("de", &text).expect("template parses");
        assert!(de.translation_pending, "marked for machine translation");
        let by_hand = Language::parse("eu", &template("Euskara", false)).unwrap();
        assert!(!by_hand.translation_pending);
        let en = Language::parse("en", BUILT_IN[0].1).unwrap();
        assert_eq!(de.name, "Deutsch");
        assert_eq!(de.strings, en.strings, "every English text, ready to translate");
        assert_eq!(en.progress_of(&de).0, 0);
        let fr = Language::parse("fr", BUILT_IN[1].1).unwrap();
        let (done, all) = en.progress_of(&fr);
        assert!(done * 10 > all * 9, "French nearly all differs: {done}/{all}");
        let mut codes: Vec<&str> = CANDIDATES.iter().map(|(c, _)| *c).collect();
        codes.sort();
        codes.dedup();
        assert_eq!(codes.len(), CANDIDATES.len(), "no duplicates");
        assert!(!codes.iter().any(|c| is_built_in(c)));
    }
}
