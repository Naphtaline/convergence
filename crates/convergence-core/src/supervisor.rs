//! Runs exactly one foreground app and can always take the user back home.
//! Apps may also be kept open in the background ([`Supervisor::suspend`]),
//! and brought back later ([`Supervisor::resume`]).
//!
//! Every app is started in its own process group, so stopping it also stops
//! its helpers (Chromium renderers/zygotes, wrapper scripts, …). If the
//! launched program exits but leaves members of its group running (launcher
//! scripts that fork), the app is still considered open until the whole
//! group is gone.

use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::launch::LaunchSpec;
use crate::sys;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitReport {
    pub app_index: usize,
    pub name: String,
    /// Exit code of the launched program (None if killed by a signal).
    pub code: Option<i32>,
    pub ran_for: Duration,
    /// True if we stopped it (home button), false if it quit by itself.
    pub requested: bool,
}

struct Running {
    app_index: usize,
    name: String,
    child: Option<Child>,
    pgid: i32,
    code: Option<i32>,
    started: Instant,
}

impl Running {
    fn report(self, requested: bool) -> ExitReport {
        ExitReport {
            app_index: self.app_index,
            name: self.name,
            code: self.code,
            ran_for: self.started.elapsed(),
            requested,
        }
    }

    /// Reap the leader if it exited. Returns whether anything of the app is alive.
    fn refresh(&mut self) -> bool {
        if let Some(child) = &mut self.child {
            match child.try_wait() {
                Ok(Some(status)) => {
                    self.code = status.code();
                    self.child = None;
                }
                Ok(None) => return true,
                Err(_) => self.child = None,
            }
        }
        sys::group_alive(self.pgid)
    }
}

/// Asks the app in process group `pgid` to close itself (e.g. its windows'
/// close button). Returns `false` if there was nothing to ask.
pub type CloseHook = Box<dyn Fn(i32) -> bool + Send + Sync>;

