//! Unpacked Chromium extensions in `~/.local/share/convergence/extensions/`:
//! listing what is installed, searching the Chrome Web Store by name, and
//! installing / updating on request (Settings screen).
//!
//! Two origins are supported:
//! - **Chrome Web Store** (`webstore = "<32-letter id>"`): the store's own
//!   update service gives the latest version and its `.crx` package;
//! - **GitHub releases** (`github = "owner/repo"`): the latest release's zip.
//!
//! Downloads use the system `curl` and `unzip` (no HTTP/TLS stack in the
//! binary). An update is staged next to the current version and swapped in
//! only once it is complete and has a valid manifest, so a failed download
//! never breaks the installed extension. Each installed folder keeps its
//! origin in `.convergence-source.json`, so extensions added from the
//! Settings screen can be updated later without touching the config.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

/// File in each extension folder recording where it came from.
const SOURCE_FILE: &str = ".convergence-source.json";
/// Chromium version announced to the Web Store update service.
const PROD_VERSION: &str = "140.0.0.0";

/// Where an extension comes from (`[[extension]]` in the config, or saved
/// next to an extension added from the Settings screen).
#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Source {
    /// Folder name under the extensions dir, as used in tiles' `extensions = [...]`.
    pub id: String,
    /// Display name; defaults to the manifest's name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Chrome Web Store extension id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webstore: Option<String>,
    /// GitHub repository publishing releases, "owner/repo".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<String>,
    /// GitHub: end of the release file name to pick (e.g. ".chromium.zip");
    /// by default a `.zip` mentioning "chrom", else the first `.zip`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
}

impl Source {
    pub fn webstore(id: &str, name: &str, store_id: &str) -> Source {
        Source { id: id.into(), name: Some(name.into()), webstore: Some(store_id.into()), github: None, asset: None }
    }

    pub fn github(id: &str, name: Option<&str>, repo: &str, asset: Option<&str>) -> Source {
        Source {
            id: id.into(),
            name: name.map(Into::into),
            webstore: None,
            github: Some(repo.into()),
            asset: asset.map(Into::into),
        }
    }

