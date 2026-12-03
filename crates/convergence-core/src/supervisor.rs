//! Runs exactly one foreground app and can always take the user back home.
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
use std::thread;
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

pub struct Supervisor {
    running: Option<Running>,
    pending: Option<ExitReport>,
    grace: Duration,
}

impl Default for Supervisor {
    fn default() -> Self {
        Self::new()
    }
}

impl Supervisor {
    pub fn new() -> Self {
        Supervisor { running: None, pending: None, grace: Duration::from_millis(2500) }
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

    /// Stop the foreground app (SIGTERM to its group, SIGKILL after the grace
    /// period). Blocks at most `grace` + a little.
    pub fn stop(&mut self) {
        let Some(mut r) = self.running.take() else { return };
        sys::signal_group(r.pgid, sys::SIGTERM);
        let deadline = Instant::now() + self.grace;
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
        self.pending = Some(r.report(true));
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.stop();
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
    fn launching_replaces_previous_app() {
        let mut s = Supervisor::new();
        s.launch(0, "a", &sh("sleep 30")).unwrap();
        s.launch(1, "b", &sh("sleep 30")).unwrap();
        assert_eq!(s.current(), Some((1, "b")));
        assert!(s.poll().is_none(), "replacement does not leak a stale report");
        s.stop();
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
