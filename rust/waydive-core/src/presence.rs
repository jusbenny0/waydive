//! Someone watching Waydive work (the voice window): told before every input
//! where it will happen, and may hold it back (its cursor is still flying
//! there, or the user has taken the mouse and Waydive waits) or cancel it.
//!
//! Without a watcher nothing changes and nothing waits.

use serde_json::json;
use std::time::Duration;

pub trait Presence: Send + Sync {
    /// Called after the safety check and before the input. `Ok` = go on,
    /// `Err(reason)` = do not do it.
    fn before(&self, kind: &str, at: Option<(i64, i64)>, desc: &str) -> Result<(), String>;
}

pub struct NoPresence;

impl Presence for NoPresence {
    fn before(&self, _: &str, _: Option<(i64, i64)>, _: &str) -> Result<(), String> {
        Ok(())
    }
}

/// One JSON line per action over a Unix socket, answered with one line:
/// `go`, or `cancel <reason>`. If nobody listens (the window was closed),
/// the action goes on: the watcher is an extra, not a safety gate.
#[cfg(unix)]
pub struct SocketPresence {
    pub path: std::path::PathBuf,
    /// Longest wait for an answer (a paused user may take a while).
    pub max_wait: Duration,
}

#[cfg(unix)]
impl Presence for SocketPresence {
    fn before(&self, kind: &str, at: Option<(i64, i64)>, desc: &str) -> Result<(), String> {
        use std::io::{BufRead, BufReader, Write};
        let Ok(mut s) = std::os::unix::net::UnixStream::connect(&self.path) else {
            return Ok(());
        };
        let msg = json!({"kind": kind, "x": at.map(|p| p.0), "y": at.map(|p| p.1), "desc": desc});
        if writeln!(s, "{msg}").is_err() {
            return Ok(());
        }
        let _ = s.set_read_timeout(Some(self.max_wait));
        let mut line = String::new();
        match BufReader::new(s).read_line(&mut line) {
            Ok(0) => Ok(()), // watcher went away
            Ok(_) => answer(&line),
            Err(_) => Err(format!("no answer from the watching window in {} s", self.max_wait.as_secs())),
        }
    }
}

/// `go` → Ok, `cancel …` → Err(reason).
pub fn answer(line: &str) -> Result<(), String> {
    let l = line.trim();
    if l == "go" || l.is_empty() {
        return Ok(());
    }
    let reason = l.strip_prefix("cancel").map(str::trim).filter(|r| !r.is_empty()).unwrap_or("cancelled by the user");
    Err(reason.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers() {
        assert_eq!(answer("go\n"), Ok(()));
        assert_eq!(answer("cancel\n"), Err("cancelled by the user".into()));
        assert_eq!(answer("cancel the user stopped it"), Err("the user stopped it".into()));
    }

    #[cfg(unix)]
    #[test]
    fn socket_round_trip_and_absent_watcher() {
        use std::io::{BufRead, BufReader, Write};
        let dir = std::env::temp_dir().join(format!("waydive-presence-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("s");
        let _ = std::fs::remove_file(&path);
        let p = SocketPresence { path: path.clone(), max_wait: Duration::from_secs(5) };
        // nobody listens: go on
        assert_eq!(p.before("click", Some((1, 2)), "x"), Ok(()));
        let l = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let h = std::thread::spawn(move || {
            let mut got = vec![];
            for reply in ["go", "cancel paused"] {
                let (s, _) = l.accept().unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                got.push(line);
                writeln!(&s, "{reply}").unwrap();
            }
            got
        });
        assert_eq!(p.before("click", Some((10, 20)), "left click"), Ok(()));
        assert_eq!(p.before("key", None, "press ctrl+s"), Err("paused".into()));
        let got = h.join().unwrap();
        let v: serde_json::Value = serde_json::from_str(&got[0]).unwrap();
        assert_eq!((v["kind"].as_str(), v["x"].as_i64(), v["y"].as_i64()), (Some("click"), Some(10), Some(20)));
        let v: serde_json::Value = serde_json::from_str(&got[1]).unwrap();
        assert!(v["x"].is_null());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
