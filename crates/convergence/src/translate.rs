//! Machine translation of a language file with DeepL
//! (https://www.deepl.com/pro-api; the free plan's 500,000 characters a
//! month cover dozens of languages: one uses about 10,000).
//!
//! Only texts still identical to English are sent, so corrections made by
//! hand are never overwritten. Texts go in batches with a pause in between,
//! and the file is saved after each batch: an interrupted run keeps what it
//! got, and the next one resumes. `{placeholders}` travel as XML tags DeepL
//! leaves alone; a translation whose placeholders still don't match English
//! stays English. A file started from Settings carries
//! `[meta] translated_by = "pending"`; only those are (re)translated, and
//! "DeepL" replaces it when done, so hand-made files are never touched.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use eframe::egui;
use serde::Deserialize;

use crate::state::UiEvent;

/// `[translation]` in config.toml.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Service {
    /// DeepL API key ("…:fx" for the free plan).
    pub key: Option<String>,
    /// Server, if not the one the key belongs to (tests, proxies).
    pub url: Option<String>,
    /// Pause between two requests, in seconds.
    pub pause: f32,
}

impl Default for Service {
    fn default() -> Self {
        Service { key: None, url: None, pause: 1.0 }
    }
}

impl Service {
    fn key(&self) -> Option<&str> {
        self.key.as_deref().map(str::trim).filter(|k| !k.is_empty())
    }

    /// Free-plan keys end with ":fx" and have their own server.
    fn endpoint(&self) -> String {
        match (&self.url, self.key()) {
            (Some(url), _) => format!("{}/v2/translate", url.trim_end_matches('/')),
            (None, Some(k)) if !k.ends_with(":fx") => "https://api.deepl.com/v2/translate".into(),
            _ => "https://api-free.deepl.com/v2/translate".into(),
        }
    }
}

/// DeepL's name for a language it translates into, or `None` (that language
/// is translated by hand). From DeepL's list of target languages.
pub fn deepl_target(code: &str) -> Option<&'static str> {
    Some(match code {
        "ar" => "AR",
        "bg" => "BG",
        "cs" => "CS",
        "da" => "DA",
        "de" => "DE",
        "el" => "EL",
        "es" => "ES",
        "et" => "ET",
        "fi" => "FI",
        "fr" => "FR",
        "hu" => "HU",
        "id" => "ID",
        "it" => "IT",
        "ja" => "JA",
        "ko" => "KO",
        "lt" => "LT",
        "lv" => "LV",
        "nb" => "NB",
        "nl" => "NL",
        "pl" => "PL",
        "pt" => "PT-PT",
        "ro" => "RO",
        "ru" => "RU",
        "sk" => "SK",
        "sl" => "SL",
        "sv" => "SV",
        "tr" => "TR",
        "uk" => "UK",
        "zh" => "ZH",
        _ => return None,
    })
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    pub translated: usize,
    /// Left in English: placeholders lost, or the server gave nothing back.
    pub kept: usize,
}

/// Per request: DeepL takes up to 50 texts (and 128 KiB).
const BATCH_TEXTS: usize = 50;
const BATCH_CHARS: usize = 5000;
/// Tells DeepL what the texts are (not billed).
const CONTEXT: &str = "Short user-interface texts of a TV home screen driven with a game controller \
                       (buttons, menu entries, status messages). A and B are controller buttons.";
/// A busy server (HTTP 429) or a network hiccup: wait, then try again.
const RETRIES: u32 = 5;
const RETRY_WAIT: Duration = Duration::from_secs(30);

/// Languages being translated: (texts done, texts to do).
static RUNNING: Mutex<Option<HashMap<String, (usize, usize)>>> = Mutex::new(None);

pub fn progress(code: &str) -> Option<(usize, usize)> {
    RUNNING.lock().unwrap().as_ref()?.get(code).copied()
}

pub fn any_running() -> bool {
    RUNNING.lock().unwrap().as_ref().is_some_and(|m| !m.is_empty())
}

fn set_progress(code: &str, value: Option<(usize, usize)>) {
    let mut guard = RUNNING.lock().unwrap();
    let map = guard.get_or_insert_with(HashMap::new);
    match value {
        Some(v) => map.insert(code.to_string(), v),
        None => map.remove(code),
    };
}

/// Translate `path` (language `code`) in the background; the UI gets
/// [`UiEvent::Translated`] at the end. False if already running.
pub fn start(service: &Service, code: &str, path: PathBuf, tx: Sender<UiEvent>, ctx: egui::Context) -> bool {
    if progress(code).is_some() {
        return false;
    }
    set_progress(code, Some((0, 0)));
    let (service, code) = (service.clone(), code.to_string());
    thread::spawn(move || {
        let result = run(&service, &code, &path, |done, all| {
            set_progress(&code, Some((done, all)));
            ctx.request_repaint();
        });
        set_progress(&code, None);
        let _ = tx.send(UiEvent::Translated { code, result });
        ctx.request_repaint();
    });
    true
}

