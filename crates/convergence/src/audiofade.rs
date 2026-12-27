//! The sound of the app being left fades out with the zoom out, without
//! touching the global volume: only the app's own streams are turned down
//! (PulseAudio / PipeWire, through `pactl`).
//!
//! PipeWire (WirePlumber) and PulseAudio remember a stream's volume per
//! application: the next YouTube would start silent. So once faded, its
//! volume is set back on a silent stream (`paplay` of `/dev/zero`) carrying
//! the same application name, which is what is remembered. The app's own
//! streams stay silent: a remembered volume only applies to new streams.
//!
//! Every web app shares one remembered volume ("Chromium"), so a miss would
//! silence them all, for good:
//! - the volumes to set back are kept in a file meanwhile, for the next start
//!   if the shell ends before that ([`recover`]);
//! - an app opened during the fade is turned up again after it;
//! - silence is never what is set back.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

const STEPS: u32 = 14;
/// 100 %.
const FULL: u32 = 65536;
/// How long the sound server has to show the silent stream.
const REMEMBER_WAIT: Duration = Duration::from_secs(8);

/// One fade at a time: another would read volumes being turned down.
static FADING: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Stream {
    index: u32,
    /// Raw volume (65536 = 100 %), the channels' average.
    volume: u32,
    channels: usize,
    channel_map: String,
    /// The properties a remembered volume is filed under.
    keys: Vec<(String, String)>,
}

/// Turn the streams of process group `pgid` down to silence over `over`,
/// in the background. Nothing without `pactl` and `paplay`.
pub fn fade_out(pgid: i32, over: Duration) {
    if !(which("pactl") && which("paplay")) {
        return;
    }
    let _ = thread::Builder::new().name("audio-fade".into()).spawn(move || run(pgid, over));
}

