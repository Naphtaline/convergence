//! Icon of a web app tile: the site's best icon (as declared by the page,
//! its web manifest, or the usual `/apple-touch-icon.png` / `/favicon.ico`),
//! saved as a PNG next to the other data, plus its main colour for the tile.

use std::fs;
use std::path::{Path, PathBuf};

use image::{imageops, RgbaImage};

use crate::extensions::curl;

const UA: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
/// Saved icons are at most this wide (tiles draw them at ~50 px).
const SIZE: u32 = 128;

#[derive(Debug, Clone, PartialEq)]
pub struct SiteIcon {
    pub path: PathBuf,
    /// Main colour, `#rrggbb`; `None` for a black / white / grey icon.
    pub color: Option<String>,
}

/// Fetch `url`'s icon into `dir/<id>.png`.
pub fn fetch(url: &str, dir: &Path, id: &str) -> Result<SiteIcon, String> {
    // The page (and where redirects led: relative links start from there).
    let out = curl(&["--max-time", "20", "-A", UA, "-w", "\n%{url_effective}", url])?;
    let text = String::from_utf8_lossy(&out);
    let (html, page_url) = text.rsplit_once('\n').unwrap_or((&text, url));
    let mut candidates = page_icons(html, page_url);
    if let Some(manifest) = link_tags(html).into_iter().find(|l| l.rel.contains("manifest")) {
        if let Some(murl) = resolve(page_url, &manifest.href) {
            if let Ok(body) = curl(&["--max-time", "15", "-A", UA, &murl]) {
                candidates.extend(manifest_icons(&String::from_utf8_lossy(&body), &murl));
            }
        }
    }
    if let Some(origin) = origin(page_url) {
        candidates.push(Candidate { url: format!("{origin}/apple-touch-icon.png"), size: 180, fallback: true });
        candidates.push(Candidate { url: format!("{origin}/favicon.ico"), size: 16, fallback: true });
    }
    candidates.sort_by_key(|c| std::cmp::Reverse(c.score()));
    candidates.dedup_by(|a, b| a.url == b.url);

    for c in &candidates {
        let Ok(bytes) = curl(&["--max-time", "15", "--max-filesize", "5000000", "-A", UA, &c.url]) else { continue };
        let Ok(img) = image::load_from_memory(&bytes) else { continue };
        let img = img.into_rgba8();
        if img.width().min(img.height()) < 16 {
            continue;
        }
        return save(img, dir, id);
    }
    Err(tr!("web.no_icon"))
}

fn save(img: RgbaImage, dir: &Path, id: &str) -> Result<SiteIcon, String> {
    let img = if img.width() > SIZE || img.height() > SIZE {
        let k = SIZE as f32 / img.width().max(img.height()) as f32;
        let (w, h) = ((img.width() as f32 * k).round() as u32, (img.height() as f32 * k).round() as u32);
        imageops::resize(&img, w.max(1), h.max(1), imageops::FilterType::Lanczos3)
    } else {
        img
    };
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(format!("{id}.png"));
    let tmp = dir.join(format!(".{id}.png.tmp"));
    img.save_with_format(&tmp, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    let color = main_color(&img).map(|[r, g, b]| format!("#{r:02x}{g:02x}{b:02x}"));
    Ok(SiteIcon { path, color })
}

#[derive(Debug, Clone, PartialEq)]
struct Candidate {
    url: String,
    /// Declared width in pixels (a guess when undeclared).
    size: u32,
    /// Conventional location, not declared by the site: tried last among equals.
    fallback: bool,
}

impl Candidate {
    /// Closest to 128–256 px wins; bigger is fine, smaller is worse.
    fn score(&self) -> i64 {
        let s = self.size as i64;
        let base = if s >= 128 { 2000 - (s - 128).min(1000) } else { s * 10 };
        base - if self.fallback { 5 } else { 0 }
    }
}

struct LinkTag {
    rel: String,
    href: String,
    sizes: String,
    kind: String,
}

/// `<link …>` tags, attribute names and `rel` lowercased.
fn link_tags(html: &str) -> Vec<LinkTag> {
    let lower = html.to_ascii_lowercase(); // same byte offsets
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = lower[from..].find("<link") {
        let start = from + i + 5;
        let end = lower[start..].find('>').map_or(lower.len(), |e| start + e);
        let attrs = attributes(&html[start..end]);
        let get = |k: &str| attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()).unwrap_or_default();
        out.push(LinkTag {
            rel: get("rel").to_ascii_lowercase(),
            href: get("href"),
            sizes: get("sizes").to_ascii_lowercase(),
            kind: get("type").to_ascii_lowercase(),
        });
        from = end;
    }
    out
}