pub struct Supervisor {
    running: Option<Running>,
    pending: Option<ExitReport>,
    grace: Duration,
    close_hook: Option<Arc<dyn Fn(i32) -> bool + Send + Sync>>,
    close_grace: Duration,
    /// Apps being closed in the background (see [`Supervisor::stop_in_background`]).
    closing: Vec<JoinHandle<()>>,
    /// Apps kept open behind the launcher or another app.
    background: Vec<Running>,
    /// Background apps being closed, by process group.
    closing_background: Vec<(i32, JoinHandle<()>)>,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl Supervisor {
    pub fn new() -> Self {
        Supervisor {
            running: None,
            pending: None,
            grace: Duration::from_millis(2500),
            close_hook: None,
            close_grace: Duration::from_secs(5),
            closing: Vec::new(),
            background: Vec::new(),
            closing_background: Vec::new(),
        }
    }

    /// Try a clean close before signals. Browsers in particular must shut
    /// down normally: killed, they lose recent cookies (logins!) and state.
    pub fn with_close_hook(mut self, hook: CloseHook, grace: Duration) -> Self {
        self.close_hook = Some(Arc::from(hook));
        self.close_grace = grace;
        self
    }

    /// Time given to an app to quit after SIGTERM before SIGKILL.
    pub fn with_grace(mut self, grace: Duration) -> Self {
        self.grace = grace;
        self
    }

    /// Start `spec`; any app already running is stopped first.
    pub fn launch(&mut self, app_index: usize, name: &str, spec: &LaunchSpec) -> io::Result<()> {
        if self.running.is_some() {
            self.stop();
        }
        // A browser still shutting down would take the new window in.
        self.wait_closing();
        self.pending = None;
        if let Some(dir) = &spec.prepare_dir {
            fs::create_dir_all(dir)?;
        }
        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args)
            .envs(spec.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
            .stdin(Stdio::null())
            .process_group(0);
        let child = cmd.spawn()?;
        let pgid = child.id() as i32;
        self.running = Some(Running {
            app_index,
            name: name.to_string(),
            child: Some(child),
            pgid,
            code: None,
            started: Instant::now(),
        });
        Ok(())
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// `(app_index, name)` of the foreground app.
    pub fn current(&self) -> Option<(usize, &str)> {
        self.running.as_ref().map(|r| (r.app_index, r.name.as_str()))
    }

    /// Process group of the foreground app.
    pub fn pgid(&self) -> Option<i32> {
        self.running.as_ref().map(|r| r.pgid)
    }

    pub fn running_for(&self) -> Option<Duration> {
        self.running.as_ref().map(|r| r.started.elapsed())
    }

    /// Non-blocking. Returns a report once the app has fully exited (by
    /// itself, or after [`stop`](Self::stop) — reported exactly once).
    pub fn poll(&mut self) -> Option<ExitReport> {
        if let Some(r) = &mut self.running {
            if !r.refresh() {
                return self.running.take().map(|r| r.report(false));
            }
        }
        self.pending.take()
    }

    /// Stop the foreground app: clean close request (if a close hook is set
    /// and the app has something to close), then SIGTERM to its group, then
    /// SIGKILL after the grace period. Blocks at most `close_grace` + `grace`
    /// + a little.
    pub fn stop(&mut self) {
        let Some(r) = self.running.take() else { return };
        let report = shut_down(r, self.close_hook.as_deref(), self.close_grace, self.grace);
        self.pending = Some(report);
    }

    /// Like [`stop`](Self::stop), without waiting: the app is closed by a
    /// thread of its own and is no longer the foreground app at once. No
    /// report: it was asked for. [`launch`](Self::launch) waits for it.
    /// `after`: time left to the app first (its picture zooms out meanwhile).
    pub fn stop_in_background(&mut self, after: Duration) {
        let Some(r) = self.running.take() else { return };
        let hook = self.close_hook.clone();
        let (close_grace, grace) = (self.close_grace, self.grace);
        let spawned = thread::Builder::new()
            .name("app-close".into())
            .spawn(move || {
                thread::sleep(after);
                drop(shut_down(r, hook.as_deref(), close_grace, grace));
            });
        if let Ok(handle) = spawned {
            self.closing.push(handle);
        }
        self.pending = None;
    }

    /// Keep the foreground app open in the background: it is no longer the
    /// foreground app, but runs on. Returns its process group.
    pub fn suspend(&mut self) -> Option<i32> {
        let r = self.running.take()?;
        let pgid = r.pgid;
        self.background.push(r);
        Some(pgid)
    }

    /// Bring the background app of process group `pgid` back to the
    /// foreground, as tile `app_index`. False if it is gone, or if another
    /// app is in the foreground.
    pub fn resume(&mut self, pgid: i32, app_index: usize) -> bool {
        if self.running.is_some() {
            return false;
        }
        let Some(i) = self.background.iter().position(|r| r.pgid == pgid) else { return false };
        let mut r = self.background.remove(i);
        if !r.refresh() {
            return false;
        }
        r.app_index = app_index;
        self.pending = None;
        self.running = Some(r);
        true
    }

    /// Non-blocking. Process groups of the background apps that quit by
    /// themselves since the last call.
    pub fn poll_background(&mut self) -> Vec<i32> {
        let mut gone = Vec::new();
        self.background.retain_mut(|r| {
            let alive = r.refresh();
            if !alive {
                gone.push(r.pgid);
            }
            alive
        });
        gone
    }

    /// Close a background app, without waiting. `close` asks it to close
    /// itself (see [`CloseHook`]; the supervisor's own hook is about the
    /// foreground app); then come the signals.
    pub fn close_background(&mut self, pgid: i32, close: fn(i32) -> bool) {
        let Some(i) = self.background.iter().position(|r| r.pgid == pgid) else { return };
        let r = self.background.remove(i);
        let (close_grace, grace) = (self.close_grace, self.grace);
        let spawned = thread::Builder::new().name("app-close".into()).spawn(move || {
            drop(shut_down(r, Some(&close), close_grace, grace));
        });
        if let Ok(handle) = spawned {
            self.closing_background.push((pgid, handle));
        }
    }

    /// Close every background app, and wait for them.
    pub fn close_all_background(&mut self, close: fn(i32) -> bool) {
        for pgid in self.background.iter().map(|r| r.pgid).collect::<Vec<_>>() {
            self.close_background(pgid, close);
        }
        for (_, h) in self.closing_background.drain(..) {
            let _ = h.join();
        }
    }

    /// Process groups of the background apps still being closed.
    pub fn closing_background(&mut self) -> Vec<i32> {
        self.closing_background.retain(|(_, h)| !h.is_finished());
        self.closing_background.iter().map(|(pgid, _)| *pgid).collect()
    }

    /// An app is still being closed in the background.
    pub fn is_closing(&mut self) -> bool {
        self.closing.retain(|h| !h.is_finished());
        !self.closing.is_empty()
    }

    /// Wait for the apps closed in the background.
    pub fn wait_closing(&mut self) {
        for h in self.closing.drain(..) {
            let _ = h.join();
        }
    }
}

/// See [`Supervisor::stop`].
fn shut_down(mut r: Running, hook: Option<&(dyn Fn(i32) -> bool + Send + Sync)>, close_grace: Duration, grace: Duration) -> ExitReport {
    if hook.is_some_and(|hook| hook(r.pgid)) {
        let deadline = Instant::now() + close_grace;
        while r.refresh() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(30));
        }
        if !r.refresh() {
            return r.report(true);
        }
    }
    sys::signal_group(r.pgid, sys::SIGTERM);
    let deadline = Instant::now() + grace;
    while r.refresh() {
        if Instant::now() >= deadline {
            sys::signal_group(r.pgid, sys::SIGKILL);
            if let Some(child) = &mut r.child {
                if let Ok(status) = child.wait() {
                    r.code = status.code();
                }
                r.child = None;
            }
            // Give the kernel a moment to tear the group down.
            let hard = Instant::now() + Duration::from_millis(500);
            while sys::group_alive(r.pgid) && Instant::now() < hard {
                thread::sleep(Duration::from_millis(20));
            }
            break;
        }
        thread::sleep(Duration::from_millis(30));
    }
    r.report(true)
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
        self.wait_closing();
        self.close_all_background(|_| false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(script: &str) -> LaunchSpec {
        LaunchSpec {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), script.into()],
            env: vec![],
            prepare_dir: None,
        }
    }

    fn wait_exit(s: &mut Supervisor, limit: Duration) -> Option<ExitReport> {
        let end = Instant::now() + limit;
        while Instant::now() < end {
            if let Some(r) = s.poll() {
                return Some(r);
            }
            thread::sleep(Duration::from_millis(20));
        }
        None
    }

    #[test]
    fn reports_natural_exit_once() {
        let mut s = Supervisor::new();
        s.launch(3, "quick", &sh("exit 7")).unwrap();
        let r = wait_exit(&mut s, Duration::from_secs(3)).expect("exit report");
        assert_eq!((r.app_index, r.code, r.requested), (3, Some(7), false));
        assert!(!s.is_running());
        assert!(s.poll().is_none());
    }

    #[test]
    fn stop_in_background_returns_at_once() {
        let mut s = Supervisor::new().with_grace(Duration::from_millis(300));
        // Ignores SIGTERM: only SIGKILL, after the grace period, ends it.
        s.launch(0, "stubborn", &sh("trap '' TERM; sleep 30")).unwrap();
        thread::sleep(Duration::from_millis(200));
        let t = Instant::now();
        s.stop_in_background(Duration::from_millis(100));
        assert!(t.elapsed() < Duration::from_millis(100), "doesn't wait for the app");
        assert!(!s.is_running());
        assert!(s.poll().is_none(), "no report: it was asked for");
        assert!(s.is_closing());
        s.launch(1, "next", &sh("sleep 30")).unwrap();
        assert!(!s.is_closing(), "launch waited for the closing app");
        s.stop();
    }

    #[test]
    fn stop_terminates_whole_group() {
        let mut s = Supervisor::new();
        // Leader exits at once but leaves a background child in its group,
        // like a launcher script would.
        s.launch(0, "forky", &sh("sleep 30 & exit 0")).unwrap();
        thread::sleep(Duration::from_millis(300));
        assert!(s.poll().is_none(), "group still alive => still running");
        assert!(s.is_running());
        let t = Instant::now();
        s.stop();
        assert!(t.elapsed() < Duration::from_secs(2));
        let r = s.poll().expect("stop is reported");
        assert!(r.requested);
        assert!(!s.is_running());
    }

    #[test]
    fn stubborn_apps_get_killed() {
        let mut s = Supervisor::new().with_grace(Duration::from_millis(300));
        s.launch(0, "stubborn", &sh("trap '' TERM; while true; do sleep 0.05; done")).unwrap();
        thread::sleep(Duration::from_millis(200));
        let t = Instant::now();
        s.stop();
        assert!(t.elapsed() < Duration::from_secs(2));
        assert!(s.poll().unwrap().requested);
    }

    #[test]
    fn close_hook_is_tried_before_signals() {
        use std::sync::atomic::{AtomicI32, Ordering};
        use std::sync::Arc;
        let asked = Arc::new(AtomicI32::new(0));
        let a = asked.clone();
        // The "clean close" exits with a code a signal could not produce.
        let hook: CloseHook = Box::new(move |pgid| {
            a.store(pgid, Ordering::SeqCst);
            std::fs::write(format!("/tmp/convergence-test-close-{pgid}"), "").is_ok()
        });
        let mut s = Supervisor::new().with_close_hook(hook, Duration::from_secs(3));
        s.launch(0, "polite", &sh("f=/tmp/convergence-test-close-$$; trap '' TERM; \
            while [ ! -e $f ]; do sleep 0.02; done; rm -f $f; exit 42")).unwrap();
        thread::sleep(Duration::from_millis(100));
        s.stop();
        assert!(asked.load(Ordering::SeqCst) > 1);
        let r = s.poll().unwrap();
        assert_eq!((r.requested, r.code), (true, Some(42)), "exited by itself, not killed");
    }

    #[test]
    fn close_hook_falls_back_to_signals() {
        let hook: CloseHook = Box::new(|_| true); // "asked", but the app ignores it
        let mut s = Supervisor::new().with_close_hook(hook, Duration::from_millis(200));
        s.launch(0, "deaf", &sh("sleep 30")).unwrap();
        let t = Instant::now();
        s.stop();
        assert!(t.elapsed() < Duration::from_secs(2));
        assert!(s.poll().unwrap().requested);
    }

    #[test]
    fn launching_replaces_previous_app() {
        let mut s = Supervisor::new();
        s.launch(0, "a", &sh("sleep 30")).unwrap();
        s.launch(1, "b", &sh("sleep 30")).unwrap();
        assert_eq!(s.current(), Some((1, "b")));
        assert!(s.poll().is_none(), "replacement does not leak a stale report");
        s.stop();
    }

    #[test]
    fn apps_kept_in_the_background() {
        let mut s = Supervisor::new().with_grace(Duration::from_millis(300));
        s.launch(0, "a", &sh("sleep 30")).unwrap();
        let a = s.suspend().unwrap();
        assert!(!s.is_running() && s.suspend().is_none());
        assert!(s.poll().is_none(), "still open: nothing to report");
        s.launch(1, "b", &sh("sleep 30")).unwrap();
        assert!(!s.resume(a, 0), "one foreground app at a time");
        let b = s.suspend().unwrap();
        assert!(s.poll_background().is_empty(), "launching b left a alone");
        assert!(s.resume(a, 5));
        assert_eq!((s.current(), s.pgid()), (Some((5, "a")), Some(a)));
        s.close_background(b, |_| false);
        assert_eq!(s.closing_background(), [b]);
        s.close_all_background(|_| false);
        assert!(s.closing_background().is_empty() && !sys::group_alive(b));
        assert!(s.is_running(), "the foreground app is left alone");
        s.stop();
    }

    #[test]
    fn background_app_that_quits_is_told_once() {
        let mut s = Supervisor::new();
        s.launch(0, "short", &sh("sleep 0.1")).unwrap();
        let pgid = s.suspend().unwrap();
        thread::sleep(Duration::from_millis(400));
        assert_eq!(s.poll_background(), [pgid]);
        assert!(s.poll_background().is_empty());
        assert!(!s.resume(pgid, 0));
    }

    #[test]
    fn missing_program_is_an_error() {
        let mut s = Supervisor::new();
        let spec = LaunchSpec {
            program: "/nonexistent/app".into(),
            args: vec![],
            env: vec![],
            prepare_dir: None,
        };
        assert!(s.launch(0, "x", &spec).is_err());
        assert!(!s.is_running());
    }
}