/// One text of the file: where it is, and its English original.
struct Text {
    /// Path of tables down to the value, e.g. ["menu", "web_tiles", "one"].
    path: Vec<String>,
    english: String,
}

fn run(service: &Service, code: &str, path: &Path, mut on_progress: impl FnMut(usize, usize)) -> Result<Summary, String> {
    let original = fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut doc: toml_edit::DocumentMut = original.parse().map_err(|e| format!("{}: {e}", path.display()))?;
    let target = deepl_target(code).ok_or_else(|| tr!("translate.unsupported"))?;
    if service.key().is_none() && service.url.is_none() {
        return Err(tr!("translate.no_key"));
    }
    let english = crate::i18n::english();
    let todo = untranslated(&doc, &english);
    let all = todo.len();
    on_progress(0, all);

    let mut summary = Summary { translated: 0, kept: 0 };
    let mut done = 0;
    for batch in batches(&todo) {
        let sources: Vec<&str> = batch.iter().map(|t| t.english.as_str()).collect();
        if done > 0 {
            thread::sleep(Duration::from_secs_f32(service.pause.max(0.0)));
        }
        let results = request_with_retries(service, target, &sources)?;
        for (text, result) in batch.iter().zip(results) {
            match result.filter(|r| same_placeholders(&text.english, r)) {
                Some(r) => {
                    set(&mut doc, &text.path, &r);
                    summary.translated += 1;
                }
                None => summary.kept += 1,
            }
        }
        done += batch.len();
        save(path, &doc.to_string())?;
        on_progress(done, all);
    }
    doc["meta"]["translated_by"] = toml_edit::value("DeepL");
    save(path, &doc.to_string())?;
    Ok(summary)
}

/// Texts of `doc` still identical to English (the `[meta]` table aside).
fn untranslated(doc: &toml_edit::DocumentMut, english: &HashMap<String, String>) -> Vec<Text> {
    fn walk(prefix: &mut Vec<String>, table: &dyn toml_edit::TableLike, english: &HashMap<String, String>, out: &mut Vec<Text>) {
        for (k, v) in table.iter() {
            prefix.push(k.to_string());
            if let Some(s) = v.as_str() {
                if english.get(&prefix.join(".")).is_some_and(|en| en == s) {
                    out.push(Text { path: prefix.clone(), english: s.to_string() });
                }
            } else if let Some(t) = v.as_table_like() {
                // Sub-tables and `{ one = …, other = … }` alike.
                walk(prefix, t, english, out);
            }
            prefix.pop();
        }
    }
    let mut out = Vec::new();
    for (k, v) in doc.iter().filter(|(k, _)| *k != "meta") {
        if let Some(t) = v.as_table_like() {
            walk(&mut vec![k.to_string()], t, english, &mut out);
        }
    }
    out
}

/// Write `value` at `path`, keeping the formatting around it.
fn set(doc: &mut toml_edit::DocumentMut, path: &[String], value: &str) {
    let Some((last, tables)) = path.split_last() else { return };
    let mut item: &mut dyn toml_edit::TableLike = doc.as_table_mut();
    for name in tables {
        let Some(next) = item.get_mut(name).and_then(|i| i.as_table_like_mut()) else { return };
        item = next;
    }
    if let Some(slot) = item.get_mut(last) {
        // Inline-table members are `Value`s, others `Item`s: keep the kind.
        let decor = slot.as_value().map(|v| v.decor().clone());
        let mut new = toml_edit::Value::from(value);
        if let Some(d) = decor {
            *new.decor_mut() = d;
        }
        *slot = toml_edit::Item::Value(new);
    }
}

fn batches(texts: &[Text]) -> Vec<&[Text]> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut size = 0;
    for (i, t) in texts.iter().enumerate() {
        if i > start && (size + t.english.len() > BATCH_CHARS || i - start >= BATCH_TEXTS) {
            out.push(&texts[start..i]);
            start = i;
            size = 0;
        }
        size += t.english.len();
    }
    if start < texts.len() {
        out.push(&texts[start..]);
    }
    out
}

fn placeholders(s: &str) -> BTreeSet<&str> {
    s.split('{').skip(1).filter_map(|p| p.split_once('}').map(|(name, _)| name)).collect()
}

fn same_placeholders(english: &str, translated: &str) -> bool {
    !translated.trim().is_empty() && placeholders(english) == placeholders(translated)
}