/// `name="value"`, `name='value'` or `name=value` pairs.
fn attributes(tag: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = tag;
    while let Some(eq) = rest.find('=') {
        let name = rest[..eq].split_whitespace().last().unwrap_or_default().to_ascii_lowercase();
        let after = rest[eq + 1..].trim_start();
        let (value, next) = match after.chars().next() {
            Some(q @ ('"' | '\'')) => match after[1..].find(q) {
                Some(e) => (&after[1..1 + e], &after[e + 2..]),
                None => (&after[1..], ""),
            },
            _ => {
                let e = after.find(char::is_whitespace).unwrap_or(after.len());
                (&after[..e], &after[e..])
            }
        };
        out.push((name, value.replace("&amp;", "&")));
        rest = next;
    }
    out
}

fn page_icons(html: &str, page_url: &str) -> Vec<Candidate> {
    let mut out = Vec::new();
    for l in link_tags(html) {
        let rels: Vec<&str> = l.rel.split_whitespace().collect();
        let touch = rels.iter().any(|r| r.starts_with("apple-touch-icon"));
        if !(touch || rels.contains(&"icon")) || is_svg(&l.href, &l.kind) {
            continue;
        }
        let Some(url) = resolve(page_url, &l.href) else { continue };
        let size = largest(&l.sizes).unwrap_or(if touch { 180 } else { 32 });
        out.push(Candidate { url, size, fallback: false });
    }
    out
}

fn manifest_icons(json: &str, manifest_url: &str) -> Vec<Candidate> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let Some(icons) = v.get("icons").and_then(|i| i.as_array()) else { return Vec::new() };
    icons
        .iter()
        .filter_map(|i| {
            let src = i.get("src")?.as_str()?;
            let kind = i.get("type").and_then(|t| t.as_str()).unwrap_or_default();
            if is_svg(src, kind) {
                return None;
            }
            let size = i.get("sizes").and_then(|s| s.as_str()).and_then(largest).unwrap_or(192);
            Some(Candidate { url: resolve(manifest_url, src)?, size, fallback: false })
        })
        .collect()
}

/// SVG can't be decoded here: skipped.
fn is_svg(href: &str, kind: &str) -> bool {
    kind.contains("svg") || href.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase().ends_with(".svg")
}

/// "16x16 32x32" → 32; "any" → none.
fn largest(sizes: &str) -> Option<u32> {
    sizes.split_whitespace().filter_map(|s| s.to_ascii_lowercase().split('x').next()?.parse().ok()).max()
}

/// "https://site.tld:8080/a/b?c" → "https://site.tld:8080"
fn origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let host = &rest[..rest.find(['/', '?', '#']).unwrap_or(rest.len())];
    Some(format!("{scheme}://{host}"))
}

/// A link relative to the page it was found on.
fn resolve(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with("data:") {
        return None;
    }
    if href.starts_with("http://") || href.starts_with("https://") {
        return Some(href.to_string());
    }
    if let Some(rest) = href.strip_prefix("//") {
        let scheme = base.split_once("://")?.0;
        return Some(format!("{scheme}://{rest}"));
    }
    let origin = origin(base)?;
    if href.starts_with('/') {
        return Some(format!("{origin}{href}"));
    }
    // Relative to the page's folder.
    let path = &base[origin.len()..];
    let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
    let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    let dir = if dir.is_empty() { "/" } else { dir };
    Some(format!("{origin}{dir}{href}"))
}

/// The icon's dominant hue (opaque, colourful pixels grouped by hue), or
/// `None` when it is mostly black / white / grey.
/// Main colour (`#rrggbb`) of a picture file, as for site icons.
pub fn color_of_file(path: &Path) -> Option<String> {
    let img = image::open(path).ok()?.to_rgba8();
    let [r, g, b] = main_color(&img)?;
    Some(format!("#{r:02x}{g:02x}{b:02x}"))
}

