//! Local audit log (JSON lines). Nothing leaves the machine. Typed text is
//! never written, only its length. Same format as `audit.py`:
//! `$XDG_STATE_HOME/waydive/audit-YYYY-MM-DD.jsonl`, directory mode 0700.

use serde_json::{Map, Value};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

pub const REDACT_KEYS: &[&str] = &["text", "value", "password"];

/// String fields named text/value/password become `<name>_len`.
pub fn redact(fields: Value) -> Map<String, Value> {
    let mut out = Map::new();
    if let Value::Object(m) = fields {
        for (k, v) in m {
            match v {
                Value::String(s) if REDACT_KEYS.contains(&k.as_str()) => {
                    out.insert(format!("{k}_len"), Value::from(s.chars().count()));
                }
                v => {
                    out.insert(k, v);
                }
            }
        }
    }
    out
}

pub fn record(event: &str, fields: Value, ts: f64) -> String {
    let mut rec = Map::new();
    rec.insert("ts".into(), Value::from((ts * 1000.0).round() / 1000.0));
    rec.insert("event".into(), Value::from(event));
    rec.extend(redact(fields));
    Value::Object(rec).to_string()
}

pub trait Audit: Send + Sync {
    fn write(&self, event: &str, fields: Value);
}

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Writes to `<dir>/audit-YYYY-MM-DD.jsonl`; errors are ignored (logging must
/// never break an action).
pub struct FileAudit {
    pub dir: PathBuf,
}

impl FileAudit {
    pub fn default_dir() -> PathBuf {
        if cfg!(windows) {
            // %LOCALAPPDATA%\waydive (HOME is usually unset on Windows)
            if let Some(d) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
                return PathBuf::from(d).join("waydive");
            }
        }
        let base = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default()).join(".local/state"));
        base.join("waydive")
    }

    pub fn open(dir: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self { dir })
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(format!("audit-{}.jsonl", today()))
    }
}

/// Local date as YYYY-MM-DD (via `date`, to avoid a time-zone dependency).
fn today() -> String {
    std::process::Command::new("date")
        .arg("+%Y-%m-%d")
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| s.len() == 10)
        .unwrap_or_else(|| "unknown".into())
}

impl Audit for FileAudit {
    fn write(&self, event: &str, fields: Value) {
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(self.path()) {
            let _ = writeln!(f, "{}", record(event, fields, now()));
        }
    }
}

/// In-memory log for tests.
#[derive(Clone, Default)]
pub struct MemoryAudit(pub Arc<Mutex<Vec<String>>>);

impl MemoryAudit {
    pub fn dump(&self) -> String {
        self.0.lock().unwrap().join("\n")
    }
}

impl Audit for MemoryAudit {
    fn write(&self, event: &str, fields: Value) {
        self.0.lock().unwrap().push(record(event, fields, now()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn text_is_reduced_to_length() {
        let r = record("type", json!({"text": "tajné heslo", "method": "paste", "count": 2}), 1.23456);
        let v: Value = serde_json::from_str(&r).unwrap();
        assert_eq!(v["text_len"], 11);
        assert_eq!(v["method"], "paste");
        assert_eq!(v["ts"], 1.235);
        assert!(v.get("text").is_none() && !r.contains("tajné"));
    }

    #[test]
    fn file_log_appends_with_private_dir() {
        let dir = std::env::temp_dir().join(format!("waydive-audit-{}", std::process::id()));
        let a = FileAudit::open(dir.clone()).unwrap();
        a.write("observe", json!({"nodes": 3}));
        a.write("type", json!({"text": "x"}));
        let s = std::fs::read_to_string(a.path()).unwrap();
        assert_eq!(s.lines().count(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        }
        std::fs::remove_dir_all(dir).ok();
    }
}
