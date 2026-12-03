//! Tiny line-based control protocol over a unix socket.
//!
//! Lets a window-manager shortcut, a remote or a script talk to the running
//! shell: `convergence home`, `convergence launch youtube`, …

use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Raise the launcher window.
    Show,
    /// Close the foreground app and show the launcher.
    Home,
    /// Start an app by id.
    Launch(String),
    /// Quit the shell.
    Quit,
}

impl Command {
    pub fn to_line(&self) -> String {
        match self {
            Command::Show => "show".into(),
            Command::Home => "home".into(),
            Command::Launch(id) => format!("launch {id}"),
            Command::Quit => "quit".into(),
        }
    }

    pub fn parse(line: &str) -> Option<Command> {
        let line = line.trim();
        let (verb, arg) = match line.split_once(char::is_whitespace) {
            Some((v, a)) => (v, a.trim()),
            None => (line, ""),
        };
        match (verb, arg) {
            ("show", "") => Some(Command::Show),
            ("home", "") => Some(Command::Home),
            ("quit", "") => Some(Command::Quit),
            ("launch", id) if !id.is_empty() => Some(Command::Launch(id.to_string())),
            _ => None,
        }
    }
}

/// Send one command to a running instance.
pub fn send(path: &Path, cmd: &Command) -> io::Result<()> {
    let mut s = UnixStream::connect(path)?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    s.write_all(cmd.to_line().as_bytes())?;
    s.write_all(b"\n")
}

/// Is another instance listening on `path`?
pub fn is_running(path: &Path) -> bool {
    UnixStream::connect(path).is_ok()
}

/// Bind the socket (removing a stale one) and handle commands on a thread.
pub fn serve<F>(path: PathBuf, handler: F) -> io::Result<JoinHandle<()>>
where
    F: Fn(Command) + Send + 'static,
{
    if path.exists() {
        if is_running(&path) {
            return Err(io::Error::new(io::ErrorKind::AddrInUse, "another instance is running"));
        }
        std::fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    thread::Builder::new().name("ipc".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            for line in BufReader::new(stream).lines().map_while(Result::ok) {
                match Command::parse(&line) {
                    Some(cmd) => handler(cmd),
                    None => eprintln!("convergence: ignoring unknown command {line:?}"),
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn parse_roundtrip() {
        for c in [Command::Show, Command::Home, Command::Quit, Command::Launch("you-tube".into())] {
            assert_eq!(Command::parse(&c.to_line()), Some(c));
        }
        assert_eq!(Command::parse("  launch   kodi \n"), Some(Command::Launch("kodi".into())));
        assert_eq!(Command::parse("launch"), None);
        assert_eq!(Command::parse("reboot"), None);
    }

    #[test]
    fn socket_roundtrip() {
        let path = std::env::temp_dir().join(format!("convergence-test-{}.sock", std::process::id()));
        let (tx, rx) = mpsc::channel();
        serve(path.clone(), move |c| tx.send(c).unwrap()).unwrap();
        assert!(is_running(&path));
        // A second server must refuse to start.
        assert!(serve(path.clone(), |_| {}).is_err());
        send(&path, &Command::Home).unwrap();
        send(&path, &Command::Launch("kodi".into())).unwrap();
        let t = Duration::from_secs(2);
        assert_eq!(rx.recv_timeout(t).unwrap(), Command::Home);
        assert_eq!(rx.recv_timeout(t).unwrap(), Command::Launch("kodi".into()));
        let _ = std::fs::remove_file(path);
    }
}