fn which(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// Set back the volumes a previous run turned down without having the time
/// to (stopped meanwhile), in the background.
pub fn recover() {
    let _ = thread::Builder::new().name("audio-recover".into()).spawn(|| {
        let _one = FADING.lock().unwrap_or_else(|e| e.into_inner());
        let path = convergence_core::paths::data_dir().join("fading.json");
        if let Some(streams) = load(&path) {
            set_back(&streams, &[], &path);
        }
    });
}

fn load(path: &Path) -> Option<Vec<Stream>> {
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn save(path: &Path, streams: &[Stream]) {
    let _ = path.parent().map(fs::create_dir_all);
    if let Err(e) = fs::write(path, serde_json::to_vec(streams).unwrap_or_default()) {
        eprintln!("convergence: {}: {e}", path.display());
    }
}

/// The volume to set back: a stream found (nearly) silent was left so by a
/// fade cut short.
fn sane(volume: u32) -> u32 {
    if volume < FULL / 100 { FULL } else { volume }
}

fn run(pgid: i32, over: Duration) {
    let _one = FADING.lock().unwrap_or_else(|e| e.into_inner());
    let streams = streams(|pid| crate::wmclose::process_group(pid) == Some(pgid));
    if streams.is_empty() {
        return;
    }
    let before: Vec<u32> = self::streams(|_| true).iter().map(|s| s.index).collect();
    let path = convergence_core::paths::data_dir().join("fading.json");
    save(&path, &streams);
    let start = Instant::now();
    for step in 1..=STEPS {
        let k = 1.0 - step as f32 / STEPS as f32;
        for s in &streams {
            set_volume(s.index, (s.volume as f32 * k) as u32);
        }
        let due = over * step / STEPS;
        thread::sleep(due.saturating_sub(start.elapsed()));
    }
    // (The app itself, still closing, stays silent.)
    let own = self::streams(|pid| crate::wmclose::process_group(pid) == Some(pgid));
    let skip: Vec<u32> = before.into_iter().chain(own.iter().map(|s| s.index)).collect();
    set_back(&streams, &skip, &path);
}

/// The remembered volumes set back (else the next start is silent), then
/// those of the streams started silent meanwhile, except `skip`.
fn set_back(streams: &[Stream], skip: &[u32], path: &Path) {
    let mut done: Vec<&Vec<(String, String)>> = Vec::new();
    let mut all = true;
    for s in streams {
        if !s.keys.is_empty() && !done.contains(&&s.keys) {
            all &= remember(s);
            done.push(&s.keys);
        }
    }
    for new in self::streams(|_| true) {
        let faded = streams.iter().find(|s| s.name().is_some() && s.name() == new.name());
        if let Some(s) = faded.filter(|s| !skip.contains(&new.index) && new.volume < sane(s.volume)) {
            set_volume(new.index, sane(s.volume));
        }
    }
    if all {
        let _ = fs::remove_file(path);
    }
}

impl Stream {
    fn name(&self) -> Option<&str> {
        self.keys.iter().find(|(k, _)| k == "application.name").map(|(_, v)| v.as_str())
    }
}

fn streams_json() -> Option<String> {
    let out = Command::new("pactl").args(["-f", "json", "list", "sink-inputs"]).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The playing streams whose process `ours` picks.
fn streams(ours: impl Fn(i32) -> bool) -> Vec<Stream> {
    streams_json().map(|j| parse(&j, ours)).unwrap_or_default()
}

fn parse(json: &str, ours: impl Fn(i32) -> bool) -> Vec<Stream> {
    let Ok(serde_json::Value::Array(list)) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let mut found = Vec::new();
    for item in &list {
        let props = &item["properties"];
        let Some(pid) = props["application.process.id"].as_str().and_then(|p| p.parse().ok()) else { continue };
        if !ours(pid) {
            continue;
        }
        let Some(index) = item["index"].as_u64() else { continue };
        let levels: Vec<u64> =
            item["volume"].as_object().map(|v| v.values().filter_map(|c| c["value"].as_u64()).collect()).unwrap_or_default();
        if levels.is_empty() {
            continue;
        }
        let keys = props
            .as_object()
            .map(|p| {
                p.iter()
                    .filter(|(k, _)| {
                        k.as_str() == "media.role"
                            || (k.starts_with("application.")
                                && !k.starts_with("application.process.")
                                && k.as_str() != "application.language")
                    })
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        found.push(Stream {
            index: index as u32,
            volume: (levels.iter().sum::<u64>() / levels.len() as u64) as u32,
            channels: levels.len(),
            channel_map: item["channel_map"].as_str().unwrap_or_default().to_string(),
            keys,
        });
    }
    found
}

fn set_volume(index: u32, raw: u32) {
    let _ = Command::new("pactl")
        .args(["set-sink-input-volume", &index.to_string(), &raw.to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// Set `s`'s volume back as the one remembered for its application. False
/// if it couldn't be.
fn remember(s: &Stream) -> bool {
    let mut cmd = Command::new("paplay");
    cmd.args(["--raw", &format!("--channels={}", s.channels)]);
    if !s.channel_map.is_empty() {
        cmd.arg(format!("--channel-map={}", s.channel_map));
    }
    for (k, v) in &s.keys {
        cmd.arg(format!("--property={k}={v}"));
    }
    // Fed from here rather than from /dev/zero: it ends with the shell.
    cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else { return false };
    if let Some(mut silence) = child.stdin.take() {
        thread::spawn(move || while silence.write_all(&[0; 4096]).is_ok() {});
    }
    let mut set = false;
    let pid = child.id() as i32;
    let deadline = Instant::now() + REMEMBER_WAIT;
    while Instant::now() < deadline {
        if let Some(silent) = streams(|p| p == pid).first() {
            set_volume(silent.index, sane(s.volume));
            set = true;
            // Time for the sound server to file it.
            thread::sleep(Duration::from_millis(300));
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"[
      {"index":151,"channel_map":"mono","volume":{"mono":{"value":65536}},
       "properties":{"application.name":"speech-dispatcher","application.process.id":"10"}},
      {"index":160,"channel_map":"front-left,front-right",
       "volume":{"front-left":{"value":60000},"front-right":{"value":40000}},
       "properties":{"application.name":"Chromium","application.icon_name":"chromium","media.role":"video",
                     "media.name":"Playback","application.process.id":"42","application.process.binary":"chromium",
                     "application.language":"fr_FR.UTF-8"}}
    ]"#;

    #[test]
    fn picks_the_app_streams_and_their_keys() {
        let found = parse(JSON, |pid| pid == 42);
        assert_eq!(found.len(), 1);
        let s = &found[0];
        assert_eq!((s.index, s.volume, s.channels), (160, 50000, 2));
        assert_eq!(s.channel_map, "front-left,front-right");
        let mut keys: Vec<&str> = s.keys.iter().map(|(k, _)| k.as_str()).collect();
        keys.sort();
        assert_eq!(keys, ["application.icon_name", "application.name", "media.role"]);
    }

    #[test]
    fn volumes_to_set_back_are_kept_and_never_silent() {
        let path = std::env::temp_dir().join(format!("conv-fade-{}.json", std::process::id()));
        let found = parse(JSON, |pid| pid == 42);
        assert_eq!(found[0].name(), Some("Chromium"));
        save(&path, &found);
        assert_eq!(load(&path), Some(found));
        fs::remove_file(&path).unwrap();
        assert_eq!(load(&path), None);
        assert_eq!([sane(0), sane(300), sane(20000), sane(FULL)], [FULL, FULL, 20000, FULL]);
    }

    #[test]
    fn bad_json_is_no_stream() {
        assert!(parse("not json", |_| true).is_empty());
        assert!(parse("[]", |_| true).is_empty());
    }
}