    /// Short description of the origin, for the UI.
    pub fn origin(&self) -> String {
        match (&self.webstore, &self.github) {
            (Some(_), _) => "Chrome Web Store".into(),
            (None, Some(repo)) => format!("GitHub {repo}"),
            (None, None) => tr!("ext.unknown_source"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub name: String,
    pub version: String,
}

/// One extension known to the Settings screen.
#[derive(Debug, Clone)]
pub struct Extension {
    pub id: String,
    pub source: Option<Source>,
    pub installed: Option<Installed>,
}

impl Extension {
    /// The manifest's name once installed (store listings are often long
    /// "Name - tagline" titles), else the source's, else the folder name.
    pub fn display_name(&self) -> String {
        self.installed
            .as_ref()
            .map(|i| i.name.clone())
            .or_else(|| self.source.as_ref().and_then(|s| s.name.clone()))
            .unwrap_or_else(|| self.id.clone())
    }
}

/// A Chrome Web Store search result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub store_id: String,
    pub name: String,
    pub description: String,
    /// Who publishes it: the verified site shown in the results at first,
    /// replaced by the name from the detail page ([`publisher`]) once known.
    pub publisher: Option<String>,
}

impl SearchResult {
    pub fn source(&self) -> Source {
        // The store id is the folder name: unique, and stable across renames.
        Source::webstore(&self.store_id, &self.name, &self.store_id)
    }
}

/// What the user typed in the "add an extension" field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserInput {
    /// A link or id: install it directly.
    Source(Source),
    /// Anything else: search the Chrome Web Store by name.
    Search(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Version to compare with the installed manifest (leading "v" removed).
    pub version: String,
    pub url: String,
    /// Expected download size in bytes, 0 if unknown.
    pub size: u64,
}

impl Release {
    pub fn is_newer_than(&self, installed: Option<&Installed>) -> bool {
        installed.map_or(true, |i| i.version != self.version)
    }
}

/// Extensions from the config first (in order), then every other folder
/// holding a `manifest.json`, by id. Sources of the latter are read from
/// the folder's `.convergence-source.json`, if any.
pub fn scan(dir: &Path, sources: &[Source]) -> Vec<Extension> {
    let mut out: Vec<Extension> = sources
        .iter()
        .map(|s| Extension { id: s.id.clone(), source: Some(s.clone()), installed: read_manifest(&dir.join(&s.id)) })
        .collect();
    let mut others: Vec<Extension> = installed_ids(dir)
        .into_iter()
        .filter(|id| !sources.iter().any(|s| &s.id == id))
        .filter_map(|id| {
            let path = dir.join(&id);
            let installed = read_manifest(&path)?;
            Some(Extension { source: read_source(&path), installed: Some(installed), id })
        })
        .collect();
    others.sort_by(|a, b| a.id.cmp(&b.id));
    out.extend(others);
    out
}

/// Folders of `dir` that contain an extension (`manifest.json`), sorted.
pub fn installed_ids(dir: &Path) -> Vec<String> {
    let mut ids: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|id| !id.starts_with('.') && dir.join(id).join("manifest.json").is_file())
        .collect();
    ids.sort();
    ids
}

fn read_source(dir: &Path) -> Option<Source> {
    serde_json::from_str(&fs::read_to_string(dir.join(SOURCE_FILE)).ok()?).ok()
}

#[derive(Deserialize)]
struct Manifest {
    name: String,
    version: String,
    default_locale: Option<String>,
}

/// Name and version from `manifest.json`, resolving `__MSG_key__` names
/// through `_locales/<default_locale>/messages.json`.
pub fn read_manifest(dir: &Path) -> Option<Installed> {
    let m: Manifest = serde_json::from_str(&fs::read_to_string(dir.join("manifest.json")).ok()?).ok()?;
    let name = match m.name.strip_prefix("__MSG_").and_then(|k| k.strip_suffix("__")) {
        Some(key) => {
            let locale = m.default_locale.as_deref().unwrap_or("en");
            localized(dir, locale, key).unwrap_or_else(|| m.name.clone())
        }
        None => m.name.clone(),
    };
    Some(Installed { name, version: m.version })
}

fn localized(dir: &Path, locale: &str, key: &str) -> Option<String> {
    let text = fs::read_to_string(dir.join("_locales").join(locale).join("messages.json")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    // Message keys are case-insensitive.
    let (_, entry) = v.as_object()?.iter().find(|(k, _)| k.eq_ignore_ascii_case(key))?;
    entry.get("message")?.as_str().map(str::to_owned)
}

/// Turn what the user typed into a source (a Chrome Web Store link or id,
/// a GitHub "owner/repo" or repository link) or a name to search for.
pub fn parse_user_input(input: &str) -> Result<UserInput, String> {
    let s = input.trim().trim_end_matches('/');
    if s.is_empty() {
        return Err(tr!("ext_add.empty"));
    }
    let is_store_id = |t: &str| t.len() == 32 && t.bytes().all(|b| (b'a'..=b'p').contains(&b));
    // Web Store links end with (or contain) the 32-letter id.
    if let Some(id) = s.split(['/', '?', '#', '&', '=']).find(|t| is_store_id(t)) {
        return Ok(UserInput::Source(Source { id: id.into(), name: None, webstore: Some(id.into()), github: None, asset: None }));
    }
    let path = s
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("www.")
        .trim_start_matches("github.com/");
    let mut parts = path.split('/');
    if let (Some(owner), Some(repo)) = (parts.next(), parts.next()) {
        let ok = |t: &str| !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
        if ok(owner) && ok(repo) && !owner.contains('.') {
            let id = convergence_core::apps::slugify(repo);
            return Ok(UserInput::Source(Source::github(&id, None, &format!("{owner}/{repo}"), None)));
        }
    }
    if s.contains("://") || s.contains('/') {
        return Err(tr!("ext_add.bad_link"));
    }
    Ok(UserInput::Search(s.to_string()))
}

/// Search the Chrome Web Store by name (network; call from a worker thread).
///
/// There is no public search API: this reads the store's server-rendered
/// search page. If Google changes its markup, it fails with a clear message
/// and links / ids keep working.
/// A store page, fetched like a browser would (the store serves pages only).
fn store_page(url: &str) -> Result<String, String> {
    let page = curl(&[
        "-A",
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36",
        "-H",
        &format!("Accept-Language: {},en;q=0.8", crate::i18n::current()),
        url,
    ])?;
    Ok(String::from_utf8_lossy(&page).into_owned())
}

/// Publisher name, from the extension's detail page (the search page only
/// shows verified publishers' sites). `None`: the store gives no name.
pub fn publisher(store_id: &str) -> Result<Option<String>, String> {
    let html = store_page(&format!("https://chromewebstore.google.com/detail/{store_id}?hl=fr"))?;
    Ok(parse_publisher(&html))
}

fn parse_publisher(html: &str) -> Option<String> {
    // 1. The "Développeur" block names registered traders (company or person),
    //    before their address and contact links.
    let labels = ["Site Web", "E-mail", "Téléphone", "Website", "Email", "Phone"];
    for heading in [">Développeur</div>", ">Developer</div>"] {
        let Some(i) = html.find(heading) else { continue };
        let block = &html[i + heading.len()..];
        let block = &block[..block.find("</li>").unwrap_or(block.len())];
        let first = block
            .split('<')
            .filter_map(|t| t.split_once('>').map(|(_, text)| text.trim()))
            .find(|t| !t.is_empty());
        if let Some(name) = first.map(|t| unescape(t).trim_matches(['`', ' ']).to_string()) {
            if !name.is_empty() && !name.contains('@') && !labels.contains(&name.as_str()) {
                return Some(name);
            }
        }
    }
    // 2. The page data: the developer's contact e-mail, then their display
    //    name four fields later: ["dev@ajay.app",null,null,null,null,"Ajay",…
    const GAP: &str = "\",null,null,null,null,\"";
    let mut rest = html;
    while let Some(i) = rest.find(GAP) {
        let before = &rest[..i];
        let after = &rest[i + GAP.len()..];
        rest = after;
        let email = before.rsplit('"').next().unwrap_or_default();
        if !email.contains('@') || !before[..before.len() - email.len()].ends_with("[\"") {
            continue;
        }
        let Some(end) = after.find('"') else { break };
        if let Ok(name) = serde_json::from_str::<String>(&format!("\"{}\"", &after[..end])) {
            if !name.trim().is_empty() {
                return Some(name.trim().to_string());
            }
        }
    }
    None
}

pub fn search(query: &str) -> Result<Vec<SearchResult>, String> {
    // Names and descriptions in the user's language.
    let url = |lang: &str| format!("https://chromewebstore.google.com/search/{}?hl={lang}", percent_encode(query));
    let html = store_page(&url(&crate::i18n::current()))?;
    let results = parse_search(&html);
    if results.is_empty() {
        // Nothing found, or a page this parser no longer understands? The
        // French page's wording is known: ask it.
        let fr = store_page(&url("fr"))?;
        if !fr.contains("data-item-id") && !fr.contains("Aucun résultat") {
            return Err(tr!("ext_add.store_changed"));
        }
    }
    Ok(results)
}

const MAX_RESULTS: usize = 10;

fn parse_search(html: &str) -> Vec<SearchResult> {
    let mut out: Vec<SearchResult> = Vec::new();
    for block in html.split("data-item-id=\"").skip(1) {
        let Some(id) = block.get(..32).filter(|t| t.bytes().all(|b| (b'a'..=b'p').contains(&b))) else { continue };
        if out.iter().any(|r| r.store_id == id) {
            continue;
        }
        // Name: the result's <h2>.
        let Some(name) = block
            .split("<h2")
            .nth(1)
            .and_then(|t| t.split_once('>'))
            .and_then(|(_, t)| t.split("</h2>").next())
            .map(|t| unescape(&strip_tags(t)))
            .filter(|t| !t.trim().is_empty())
        else {
            continue;
        };
        // The result link is "described by" the publisher line, the rating and
        // the description, in that order.
        let described: Vec<&str> = block
            .split("aria-describedby=\"")
            .nth(1)
            .and_then(|t| t.split('"').next())
            .map(|ids| ids.split_whitespace().collect())
            .unwrap_or_default();
        let element = |id: &str| -> Option<&str> {
            let t = block.split(&format!("id=\"{id}\"")).nth(1)?;
            Some(t.split_once('>')?.1)
        };
        let description = described
            .last()
            .and_then(|last| element(last))
            .and_then(|t| t.split('<').next())
            .map(unescape)
            .unwrap_or_default();
        // Publisher line: a verified publisher's site ("sponsor.ajay.app/"),
        // next to badges like "Sélection" (no dot, no match).
        let publisher = (described.len() > 1)
            .then(|| described.first().and_then(|first| element(first)))
            .flatten()
            .and_then(|t| {
                let line = &t[..t.find("</p>").unwrap_or(t.len())];
                line.split('<')
                    .filter_map(|x| x.split_once('>').map(|(_, text)| text.trim()))
                    .find(|x| x.contains('.') && !x.contains(' '))
                    .map(|x| x.trim_start_matches("https://").trim_end_matches('/').to_string())
            });
        out.push(SearchResult {
            store_id: id.into(),
            name: name.trim().into(),
            description: description.trim().into(),
            publisher,
        });
        if out.len() == MAX_RESULTS {
            break;
        }
    }
    out
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

/// HTML entities found in store pages: named basics and numeric ones.
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|&e| e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            _ => entity
                .strip_prefix("#x")
                .or_else(|| entity.strip_prefix("#X"))
                .and_then(|h| u32::from_str_radix(h, 16).ok())
                .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Latest version of `src` (network; call from a worker thread).
pub fn latest(src: &Source) -> Result<Release, String> {
    if let Some(id) = &src.webstore {
        let url = format!(
            "https://clients2.google.com/service/update2/crx?response=updatecheck&acceptformat=crx3\
             &prodversion={PROD_VERSION}&x=id%3D{id}%26v%3D0.0.0.0%26uc"
        );
        return parse_webstore(&curl(&[&url])?);
    }
    if let Some(repo) = &src.github {
        let url = format!("https://api.github.com/repos/{repo}/releases/latest");
        let body = curl(&["-H", "Accept: application/vnd.github+json", &url])?;
        return parse_release(&body, src.asset.as_deref());
    }
    Err(tr!("ext.no_source_status"))
}

/// `<updatecheck codebase="…" version="…" size="…"/>` from the store's reply.
fn parse_webstore(body: &[u8]) -> Result<Release, String> {
    let xml = String::from_utf8_lossy(body);
    let tag = xml
        .split("<updatecheck")
        .nth(1)
        .and_then(|t| t.split('>').next())
        .ok_or_else(|| tr!("ext.err.store_reply"))?;
    let attr = |name: &str| {
        tag.split(&format!("{name}=\"")).nth(1).and_then(|v| v.split('"').next()).map(|v| v.replace("&amp;", "&"))
    };
    if attr("status").as_deref() != Some("ok") {
        return Err(tr!("ext.err.not_on_store", status = attr("status").unwrap_or_default()));
    }
    Ok(Release {
        version: attr("version").ok_or_else(|| tr!("ext.err.no_version"))?,
        url: attr("codebase").ok_or_else(|| tr!("ext.err.no_download"))?,
        size: attr("size").and_then(|s| s.parse().ok()).unwrap_or(0),
    })
}

fn parse_release(body: &[u8], asset_suffix: Option<&str>) -> Result<Release, String> {
    #[derive(Deserialize)]
    struct Asset {
        name: String,
        size: u64,
        browser_download_url: String,
    }
    #[derive(Deserialize)]
    struct Rel {
        tag_name: String,
        assets: Vec<Asset>,
    }
    let r: Rel = serde_json::from_slice(body).map_err(|e| tr!("ext.err.github_reply", error = e))?;
    let pick = |f: &dyn Fn(&Asset) -> bool| r.assets.iter().position(f);
    let index = match asset_suffix {
        Some(suffix) => pick(&|a| a.name.ends_with(suffix)),
        None => pick(&|a| a.name.ends_with(".zip") && a.name.to_lowercase().contains("chrom"))
            .or_else(|| pick(&|a| a.name.ends_with(".zip"))),
    }
    .ok_or_else(|| tr!("ext.err.no_asset", version = r.tag_name))?;
    let a = &r.assets[index];
    let version = r.tag_name.strip_prefix('v').unwrap_or(&r.tag_name).to_string();
    Ok(Release { version, url: a.browser_download_url.clone(), size: a.size })
}

/// Download `rel` and install it as `dir/<src.id>`, replacing any previous
/// version, and remember `src` next to it. Network; call from a worker thread.
pub fn install(dir: &Path, src: &Source, rel: &Release) -> Result<Installed, String> {
    let id = src.id.as_str();
    if id.is_empty() || id.contains('/') || id.starts_with('.') {
        return Err(tr!("ext.err.bad_id", id = id));
    }
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let package = dir.join(format!(".download-{id}"));
    let staging = dir.join(format!(".staging-{id}"));
    let old = dir.join(format!(".old-{id}"));
    let target = dir.join(id);
    let cleanup = |paths: &[&PathBuf]| {
        for p in paths {
            let _ = fs::remove_file(p);
            let _ = fs::remove_dir_all(p);
        }
    };
    cleanup(&[&package, &staging, &old]);

    let result = (|| {
        curl(&["-o", &package.to_string_lossy(), &rel.url])?;
        let got = fs::metadata(&package).map(|m| m.len()).unwrap_or(0);
        if rel.size != 0 && got != rel.size {
            return Err(tr!("ext.err.incomplete", got = got, size = rel.size));
        }
        let out = Command::new("unzip")
            .args(["-q", "-o"])
            .arg(&package)
            .arg("-d")
            .arg(&staging)
            .output()
            .map_err(|e| tr!("ext.err.no_program", program = "unzip", error = e))?;
        // A .crx is a zip with a header in front: unzip warns (code 1) but extracts.
        if !matches!(out.status.code(), Some(0) | Some(1)) {
            return Err(tr!("ext.err.bad_archive", error = String::from_utf8_lossy(&out.stderr).trim()));
        }
        // Some archives wrap everything in a single top folder.
        let root = single_subdir(&staging).filter(|_| !staging.join("manifest.json").exists()).unwrap_or(staging.clone());
        let installed = read_manifest(&root).ok_or_else(|| tr!("ext.err.no_manifest"))?;
        // Store signatures: Chromium refuses to load an unpacked folder containing them.
        let _ = fs::remove_dir_all(root.join("_metadata"));
        let json = serde_json::to_string_pretty(src).map_err(|e| e.to_string())?;
        fs::write(root.join(SOURCE_FILE), json).map_err(|e| format!("{SOURCE_FILE}: {e}"))?;

        if target.exists() {
            fs::rename(&target, &old).map_err(|e| format!("{}: {e}", target.display()))?;
        }
        if let Err(e) = fs::rename(&root, &target) {
            let _ = fs::rename(&old, &target); // put the previous version back
            return Err(format!("{}: {e}", target.display()));
        }
        Ok(installed)
    })();
    cleanup(&[&package, &staging, &old]);
    result
}

fn single_subdir(dir: &Path) -> Option<PathBuf> {
    let mut entries = fs::read_dir(dir).ok()?.flatten();
    let first = entries.next()?;
    (entries.next().is_none() && first.path().is_dir()).then(|| first.path())
}

pub(crate) fn curl(args: &[&str]) -> Result<Vec<u8>, String> {
    let out = Command::new("curl")
        .args(["-sSfL", "--max-time", "120", "-A", "convergence-tv-shell"])
        .args(args)
        .output()
        .map_err(|e| tr!("ext.err.no_program", program = "curl", error = e))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(tr!("ext.err.network", error = err.trim().trim_start_matches("curl: ")));
    }
    Ok(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("convergence-ext-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn gh(id: &str, name: Option<&str>) -> Source {
        Source::github(id, name, "o/r", Some(".zip"))
    }

    #[test]
    fn manifest_name_is_localized() {
        let d = tmp("manifest");
        fs::create_dir_all(d.join("_locales/en")).unwrap();
        fs::write(
            d.join("manifest.json"),
            r#"{"name":"__MSG_extName__","version":"2026.1.2","default_locale":"en","manifest_version":3}"#,
        )
        .unwrap();
        fs::write(d.join("_locales/en/messages.json"), r#"{"extName":{"message":"uBlock Origin Lite"}}"#).unwrap();
        assert_eq!(
            read_manifest(&d),
            Some(Installed { name: "uBlock Origin Lite".into(), version: "2026.1.2".into() })
        );
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn scan_lists_config_then_folders_with_saved_sources() {
        let d = tmp("scan");
        for (id, v) in [("zeta", "1"), ("alpha", "2")] {
            fs::create_dir_all(d.join(id)).unwrap();
            fs::write(d.join(id).join("manifest.json"), format!(r#"{{"name":"{id}","version":"{v}"}}"#)).unwrap();
        }
        let saved = Source::webstore("alpha", "Alpha", "abcdefghijklmnopabcdefghijklmnop");
        fs::write(d.join("alpha").join(SOURCE_FILE), serde_json::to_string(&saved).unwrap()).unwrap();
        fs::create_dir_all(d.join(".staging-x")).unwrap();
        fs::create_dir_all(d.join("not-an-extension")).unwrap();
        let list = scan(&d, &[gh("zeta", Some("Zeta!")), gh("absent", None)]);
        let ids: Vec<_> = list.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["zeta", "absent", "alpha"]);
        assert_eq!(list[0].display_name(), "zeta", "installed: the manifest's name");
        assert_eq!(list[1].display_name(), "absent", "not installed, no name: the id");
        let pending = Extension { id: "x".into(), source: Some(gh("x", Some("Listed name"))), installed: None };
        assert_eq!(pending.display_name(), "Listed name", "not installed: the source's name");
        assert!(list[1].installed.is_none());
        assert_eq!(list[2].source.as_ref(), Some(&saved));
        assert_eq!(installed_ids(&d), ["alpha", "zeta"]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn github_release_picks_matching_asset() {
        let body = br#"{"tag_name":"v2026.1127.1828","assets":[
            {"name":"x.firefox.xpi","size":1,"browser_download_url":"https://f"},
            {"name":"x.edge.zip","size":5,"browser_download_url":"https://e"},
            {"name":"x.chromium.zip","size":9,"browser_download_url":"https://c"}]}"#;
        let r = parse_release(body, Some(".chromium.zip")).unwrap();
        assert_eq!(r, Release { version: "2026.1127.1828".into(), url: "https://c".into(), size: 9 });
        assert_eq!(parse_release(body, None).unwrap().url, "https://c", "prefers a chrom* zip");
        assert!(parse_release(body, Some(".safari.zip")).is_err());
        let old = Installed { name: "x".into(), version: "2026.1101.0000".into() };
        assert!(r.is_newer_than(Some(&old)));
        assert!(r.is_newer_than(None));
        let same = Installed { name: "x".into(), version: "2026.1127.1828".into() };
        assert!(!r.is_newer_than(Some(&same)));
    }

    #[test]
    fn webstore_update_reply() {
        let ok = br#"<?xml version="1.0"?><gupdate><app appid="x" status="ok"><updatecheck codebase="https://dl/x.crx?a=1&amp;b=2" hash_sha256="h" size="1234" status="ok" version="5.6.7"/></app></gupdate>"#;
        let r = parse_webstore(ok).unwrap();
        assert_eq!(r, Release { version: "5.6.7".into(), url: "https://dl/x.crx?a=1&b=2".into(), size: 1234 });
        let missing = br#"<gupdate><app appid="x" status="ok"><updatecheck status="noupdate"/></app></gupdate>"#;
        assert!(parse_webstore(missing).is_err());
    }

    #[test]
    fn user_input_forms() {
        let id = "mnjggcdmjocbbbhaepdhchncahnbgone";
        for s in [
            id.to_string(),
            format!("https://chromewebstore.google.com/detail/sponsorblock-for-youtube/{id}"),
            format!("https://chrome.google.com/webstore/detail/{id}?hl=fr"),
        ] {
            let Ok(UserInput::Source(src)) = parse_user_input(&s) else { panic!("{s}") };
            assert_eq!(src.webstore.as_deref(), Some(id), "{s}");
            assert_eq!(src.id, id);
        }
        for s in ["darkreader/darkreader", "https://github.com/darkreader/darkreader/"] {
            let Ok(UserInput::Source(src)) = parse_user_input(s) else { panic!("{s}") };
            assert_eq!(src.github.as_deref(), Some("darkreader/darkreader"));
            assert_eq!(src.id, "darkreader");
        }
        assert_eq!(parse_user_input("  dark reader ").unwrap(), UserInput::Search("dark reader".into()));
        assert_eq!(parse_user_input("SponsorBlock").unwrap(), UserInput::Search("SponsorBlock".into()));
        assert!(parse_user_input("").is_err());
        assert!(parse_user_input("example.com/page").is_err(), "unknown links are not searched");
        assert!(parse_user_input("https://example.com").is_err());
    }

    #[test]
    fn search_page_parsing() {
        let html = r#"<h1>Résultats</h1>
            <div data-item-id="mnjggcdmjocbbbhaepdhchncahnbgone"><a href="./detail/x/mnjggcdmjocbbbhaepdhchncahnbgone"
              aria-labelledby="i5" aria-describedby="i6 i7 i8"></a><div id="i5"><h2 class="c">SponsorBlock pour YouTube - Supprime les publicit&eacute;s</h2></div>
              <p id="i6"><svg></svg></p><span id="i7">4,6</span><div id="i8">Ignorez les sponsors &amp; rappels d&#39;interaction</div></div>
            <div data-item-id="mnjggcdmjocbbbhaepdhchncahnbgone">duplicate</div>
            <div data-item-id="not-an-id-at-all-xxxxxxxxxxxxxxx"><h2>Bad</h2></div>
            <div data-item-id="gebbhagfogifgggkldgodflihgfeippi"><a aria-describedby="i9"></a><h2><b>Return</b> YouTube Dislike</h2><p id="i9">Dislikes</p></div>"#;
        let r = parse_search(html);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].store_id, "mnjggcdmjocbbbhaepdhchncahnbgone");
        assert_eq!(r[0].name, "SponsorBlock pour YouTube - Supprime les publicit&eacute;s", "unknown entity kept");
        assert_eq!(r[0].description, "Ignorez les sponsors & rappels d'interaction");
        assert_eq!(r[1].name, "Return YouTube Dislike", "inner tags stripped");
        assert_eq!(r[1].source().webstore.as_deref(), Some("gebbhagfogifgggkldgodflihgfeippi"));
        assert_eq!(r[0].publisher, None, "no verified site");
        let verified = r#"<div data-item-id="mnjggcdmjocbbbhaepdhchncahnbgone"><a aria-describedby="i6 i7 i8"></a><h2>SB</h2>
            <p class="rQHEi" id="i6"><svg aria-label="x"><path d="M1"/></svg><span class="a">sponsor.ajay.app/</span><svg></svg><span class="b">Sélection</span></p>
            <span id="i7">4,5</span><p id="i8">Skip</p></div>"#;
        assert_eq!(parse_search(verified)[0].publisher.as_deref(), Some("sponsor.ajay.app"));
        assert_eq!(unescape("a &#x27;b&#39; &lt;c&gt; & d"), "a 'b' <c> & d");
        assert_eq!(percent_encode("dark reader/é"), "dark%20reader%2F%C3%A9");
    }

    #[test]
    fn publisher_from_detail_page() {
        // Registered trader: name first, before the address and contact links.
        let trader = r#"<li class="MqICNe"><div class="QDHp8e">Développeur</div><div><div class="yyjN4">Creststone Advisory LLC`</div>
            <div>30 N Gould St</div><a href="https://x"><svg><path d="M1"/></svg> Site Web</a></div></li>
            ["support@x.app",null,null,null,null,"Other",null]"#;
        assert_eq!(parse_publisher(trader).as_deref(), Some("Creststone Advisory LLC"));
        // No trader name: the display name next to the contact e-mail.
        let data = r#"<li><div class="QDHp8e">Développeur</div><div><a href="https://sponsor.ajay.app/"><svg></svg> Site Web</a>
            <a href="mailto:dev@ajay.app"> E-mail </a><div>dev@ajay.app</div></div></li>
            "1.0",["Deutsch"],"x",null,["dev@ajay.app",null,null,null,null,"Ajay \u00e9",null,null]"#;
        assert_eq!(parse_publisher(data).as_deref(), Some("Ajay é"));
        // Only an e-mail: no name.
        let none = r#"<li><div class="QDHp8e">Développeur</div><div><a> E-mail </a><div>someone@gmail.com</div></div></li>"#;
        assert_eq!(parse_publisher(none), None);
    }

    /// Network: `cargo test -p convergence -- --ignored online`
    #[test]
    #[ignore]
    fn online_latest_versions_and_search() {
        let ubol = Source::github("ublock-origin-lite", None, "uBlockOrigin/uBOL-home", Some(".chromium.zip"));
        let r = latest(&ubol).unwrap();
        eprintln!("{r:?}");
        assert!(r.url.ends_with(".chromium.zip") && r.size > 0);
        let sponsorblock = Source::webstore("sponsorblock", "SponsorBlock", "mnjggcdmjocbbbhaepdhchncahnbgone");
        let r = latest(&sponsorblock).unwrap();
        eprintln!("{r:?}");
        assert!(!r.version.is_empty() && r.url.starts_with("https://"));
        let found = search("sponsorblock").unwrap();
        for f in &found {
            eprintln!("{} | {} | {}", f.store_id, f.name, f.description);
        }
        assert!(found.iter().any(|f| f.store_id == "mnjggcdmjocbbbhaepdhchncahnbgone"));
        let sb = found.iter().find(|f| f.store_id == "mnjggcdmjocbbbhaepdhchncahnbgone").unwrap();
        assert_eq!(sb.publisher.as_deref(), Some("sponsor.ajay.app"));
        for f in &found {
            eprintln!("{} → {:?}", f.name, publisher(&f.store_id));
        }
        assert_eq!(publisher("mnjggcdmjocbbbhaepdhchncahnbgone").unwrap().as_deref(), Some("Ajay"));
    }

    #[test]
    fn install_replaces_atomically_and_keeps_old_on_failure() {
        let d = tmp("install");
        let ext = d.join("exts");
        // A "release" zip served from a file:// URL (curl handles it), with
        // store signatures that must be stripped.
        let src = d.join("src");
        fs::create_dir_all(src.join("_metadata")).unwrap();
        fs::write(src.join("_metadata/verified_contents.json"), "[]").unwrap();
        fs::write(src.join("manifest.json"), r#"{"name":"Demo","version":"2.0"}"#).unwrap();
        let zip = d.join("demo.zip");
        let ok = Command::new("sh")
            .arg("-c")
            .arg(format!("cd '{}' && zip -qr '{}' .", src.display(), zip.display()))
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            eprintln!("zip not available, skipping");
            return;
        }
        fs::create_dir_all(ext.join("demo")).unwrap();
        fs::write(ext.join("demo/manifest.json"), r#"{"name":"Demo","version":"1.0"}"#).unwrap();
        let source = gh("demo", None);

        let bad = Release { version: "2.0".into(), url: format!("file://{}/missing.zip", d.display()), size: 0 };
        assert!(install(&ext, &source, &bad).is_err());
        assert_eq!(read_manifest(&ext.join("demo")).unwrap().version, "1.0", "old version kept");

        let size = fs::metadata(&zip).unwrap().len();
        let good = Release { version: "2.0".into(), url: format!("file://{}", zip.display()), size };
        assert_eq!(install(&ext, &source, &good).unwrap().version, "2.0");
        assert_eq!(read_manifest(&ext.join("demo")).unwrap().version, "2.0");
        assert!(!ext.join("demo/_metadata").exists(), "store signatures removed");
        assert_eq!(read_source(&ext.join("demo")), Some(source.clone()), "origin remembered");
        let leftovers: Vec<_> = fs::read_dir(&ext).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(leftovers, ["demo"], "no staging files left");
        assert!(install(&ext, &gh("../evil", None), &good).is_err());
        fs::remove_dir_all(&d).unwrap();
    }
}
