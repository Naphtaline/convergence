//! Updates of Convergence itself, from its GitHub releases.
//!
//! 1. [`check`]: the newest release with a `.deb` for this machine
//!    (pre-releases included), if it is newer than the installed package.
//! 2. [`download`]: as the user, with progress, then checked against the
//!    SHA-256 GitHub publishes for the file.
//! 3. [`install`]: root's part, through `pkexec` and the helper the `.deb`
//!    ships (`packaging/install-update`). Polkit lets the user at the TV run
//!    it without a password; the helper only installs a file that is byte
//!    for byte a release asset of this repository, and a newer version.
//! 4. The shell restarts into the new version ([`RESTART`], see main.rs).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// GitHub repository the releases come from (also in packaging/install-update).
pub const REPO: &str = "Naphtaline/convergence";
/// Installs a downloaded update as root (shipped by the `.deb`).
pub const HELPER: &str = "/usr/lib/convergence/install-update";

/// Set when the shell should start again once its window is closed: the
/// new version then replaces this process (main.rs).
pub static RESTART: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// Package version, from the file name ("0.2.0-1").
    pub version: String,
    pub url: String,
    pub size: u64,
    /// Hex SHA-256 of the file, as GitHub computed it.
    pub sha256: String,
    /// Release date, "2026-12-04".
    pub date: String,
    /// The release notes.
    pub notes: String,
}

/// Version of the installed package ("0.1.0-1"); None when this
/// Convergence wasn't installed from the `.deb` (built from source).
pub fn installed_version() -> Option<String> {
    let out = Command::new("dpkg-query")
        .args(["-W", "-f", "${db:Status-Status} ${Version}", "convergence"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let version = text.strip_prefix("installed ")?.trim();
    (out.status.success() && !version.is_empty()).then(|| version.to_string())
}

/// The version shown: the package's, else the one built.
pub fn current_label(installed: Option<&str>) -> String {
    installed.map_or_else(|| env!("CARGO_PKG_VERSION").to_string(), str::to_string)
}

/// `a` is a newer Debian version than `b` (`dpkg --compare-versions`).
fn newer(a: &str, b: &str) -> bool {
    Command::new("dpkg").args(["--compare-versions", a, "gt", b]).status().is_ok_and(|s| s.success())
}

/// The newest release newer than what runs here, if any (blocking).
pub fn check(installed: Option<&str>) -> Result<Option<Release>, String> {
    let arch = Command::new("dpkg")
        .arg("--print-architecture")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|a| !a.is_empty())
        .ok_or_else(|| tr!("update.no_dpkg"))?;
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=30");
    let body = crate::extensions::curl(&["-H", "Accept: application/vnd.github+json", &url])?;
    let Some(rel) = newest(&body, &arch, newer)? else { return Ok(None) };
    // Built from source: compare with the version built (no revision).
    let is_newer = match installed {
        Some(v) => newer(&rel.version, v),
        None => newer(rel.version.split('-').next().unwrap_or(&rel.version), env!("CARGO_PKG_VERSION")),
    };
    Ok(is_newer.then_some(rel))
}

/// The newest `.deb` for `arch` among the releases (drafts skipped);
/// `gt(a, b)`: version `a` is newer than `b`.
fn newest(body: &[u8], arch: &str, gt: impl Fn(&str, &str) -> bool) -> Result<Option<Release>, String> {
    let json: serde_json::Value = serde_json::from_slice(body).map_err(|e| tr!("update.bad_reply", error = e))?;
    let releases = json.as_array().ok_or_else(|| tr!("update.bad_reply", error = "not a list"))?;
    let suffix = format!("_{arch}.deb");
    let mut best: Option<Release> = None;
    for r in releases.iter().filter(|r| !r["draft"].as_bool().unwrap_or(false)) {
        for a in r["assets"].as_array().into_iter().flatten() {
            let name = a["name"].as_str().unwrap_or_default();
            let Some(version) = name.strip_prefix("convergence_").and_then(|n| n.strip_suffix(&suffix)) else { continue };
            let Some(sha256) = a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")) else { continue };
            let (Some(url), Some(size)) = (a["browser_download_url"].as_str(), a["size"].as_u64()) else { continue };
            if best.as_ref().is_some_and(|b| !gt(version, &b.version)) {
                continue;
            }
            best = Some(Release {
                version: version.to_string(),
                url: url.to_string(),
                size,
                sha256: sha256.to_lowercase(),
                date: r["published_at"].as_str().unwrap_or_default().chars().take(10).collect(),
                notes: r["body"].as_str().unwrap_or_default().trim().to_string(),
            });
        }
    }
    Ok(best)
}

/// Where downloads go: `~/.cache/convergence/update/`.
pub fn download_dir() -> PathBuf {
    let cache = std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"));
    cache.join("convergence").join("update")
}

/// Download `rel` into `dir` (blocking), calling `progress(bytes)` as it
/// comes in, then check its size and SHA-256.
pub fn download(rel: &Release, dir: &Path, progress: impl Fn(u64)) -> Result<PathBuf, String> {
    let _ = std::fs::remove_dir_all(dir); // older downloads
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let file = dir.join(format!("convergence_{}.deb", rel.version));
    let mut child = Command::new("curl")
        .args(["-sSfL", "--max-time", "1800", "-A", "convergence-tv-shell", "-o"])
        .arg(&file)
        .arg(&rel.url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| tr!("ext.err.no_program", program = "curl", error = e))?;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        progress(std::fs::metadata(&file).map_or(0, |m| m.len()));
        std::thread::sleep(Duration::from_millis(200));
    };
    if !status.success() {
        let mut err = String::new();
        if let Some(mut e) = child.stderr.take() {
            use std::io::Read;
            let _ = e.read_to_string(&mut err);
        }
        return Err(tr!("ext.err.network", error = err.trim().trim_start_matches("curl: ")));
    }
    progress(rel.size);
    let size = std::fs::metadata(&file).map_or(0, |m| m.len());
    if size != rel.size || sha256(&file)? != rel.sha256 {
        let _ = std::fs::remove_file(&file);
        return Err(tr!("update.corrupt"));
    }
    Ok(file)
}