fn main_color(img: &RgbaImage) -> Option<[u8; 3]> {
    const BINS: usize = 12;
    let mut bins = [(0u64, [0u64; 3]); BINS];
    let mut opaque = 0u64;
    for p in img.pixels() {
        let [r, g, b, a] = p.0;
        if a < 200 {
            continue;
        }
        opaque += 1;
        let (max, min) = (r.max(g).max(b) as f32, r.min(g).min(b) as f32);
        if max < 50.0 || (max - min) / max < 0.3 {
            continue; // dark, or greyish
        }
        let (rf, gf, bf) = (r as f32, g as f32, b as f32);
        let d = max - min;
        let h = if max == rf {
            ((gf - bf) / d).rem_euclid(6.0)
        } else if max == gf {
            (bf - rf) / d + 2.0
        } else {
            (rf - gf) / d + 4.0
        } * 60.0;
        let bin = &mut bins[(h / 360.0 * BINS as f32) as usize % BINS];
        bin.0 += 1;
        bin.1[0] += r as u64;
        bin.1[1] += g as u64;
        bin.1[2] += b as u64;
    }
    let (n, sum) = bins.iter().max_by_key(|b| b.0)?;
    // At least a twentieth of the visible icon must be that colour.
    if *n == 0 || *n * 20 < opaque {
        return None;
    }
    Some(sum.map(|c| (c / n) as u8))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_found_and_resolved() {
        let html = r#"<html><head>
            <LINK REL="icon" type="image/png" sizes="32x32" href="/static/fav-32.png">
            <link rel='apple-touch-icon' href="touch.png?v=2&amp;x=1">
            <link rel="icon" href="https://cdn.site.tld/logo.svg">
            <link rel="mask-icon" href="/mask.png">
            <link rel=icon sizes=16x16 href=//cdn.site.tld/f16.png />
            <link rel="manifest" href="/site.webmanifest">"#;
        let c = page_icons(html, "https://www.site.tld/fr/accueil?x=1");
        let urls: Vec<(&str, u32)> = c.iter().map(|c| (c.url.as_str(), c.size)).collect();
        assert_eq!(
            urls,
            [
                ("https://www.site.tld/static/fav-32.png", 32),
                ("https://www.site.tld/fr/touch.png?v=2&x=1", 180),
                ("https://cdn.site.tld/f16.png", 16),
            ],
            "svg and mask icons skipped"
        );
        let m = manifest_icons(
            r#"{"icons":[{"src":"icons/192.png","sizes":"192x192"},{"src":"/512.png","sizes":"512x512"},{"src":"a.svg"}]}"#,
            "https://www.site.tld/site.webmanifest",
        );
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].url, "https://www.site.tld/icons/192.png");
        // Ranking: ~128-256 px first, the conventional fallbacks after the declared ones.
        let mut all = c.clone();
        all.extend(m);
        all.push(Candidate { url: "f".into(), size: 180, fallback: true });
        all.sort_by_key(|c| std::cmp::Reverse(c.score()));
        let sizes: Vec<u32> = all.iter().map(|c| c.size).collect();
        assert_eq!(sizes, [180, 180, 192, 512, 32, 16]);
        assert!(!all[0].fallback);
        assert_eq!(resolve("https://a.tld", "x.png").as_deref(), Some("https://a.tld/x.png"));
        assert_eq!(resolve("https://a.tld/", "data:image/png;base64,xx"), None);
    }

    #[test]
    fn main_colour_ignores_greys_and_transparency() {
        // Red square with a white symbol, transparent corners.
        let mut img = RgbaImage::from_pixel(32, 32, image::Rgba([229, 9, 20, 255]));
        for x in 10..20 {
            for y in 10..20 {
                img.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        for x in 0..4 {
            img.put_pixel(x, 0, image::Rgba([0, 0, 255, 0]));
        }
        assert_eq!(main_color(&img), Some([229, 9, 20]));
        let grey = RgbaImage::from_pixel(16, 16, image::Rgba([30, 30, 30, 255]));
        assert_eq!(main_color(&grey), None);
    }

    #[test]
    fn fetch_from_a_local_site() {
        // file:// pages: curl serves them like a site (no network).
        let dir = std::env::temp_dir().join(format!("convergence-siteicon-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("site")).unwrap();
        RgbaImage::from_pixel(256, 256, image::Rgba([30, 120, 230, 255])).save(dir.join("site/big.png")).unwrap();
        RgbaImage::from_pixel(16, 16, image::Rgba([0, 200, 0, 255])).save(dir.join("site/small.png")).unwrap();
        fs::write(
            dir.join("site/index.html"),
            r#"<link rel="icon" sizes="16x16" href="small.png"><link rel="icon" sizes="256x256" href="big.png"><link rel="icon" sizes="192x192" href="missing.png">"#,
        )
        .unwrap();
        let url = format!("file://{}", dir.join("site/index.html").display());
        let icon = fetch(&url, &dir.join("icons"), "web-test").unwrap();
        assert_eq!(icon.path, dir.join("icons/web-test.png"));
        assert_eq!(icon.color.as_deref(), Some("#1e78e6"));
        let saved = image::open(&icon.path).unwrap();
        assert_eq!((saved.width(), saved.height()), (SIZE, SIZE), "scaled down, missing one skipped");
        fs::remove_dir_all(dir).unwrap();
    }
}