fn save(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, text).and_then(|_| fs::rename(&tmp, path)).map_err(|e| format!("{}: {e}", path.display()))
}

enum Failure {
    /// Worth another try later (busy server, network).
    Again(String),
    /// The server said no (no key, language not offered…).
    Refused(String),
}

fn request_with_retries(service: &Service, target: &str, texts: &[&str]) -> Result<Vec<Option<String>>, String> {
    let mut tries = 0;
    loop {
        match request(service, target, texts) {
            Ok(r) => return Ok(r),
            Err(Failure::Refused(e)) => return Err(e),
            Err(Failure::Again(e)) if tries >= RETRIES => return Err(e),
            Err(Failure::Again(_)) => {
                tries += 1;
                thread::sleep(RETRY_WAIT);
            }
        }
    }
}

/// `{name}` → `<x n="name"/>` (DeepL keeps XML tags in place), the rest
/// escaped as XML text.
fn to_xml(text: &str) -> String {
    let escaped = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut out = String::new();
    let mut rest = escaped.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        match rest.find('}') {
            Some(close) if close > 1 => {
                out.push_str(&format!("<x n=\"{}\"/>", &rest[1..close]));
                rest = &rest[close + 1..];
            }
            // "{}" or a lone "{": plain text.
            _ => {
                out.push('{');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Back from DeepL: tags → `{name}`, entities → characters. `None` if the
/// reply holds markup this didn't send.
fn from_xml(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let close = rest[open..].find('>')? + open;
        let tag = rest[open + 1..close].trim_end_matches('/').trim();
        let name = tag.strip_prefix('x')?.trim().strip_prefix("n=")?.trim_matches(['"', '\'']);
        out.push_str(&format!("{{{name}}}"));
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    Some(out.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
}

/// A value for a curl config file (`-K`): double-quoted, `\\` and `"`
/// escaped, line breaks written as escapes.
fn curl_quote(value: &str) -> String {
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// POST /v2/translate with a batch of texts.
fn request(service: &Service, target: &str, texts: &[&str]) -> Result<Vec<Option<String>>, Failure> {
    let xml: Vec<String> = texts.iter().map(|t| to_xml(t)).collect();
    let body = serde_json::json!({
        "text": xml,
        "source_lang": "EN",
        "target_lang": target,
        "tag_handling": "xml",
        "context": CONTEXT,
        // Informal, like the built-in French and Spanish ("tu", "tú").
        "formality": "prefer_less",
    });
    // Key and body stay off the command line (anyone can read it in `ps`)
    // and off the disk: curl reads them as options from stdin.
    let mut options = format!("url = {}\ndata-binary = {}\n", curl_quote(&service.endpoint()), curl_quote(&body.to_string()));
    if let Some(key) = service.key() {
        options.push_str(&format!("header = {}\n", curl_quote(&format!("Authorization: DeepL-Auth-Key {key}"))));
    }
    let result = (|| {
        let mut child = Command::new("curl")
            .args(["-sS", "--max-time", "120", "-A", "convergence-tv-shell", "-X", "POST"])
            .args(["-H", "Content-Type: application/json", "-w", "\n%{http_code}", "-K", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Failure::Refused(tr!("ext.err.no_program", program = "curl", error = e)))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(options.as_bytes());
        } // stdin closed here: curl starts
        child.wait_with_output().map_err(|e| Failure::Again(e.to_string()))
    })();
    let out = result?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(Failure::Again(tr!("ext.err.network", error = err.trim().trim_start_matches("curl: "))));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (reply, status) = text.rsplit_once('\n').unwrap_or(("", text.as_ref()));
    parse_reply(status.trim(), reply, texts.len())
}

fn parse_reply(status: &str, reply: &str, count: usize) -> Result<Vec<Option<String>>, Failure> {
    #[derive(Deserialize)]
    struct Item {
        text: String,
    }
    #[derive(Deserialize)]
    struct Reply {
        translations: Option<Vec<Item>>,
        message: Option<String>,
    }
    let parsed: Option<Reply> = serde_json::from_str(reply).ok();
    let message = || parsed.as_ref().and_then(|r| r.message.clone()).unwrap_or_else(|| format!("HTTP {status}"));
    match status {
        "200" => {}
        "403" => return Err(Failure::Refused(tr!("translate.bad_key"))),
        "456" => return Err(Failure::Refused(tr!("translate.quota"))),
        "429" | "500" | "502" | "503" | "504" | "529" => return Err(Failure::Again(message())),
        _ => return Err(Failure::Refused(message())),
    }
    let items = parsed.and_then(|r| r.translations).ok_or_else(|| Failure::Refused(tr!("translate.bad_reply")))?;
    if items.len() != count {
        return Err(Failure::Refused(tr!("translate.bad_reply")));
    }
    Ok(items.into_iter().map(|i| from_xml(&i.text)).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untranslated_texts_and_writing_back() {
        let english: HashMap<String, String> = [
            ("home.title", "Home"),
            ("home.empty", "No apps configured."),
            ("home.updates.one", "Update"),
            ("home.updates.other", "{n} updates"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        let text = "[meta]\nname = \"Deutsch\"\n\n[home]\ntitle = \"Startseite\"   # done by hand\nempty = \"No apps configured.\"\nupdates = { one = \"Update\", other = \"{n} updates\" }\n";
        let mut doc: toml_edit::DocumentMut = text.parse().unwrap();
        let todo = untranslated(&doc, &english);
        let paths: Vec<String> = todo.iter().map(|t| t.path.join(".")).collect();
        assert_eq!(paths, ["home.empty", "home.updates.one", "home.updates.other"], "hand-made text left alone");
        set(&mut doc, &todo[0].path, "Keine Apps eingerichtet.");
        set(&mut doc, &todo[2].path, "{n} Aktualisierungen");
        let out = doc.to_string();
        assert!(out.contains("empty = \"Keine Apps eingerichtet.\"\n"), "{out}");
        assert!(out.contains("other = \"{n} Aktualisierungen\" }"), "{out}");
        assert!(out.contains("# done by hand"), "comments kept");
        let lang = crate::i18n::Language::parse("de", &out).unwrap();
        assert_eq!(lang.name, "Deutsch");
    }

    #[test]
    fn batches_and_placeholders() {
        let t = |s: &str| Text { path: vec![], english: s.to_string() };
        let texts: Vec<Text> = (0..10).map(|_| t(&"x".repeat(400))).collect();
        let sizes: Vec<usize> = batches(&texts).iter().map(|b| b.len()).collect();
        assert_eq!(sizes, [10], "under 5000 characters");
        let many: Vec<Text> = (0..120).map(|_| t("Back")).collect();
        let sizes: Vec<usize> = batches(&many).iter().map(|b| b.len()).collect();
        assert_eq!(sizes, [50, 50, 20], "at most 50 texts");
        assert!(same_placeholders("Can't open {name}: {error}", "{name} kann nicht geöffnet werden: {error}"));
        assert!(!same_placeholders("Can't open {name}: {error}", "{Name} kann nicht geöffnet werden: {Fehler}"));
        assert!(!same_placeholders("Home", " "));
    }

    #[test]
    fn placeholders_travel_as_tags() {
        let sent = to_xml("Can't open {name}: “{program}” & <more> {}");
        assert_eq!(sent, "Can't open <x n=\"name\"/>: “<x n=\"program\"/>” &amp; &lt;more&gt; {}");
        let back = from_xml("<x n=\"name\" /> kann „<x n=\"program\"/>“ &amp; &lt;mehr&gt; nicht öffnen").unwrap();
        assert_eq!(back, "{name} kann „{program}“ & <mehr> nicht öffnen");
        assert_eq!(from_xml("<b>fett</b>"), None, "markup we didn't send");
        assert_eq!(curl_quote(r#"{"a":"b\"c"}"#), r#""{\"a\":\"b\\\"c\"}""#);
    }

    #[test]
    fn server_replies() {
        let reply = r#"{"translations":[{"detected_source_language":"EN","text":"Hallo"},{"text":"<x n=\"n\"/> Welt"}]}"#;
        let ok = parse_reply("200", reply, 2).ok().unwrap();
        assert_eq!(ok, [Some("Hallo".to_string()), Some("{n} Welt".to_string())]);
        assert!(matches!(parse_reply("403", r#"{"message":"Forbidden"}"#, 1), Err(Failure::Refused(_))));
        assert!(matches!(parse_reply("456", "{}", 1), Err(Failure::Refused(_))));
        assert!(matches!(parse_reply("429", r#"{"message":"Too many requests"}"#, 1), Err(Failure::Again(e)) if e.contains("Too many")));
        assert!(matches!(parse_reply("200", r#"{"translations":[{"text":"one"}]}"#, 2), Err(Failure::Refused(_))));
        assert_eq!(deepl_target("pt"), Some("PT-PT"));
        assert_eq!(deepl_target("eu"), None);
        let free = Service { key: Some("abc:fx".into()), ..Default::default() };
        assert_eq!(free.endpoint(), "https://api-free.deepl.com/v2/translate");
        let pro = Service { key: Some("abc".into()), ..Default::default() };
        assert_eq!(pro.endpoint(), "https://api.deepl.com/v2/translate");
    }
}
