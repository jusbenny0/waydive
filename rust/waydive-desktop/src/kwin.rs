//! Window and pointer queries through KWin (via `kdotool`, which uses KWin
//! scripting over D-Bus). Same commands and parsing as `kwin.py`.
//! All read-only except `activate` and `close`.

use regex::Regex;
use std::sync::LazyLock;
use waydive_core::controller::WindowInfo;
use waydive_core::geometry::Rect;

/// Runs a command and returns stdout, or an error with stderr.
pub type Runner = Box<dyn FnMut(&[&str]) -> Result<String, String> + Send>;

pub fn system_runner() -> Runner {
    Box::new(|cmd: &[&str]| {
        let out = std::process::Command::new(cmd[0]).args(&cmd[1..]).output().map_err(|e| format!("{}: {e}", cmd[0]))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(format!("{} failed: {}", cmd[0], err.trim().chars().take(200).collect::<String>()));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    })
}

static POS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Position:\s*(-?[\d.]+),(-?[\d.]+)").unwrap());
static GEO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Geometry:\s*([\d.]+)x([\d.]+)").unwrap());
static MOUSE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"x:(-?\d+)\s+y:(-?\d+)").unwrap());

pub fn parse_geometry(text: &str) -> Result<Rect, String> {
    let (Some(p), Some(g)) = (POS.captures(text), GEO.captures(text)) else {
        return Err(format!("unexpected kdotool geometry output: {text:?}"));
    };
    let f = |c: &regex::Captures, i: usize| c[i].parse::<f64>().map_err(|e: std::num::ParseFloatError| e.to_string());
    Ok(Rect::new(f(&p, 1)?, f(&p, 2)?, f(&g, 1)?, f(&g, 2)?))
}

pub fn parse_mouse(text: &str) -> Result<(i64, i64), String> {
    let m = MOUSE.captures(text).ok_or_else(|| format!("unexpected kdotool mouse output: {text:?}"))?;
    Ok((m[1].parse().map_err(|e: std::num::ParseIntError| e.to_string())?, m[2].parse().map_err(|e: std::num::ParseIntError| e.to_string())?))
}

pub struct KWin {
    run: Runner,
}

impl KWin {
    pub fn new(run: Runner) -> Self {
        Self { run }
    }

    fn kd(&mut self, args: &[&str]) -> Result<String, String> {
        let mut cmd = vec!["kdotool"];
        cmd.extend_from_slice(args);
        (self.run)(&cmd).map(|s| s.trim().to_string())
    }

    pub fn active_window(&mut self) -> Result<WindowInfo, String> {
        let wid = self.kd(&["getactivewindow"])?;
        self.window(&wid)
    }

    pub fn window(&mut self, wid: &str) -> Result<WindowInfo, String> {
        let title = self.kd(&["getwindowname", wid])?;
        let wm_class = self.kd(&["getwindowclassname", wid])?;
        let pid = self.kd(&["getwindowpid", wid])?.parse().unwrap_or(0);
        let frame = parse_geometry(&self.kd(&["getwindowgeometry", wid])?)?;
        Ok(WindowInfo { id: wid.into(), title, wm_class, pid, frame })
    }

    pub fn find(&mut self, pattern: &str, by_class: bool) -> Result<Vec<String>, String> {
        let out = self.kd(&["search", if by_class { "--class" } else { "--name" }, pattern])?;
        Ok(out.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect())
    }

    pub fn activate(&mut self, wid: &str) -> Result<(), String> {
        self.kd(&["windowactivate", wid]).map(|_| ())
    }

    pub fn close(&mut self, wid: &str) -> Result<(), String> {
        self.kd(&["windowclose", wid]).map(|_| ())
    }

    pub fn pointer(&mut self) -> Result<(i64, i64), String> {
        parse_mouse(&self.kd(&["getmouselocation"])?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn parses_kdotool_output() {
        let g = "Window {6ea4}\n  Position: 386,0\n  Geometry: 762.4000000000001x864\n";
        assert_eq!(parse_geometry(g).unwrap(), Rect::new(386.0, 0.0, 762.4000000000001, 864.0));
        assert_eq!(parse_geometry("Position: -12,5\nGeometry: 10x20").unwrap(), Rect::new(-12.0, 5.0, 10.0, 20.0));
        assert!(parse_geometry("nothing").is_err());
        assert_eq!(parse_mouse("x:948 y:663 screen:0 window:{3268}").unwrap(), (948, 663));
        assert!(parse_mouse("x: y:").is_err());
    }

    #[test]
    fn active_window_from_fake_kdotool() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let s2 = seen.clone();
        let mut k = KWin::new(Box::new(move |cmd: &[&str]| {
            s2.lock().unwrap().push(cmd.join(" "));
            Ok(match cmd[1] {
                "getactivewindow" => "{abc}\n".into(),
                "getwindowname" => "Documents — Dolphin\n".into(),
                "getwindowclassname" => "org.kde.dolphin\n".into(),
                "getwindowpid" => "4242\n".into(),
                "getwindowgeometry" => "Window {abc}\n  Position: 446,286\n  Geometry: 800x628\n".into(),
                "search" => "{a}\n{b}\n\n".into(),
                _ => String::new(),
            })
        }));
        let w = k.active_window().unwrap();
        assert_eq!((w.id.as_str(), w.wm_class.as_str(), w.pid), ("{abc}", "org.kde.dolphin", 4242));
        assert_eq!(w.frame, Rect::new(446.0, 286.0, 800.0, 628.0));
        assert_eq!(k.find("dolphin", true).unwrap(), ["{a}", "{b}"]);
        assert_eq!(seen.lock().unwrap().last().unwrap(), "kdotool search --class dolphin");
    }
}
