//! Open a URL the way the shell does (chrome-less Chromium kiosk window with
//! its own profile), keep it for a few seconds, then close it.
//!
//!     cargo run -p convergence-core --example webapp -- https://www.youtube.com/tv 10

use std::thread;
use std::time::Duration;

use convergence_core::apps::{AppEntry, RawApp};
use convergence_core::launch::{self, BrowserSettings};
use convergence_core::supervisor::Supervisor;

fn main() {
    let mut args = std::env::args().skip(1);
    let url = args.next().unwrap_or_else(|| "https://example.org".into());
    let secs: u64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(8);

    let app = AppEntry::from_raw(
        RawApp { name: "Demo".into(), kind: "webapp".into(), url: Some(url), ..Default::default() },
        0,
    )
    .expect("valid app");
    let browser = BrowserSettings {
        executable: launch::discover_browser(std::env::var("CONVERGENCE_BROWSER").ok().as_deref())
            .expect("no Chromium-family browser found"),
        profiles_dir: std::env::temp_dir().join("convergence-demo-profiles"),
        extensions_dir: std::env::temp_dir().join("convergence-demo-extensions"),
        extra_args: std::env::var("CONVERGENCE_EXTRA").map(|s| s.split(' ').map(String::from).collect()).unwrap_or_default(),
        youtube_ad_filter: None,
        background_pause: None,
    };
    let spec = launch::build(&app, Some(&browser)).unwrap();
    println!("{} {}", spec.program, spec.args.join(" "));

    let mut sup = Supervisor::new();
    sup.launch(0, &app.name, &spec).expect("spawn");
    for _ in 0..secs * 10 {
        if let Some(r) = sup.poll() {
            println!("exited by itself: {r:?}");
            return;
        }
        thread::sleep(Duration::from_millis(100));
    }
    println!("still running after {secs}s, stopping…");
    sup.stop();
    println!("{:?}", sup.poll());
}