pub(crate) fn sha256(file: &Path) -> Result<String, String> {
    let out = Command::new("sha256sum")
        .arg(file)
        .output()
        .map_err(|e| tr!("ext.err.no_program", program = "sha256sum", error = e))?;
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace().next().map(str::to_lowercase).ok_or_else(|| tr!("update.corrupt"))
}

/// The update can be installed here: the helper is there (installed from
/// the `.deb`, not built from source).
pub fn can_install() -> bool {
    cfg!(test) || helper().exists()
}

/// [`HELPER`]; debug builds take `CONVERGENCE_UPDATE_HELPER` instead, to try
/// the update screens with a stand-in (release builds ignore it).
fn helper() -> PathBuf {
    #[cfg(debug_assertions)]
    if let Some(p) = std::env::var_os("CONVERGENCE_UPDATE_HELPER").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    PathBuf::from(HELPER)
}

/// Install the downloaded package (blocking): root's part, through the
/// helper the `.deb` ships.
pub fn install(deb: &Path) -> Result<(), String> {
    let helper = helper();
    if !helper.exists() {
        return Err(tr!("update.no_helper"));
    }
    let (helper, deb) = (helper.to_string_lossy(), deb.to_string_lossy());
    crate::systemapps::run(&["pkexec", &helper, &deb])
}

/// The program to start again: this one's path, as the package left it
/// (Linux shows a replaced binary as "/usr/bin/convergence (deleted)").
pub fn restart_program() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/usr/bin/convergence"));
    let s = exe.to_string_lossy();
    match s.strip_suffix(" (deleted)") {
        Some(path) => PathBuf::from(path),
        None => exe,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Debian order, enough for the tests: dotted numbers then revision.
    fn gt(a: &str, b: &str) -> bool {
        let key = |v: &str| v.split(['.', '-', '_']).map(|p| p.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
        key(a) > key(b)
    }

    #[test]
    fn newest_deb_for_this_arch() {
        let body = br#"[
          {"draft": false, "published_at": "2026-12-04T11:47:57Z", "body": "First one",
           "assets": [{"name": "convergence_0.1.0-1_amd64.deb", "size": 10, "digest": "sha256:AA",
                       "browser_download_url": "https://x/0.1.deb"}]},
          {"draft": false, "published_at": "2027-01-10T08:00:00Z", "body": "Notes\nmore",
           "assets": [{"name": "convergence_0.2.0-1_amd64.deb", "size": 20, "digest": "sha256:bb",
                       "browser_download_url": "https://x/0.2.deb"},
                      {"name": "convergence_0.2.0-1_arm64.deb", "size": 21, "digest": "sha256:cc",
                       "browser_download_url": "https://x/0.2-arm.deb"},
                      {"name": "notes.txt", "size": 1, "browser_download_url": "https://x/n"}]},
          {"draft": true, "published_at": "", "body": "",
           "assets": [{"name": "convergence_9.0.0-1_amd64.deb", "size": 1, "digest": "sha256:dd",
                       "browser_download_url": "https://x/9.deb"}]},
          {"draft": false, "published_at": "", "body": "",
           "assets": [{"name": "convergence_0.3.0-1_amd64.deb", "size": 1,
                       "browser_download_url": "https://x/no-digest.deb"}]}
        ]"#;
        let rel = newest(body, "amd64", gt).unwrap().unwrap();
        assert_eq!(
            rel,
            Release {
                version: "0.2.0-1".into(),
                url: "https://x/0.2.deb".into(),
                size: 20,
                sha256: "bb".into(),
                date: "2027-01-10".into(),
                notes: "Notes\nmore".into(),
            },
            "drafts and files without a digest are skipped"
        );
        assert_eq!(newest(body, "arm64", gt).unwrap().unwrap().url, "https://x/0.2-arm.deb");
        assert_eq!(newest(body, "riscv64", gt).unwrap(), None);
        assert!(newest(b"{\"message\": \"rate limited\"}", "amd64", gt).is_err());
    }
}
