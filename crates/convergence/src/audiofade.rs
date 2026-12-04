//! The sound of the app being left fades out with the zoom out, without
//! touching the global volume: only the app's own streams are turned down
//! (PulseAudio / PipeWire, through `pactl`).
//!
//! PipeWire (WirePlumber) and PulseAudio remember a stream's volume per
//! application: the next YouTube would start silent. So once faded, its
//! volume is set back on a silent stream (`paplay` of `/dev/zero`) carrying
//! the same application name, which is what is remembered. The app's own
//! streams stay silent: a remembered volume only applies to new streams.

use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const STEPS: u32 = 14;

#[derive(Debug, Clone, PartialEq)]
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

fn run(pgid: i32, over: Duration) {
    let streams = streams(|pid| crate::wmclose::process_group(pid) == Some(pgid));
    if streams.is_empty() {
        return;
    }
    let start = Instant::now();
    for step in 1..=STEPS {
        let k = 1.0 - step as f32 / STEPS as f32;
        for s in &streams {
            set_volume(s.index, (s.volume as f32 * k) as u32);
        }
        let due = over * step / STEPS;
        thread::sleep(due.saturating_sub(start.elapsed()));
    }
    // The remembered volume set back (else the next start is silent).
    let mut done: Vec<&Vec<(String, String)>> = Vec::new();
    for s in &streams {
        if !s.keys.is_empty() && !done.contains(&&s.keys) {
            remember(s);
            done.push(&s.keys);
        }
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

/// Set `s`'s volume back as the one remembered for its application.
fn remember(s: &Stream) {
    let mut cmd = Command::new("paplay");
    cmd.args(["--raw", &format!("--channels={}", s.channels)]);
    if !s.channel_map.is_empty() {
        cmd.arg(format!("--channel-map={}", s.channel_map));
    }
    for (k, v) in &s.keys {
        cmd.arg(format!("--property={k}={v}"));
    }
    cmd.arg("/dev/zero").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let Ok(mut child) = cmd.spawn() else { return };
    let pid = child.id() as i32;
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Some(silent) = streams(|p| p == pid).first() {
            set_volume(silent.index, s.volume);
            // Time for the sound server to file it.
            thread::sleep(Duration::from_millis(300));
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    let _ = child.kill();
    let _ = child.wait();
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
    fn bad_json_is_no_stream() {
        assert!(parse("not json", |_| true).is_empty());
        assert!(parse("[]", |_| true).is_empty());
    }
}
