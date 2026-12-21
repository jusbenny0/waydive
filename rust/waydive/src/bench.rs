//! Benchmark, port of `bench/`. Nothing touches the desktop without `--live`.
//!
//!   waydive bench check [--base-url URL]       environment only
//!   waydive bench synthetic                    model on a generated image, no desktop
//!   waydive bench tasks [--decider scripted|local] [--live]
//!   waydive bench grounding --live             screenshot + tree, no input events
//!
//! Results go to `bench-results/` as JSON plus a Markdown table on stdout.

use crate::agent::{fit_capture, run_task};
use crate::vlm::{get_json, Decider, Endpoint, LocalVlm, Mode, Observation, Profile};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use waydive_core::controller::{Capture, Controller, Platform};
use waydive_core::geometry::{image_point_to_global, Rect};
use waydive_core::tree::{Node, Snapshot};
use waydive_desktop::kwin::KWin;

pub fn which(tool: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(tool).is_file()))
}

pub fn median(v: &[f64]) -> f64 {
    if v.is_empty() {
        return 0.0;
    }
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    let n = s.len();
    if n % 2 == 1 { s[n / 2] } else { (s[n / 2 - 1] + s[n / 2]) / 2.0 }
}

fn timestamp() -> String {
    std::process::Command::new("date").arg("+%Y%m%d-%H%M%S").output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_else(|| "now".into())
}

fn save(kind: &str, v: &Value) -> Result<PathBuf, String> {
    std::fs::create_dir_all("bench-results").map_err(|e| e.to_string())?;
    let p = PathBuf::from(format!("bench-results/{kind}-{}.json", timestamp()));
    std::fs::write(&p, serde_json::to_string_pretty(v).unwrap()).map_err(|e| e.to_string())?;
    Ok(p)
}

// ------------------------------------------------------------------ check

pub fn env_report(base_url: Option<&str>) -> Vec<(String, bool, String)> {
    let mut rows: Vec<(String, bool, String)> = ["kdotool", "spectacle", "wl-copy", "wl-paste", "zenity", "kstart", "kioclient", "dolphin", "systemsettings", "kate"]
        .iter().map(|t| (t.to_string(), which(t), String::new())).collect();
    let uinput = std::fs::OpenOptions::new().write(true).open("/dev/uinput");
    rows.push(("/dev/uinput writable".into(), uinput.is_ok(), uinput.err().map(|e| e.to_string()).unwrap_or_default()));
    let bus = std::process::Command::new("busctl").args(["--user", "status", "org.a11y.Bus"]).output();
    rows.push(("org.a11y.Bus".into(), bus.as_ref().is_ok_and(|o| o.status.success()), String::new()));
    if let Some(url) = base_url {
        let r = Endpoint::parse(url).and_then(|ep| get_json(&ep, "/models", Duration::from_secs(3)));
        rows.push(match r {
            Ok(v) => {
                let ids: Vec<&str> = v["data"].as_array().map(|a| a.iter().filter_map(|m| m["id"].as_str()).take(8).collect()).unwrap_or_default();
                (format!("endpoint {url}"), true, ids.join(", "))
            }
            Err(e) => (format!("endpoint {url}"), false, e.chars().take(80).collect()),
        });
    }
    rows
}

// -------------------------------------------------------------- synthetic

pub const LABELS: [&str; 15] = ["Back", "Forward", "Home", "Search", "Split", "New Folder", "Delete", "Rename",
    "Properties", "Copy", "Paste", "Settings", "Close", "Open Terminal", "Sort by Name"];

pub const TREE_GOALS: [(&str, &str); 5] = [("Create a new folder", "New Folder"), ("Go back to the previous folder", "Back"),
    ("Open a terminal here", "Open Terminal"), ("Rename the selected file", "Rename"), ("Show the file properties", "Properties")];

/// Deterministic jitter (Python used `random.seed(1)`; exact positions differ, the layout rule is the same).
struct Lcg(u64);
impl Lcg {
    fn upto(&mut self, n: u32) -> u32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) % (n as u64 + 1)) as u32
    }
}

pub fn synthetic_layout() -> Vec<(&'static str, Rect)> {
    let mut r = Lcg(1);
    LABELS.iter().enumerate().map(|(i, l)| {
        let x = 40 + (i as u32 % 5) * 245 + r.upto(40);
        let y = 80 + (i as u32 / 5) * 220 + r.upto(80);
        (*l, Rect::new(x as f64, y as f64, 150.0, 40.0))
    }).collect()
}

pub fn synthetic_image(boxes: &[(&str, Rect)], (w, h): (u32, u32)) -> Result<Vec<u8>, String> {
    use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
    let mut img = image::RgbImage::from_pixel(w, h, image::Rgb([239, 240, 241]));
    let font = ["/usr/share/fonts/noto/NotoSans-Regular.ttf", "/usr/share/fonts/TTF/DejaVuSans.ttf"]
        .iter().find_map(|p| std::fs::read(p).ok()).and_then(|d| FontVec::try_from_vec(d).ok())
        .ok_or("no font found (NotoSans or DejaVuSans)")?;
    let scaled = font.as_scaled(PxScale::from(16.0 * 1.33));
    for (label, r) in boxes {
        let (x0, y0, x1, y1) = (r.x as u32, r.y as u32, (r.x + r.w) as u32, (r.y + r.h) as u32);
        for y in y0..=y1 {
            for x in x0..=x1 {
                let edge = x == x0 || x == x1 || y == y0 || y == y1;
                img.put_pixel(x, y, image::Rgb(if edge { [160, 160, 160] } else { [252, 252, 252] }));
            }
        }
        let mut pen = x0 as f32 + 12.0;
        let base = y0 as f32 + 10.0 + scaled.ascent();
        for c in label.chars() {
            let g = scaled.scaled_glyph(c);
            let adv = scaled.h_advance(g.id);
            let g = ab_glyph::Glyph { position: ab_glyph::point(pen, base), ..g };
            if let Some(o) = font.outline_glyph(g) {
                let b = o.px_bounds();
                o.draw(|gx, gy, cov| {
                    let (px, py) = (b.min.x as i64 + gx as i64, b.min.y as i64 + gy as i64);
                    if px >= 0 && py >= 0 && (px as u32) < w && (py as u32) < h {
                        let p = img.get_pixel_mut(px as u32, py as u32);
                        for k in 0..3 {
                            p.0[k] = (p.0[k] as f32 * (1.0 - cov) + 30.0 * cov) as u8;
                        }
                    }
                });
            }
            pen += adv;
        }
    }
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(out)
}

#[derive(Debug, Default, Clone)]
pub struct SyntheticResult {
    pub grounding_hits: u32,
    pub grounding_total: u32,
    pub grounding_median_s: f64,
    pub tree_ok: u32,
    pub tree_total: u32,
    pub tree_median_s: f64,
}

pub fn synthetic(model: &str, base_url: &str, profile: Profile, log: &mut dyn FnMut(String)) -> Result<SyntheticResult, String> {
    let (w, h) = (1280, 800);
    let boxes = synthetic_layout();
    let cap = Capture { png: synthetic_image(&boxes, (w, h))?, size: (w, h), raw_size: (w, h), area: Rect::new(0.0, 0.0, w as f64, h as f64) };
    let mut m = LocalVlm::new(model, base_url, profile, Mode::Vision)?;
    m.max_tokens = 64;
    let mut res = SyntheticResult { grounding_total: boxes.len() as u32, tree_total: TREE_GOALS.len() as u32, ..Default::default() };
    let mut times = vec![];
    for (label, r) in &boxes {
        let (pt, dt, raw) = m.ground(&cap, &format!("the button '{label}'"))?;
        let ok = pt.is_some_and(|(x, y)| r.contains(x, y));
        res.grounding_hits += ok as u32;
        times.push(dt);
        log(format!("{} {dt:5.2}s {label:14} -> {pt:?} raw={:?}", if ok { "HIT " } else { "MISS" }, raw.trim().chars().take(60).collect::<String>()));
    }
    res.grounding_median_s = median(&times);
    log(format!("grounding: {}/{} hits, median {:.2}s, first {:.2}s", res.grounding_hits, res.grounding_total, res.grounding_median_s, times.first().unwrap_or(&0.0)));

    let nodes: Vec<Node> = boxes.iter().enumerate().map(|(i, (l, r))| Node {
        id: i as u32 + 1, role: "push button".into(), name: l.to_string(), bbox: *r, actions: vec!["Press".into()], ..Default::default()
    }).collect();
    let snap = Snapshot { window_title: "synthetic — Dolphin".into(), app: "dolphin".into(), nodes, ..Default::default() };
    let mut mt = LocalVlm::new(model, base_url, profile, Mode::Tree)?;
    mt.max_tokens = 64;
    let mut tt = vec![];
    for (goal, want) in TREE_GOALS {
        let d = mt.decide(&Observation { task: goal.into(), snapshot: Some(snap.clone()), capture: None }, &[])?;
        let got = d.action.element.and_then(|e| snap.by_id(e)).map(|n| n.name.as_str());
        res.tree_ok += (got == Some(want)) as u32;
        tt.push(d.seconds);
        log(format!("{} {:5.2}s {goal:?} -> {} {got:?} (in {:?}, out {:?} tok)", if got == Some(want) { "OK  " } else { "BAD " }, d.seconds, d.action.kind, d.input_tokens, d.output_tokens));
    }
    res.tree_median_s = median(&tt);
    log(format!("tree decisions: {}/{}, median {:.2}s", res.tree_ok, res.tree_total, res.tree_median_s));
    Ok(res)
}

// ------------------------------------------------------------------ tasks

pub const KATE_TEXT: &str = "Ahoj z KDE, příliš žluťoučký kůň";
pub const TEARDOWN_CLASSES: [&str; 3] = ["dolphin", "systemsettings", "kate"];

pub fn sandbox() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("waydive-bench")
}

/// Live context: the controller plus KWin for setup, checks and teardown.
pub struct Live<P: Platform> {
    pub desk: Controller<P>,
    pub kwin: KWin,
    pub dir: PathBuf,
}

type Step<P> = fn(&mut Live<P>) -> Result<(), String>;
type Check<P> = fn(&mut Live<P>) -> bool;

pub struct Task<P: Platform> {
    pub id: &'static str,
    pub goal: String,
    pub setup: Step<P>,
    pub check: Check<P>,
    pub scripted: Step<P>,
    pub requires: &'static [&'static str],
}

impl<P: Platform> Task<P> {
    pub fn missing(&self) -> Vec<&'static str> {
        self.requires.iter().copied().filter(|r| !which(r)).collect()
    }
}

static SETTINGS_BASELINE: AtomicUsize = AtomicUsize::new(0);

fn list_items<P: Platform>(l: &mut Live<P>) -> usize {
    l.desk.observe(400).map(|s| s.nodes.iter().filter(|n| n.role == "list item").count()).unwrap_or(0)
}

/// The search worked when a field shows 'mouse' or, for Qt Quick fields whose
/// text AT-SPI reports as empty (live 21. 12.), when the module list got
/// shorter than before typing and still has an item named like 'mouse'.
fn settings_filtered<P: Platform>(l: &mut Live<P>) -> bool {
    let Ok(s) = l.desk.observe(400) else { return false };
    if s.nodes.iter().any(|n| n.editable && n.text.to_lowercase().contains("mouse")) {
        return true;
    }
    let items: Vec<&Node> = s.nodes.iter().filter(|n| n.role == "list item").collect();
    let base = SETTINGS_BASELINE.load(Ordering::Relaxed);
    base > 0 && items.len() < base && items.iter().any(|n| n.name.to_lowercase().contains("mouse"))
}

pub fn wait(mut cond: impl FnMut() -> bool, timeout: Duration) -> bool {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    false
}

/// Recreate the sandbox. Refuses any folder not named `waydive-bench`.
pub fn reset_sandbox(dir: &Path) -> Result<(), String> {
    if dir.file_name().and_then(|n| n.to_str()) != Some("waydive-bench") {
        return Err(format!("refusing to reset {}", dir.display()));
    }
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::create_dir_all(dir.join("projekty/web")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(dir.join("dokumenty")).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("dokumenty/poznamka.txt"), "").map_err(|e| e.to_string())
}

fn active<P: Platform>(l: &mut Live<P>, class: &str, title: &str) -> bool {
    let Ok(w) = l.kwin.active_window() else { return false };
    let title_ok = title.is_empty() || regex::RegexBuilder::new(title).case_insensitive(true).build().is_ok_and(|r| r.is_match(&w.title));
    (class.is_empty() || w.wm_class.to_lowercase().contains(&class.to_lowercase())) && title_ok
}

fn spawn(cmd: &[&str]) -> Result<(), String> {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(cmd[0]).args(&cmd[1..]).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null()).process_group(0).spawn().map(|_| ()).map_err(|e| format!("{}: {e}", cmd[0]))
}

fn open_dolphin<P: Platform>(l: &mut Live<P>, path: &Path) -> Result<(), String> {
    spawn(&["dolphin", "--new-window", &path.to_string_lossy()])?;
    let name = regex::escape(&path.file_name().unwrap_or_default().to_string_lossy());
    wait(|| active(l, "dolphin", &name), Duration::from_secs(8));
    Ok(())
}

fn find_item(snap: &Snapshot, name: &str) -> Result<u32, String> {
    snap.nodes.iter().find(|n| n.name == name && (n.role == "list item" || n.role == "table cell")).map(|n| n.id).ok_or_else(|| format!("no item {name:?}"))
}

fn first_editable(snap: &Snapshot) -> Result<u32, String> {
    snap.nodes.iter().find(|n| n.editable).map(|n| n.id).ok_or_else(|| "no editable field".into())
}

pub fn tasks<P: Platform>() -> Vec<Task<P>> {
    vec![
        Task {
            id: "dolphin-open-folder",
            goal: "In the open Dolphin window, open the folder 'projekty' and inside it the folder 'web'.".into(),
            setup: |l| { reset_sandbox(&l.dir)?; let d = l.dir.clone(); open_dolphin(l, &d) },
            check: |l| wait(|| active(l, "dolphin", r"^web\b"), Duration::from_secs(3)),
            scripted: |l| {
                let id = find_item(&l.desk.observe(400).map_err(|e| e.to_string())?, "projekty")?;
                l.desk.click(Some(id), None, "left", 2).map_err(|e| e.to_string())?;
                wait(|| active(l, "dolphin", "projekty"), Duration::from_secs(4));
                let id = find_item(&l.desk.observe(400).map_err(|e| e.to_string())?, "web")?;
                l.desk.click(Some(id), None, "left", 2).map(|_| ()).map_err(|e| e.to_string())
            },
            requires: &["dolphin"],
        },
        Task {
            id: "dolphin-new-folder",
            goal: "In the open Dolphin window, create a new folder named 'pokus-123'.".into(),
            setup: |l| { reset_sandbox(&l.dir)?; let d = l.dir.join("dokumenty"); open_dolphin(l, &d) },
            check: |l| { let p = l.dir.join("dokumenty/pokus-123"); wait(|| p.is_dir(), Duration::from_secs(3)) },
            // F10 / Ctrl+Shift+N did not open the dialog in Python nor in Rust
            // (live 20. and 21. 12.); live-tests.sh dumps the app's toplevels after F10.
            // The menu action over D-Bus; F10 as a fallback for non-KDE builds.
            scripted: |l| {
                if l.desk.app_action("create_dir").is_err() {
                    l.desk.key("f10").map_err(|e| e.to_string())?;
                }
                wait(|| active(l, "", "folder|složk"), Duration::from_secs(4));
                let id = first_editable(&l.desk.observe(400).map_err(|e| e.to_string())?)?;
                // the dialog preselects the default name; paste replaces the selection
                l.desk.type_text("pokus-123", Some(id), true, "paste").map(|_| ()).map_err(|e| e.to_string())
            },
            requires: &["dolphin"],
        },
        Task {
            id: "dolphin-paste-path",
            goal: "In the open Dolphin window, go to the folder 'projekty/web' by typing its path into the location bar.".into(),
            setup: |l| { reset_sandbox(&l.dir)?; let d = l.dir.clone(); open_dolphin(l, &d) },
            check: |l| wait(|| active(l, "dolphin", r"^web\b"), Duration::from_secs(3)),
            scripted: |l| {
                l.desk.key("ctrl+l").map_err(|e| e.to_string())?;
                std::thread::sleep(Duration::from_millis(300));
                let path = l.dir.join("projekty/web").to_string_lossy().to_string();
                // paste on purpose: checks that the user's clipboard comes back unchanged
                l.desk.type_text(&path, None, true, "paste").map(|_| ()).map_err(|e| e.to_string())
            },
            requires: &["dolphin"],
        },
        Task {
            id: "kate-type-save",
            goal: format!("In the open Kate window, type the text '{KATE_TEXT}' into the document and save it with Ctrl+S."),
            setup: |l| {
                reset_sandbox(&l.dir)?;
                spawn(&["kate", "--new", &l.dir.join("dokumenty/poznamka.txt").to_string_lossy()])?;
                wait(|| active(l, "kate", "poznamka"), Duration::from_secs(8));
                Ok(())
            },
            check: |l| { let p = l.dir.join("dokumenty/poznamka.txt"); wait(|| std::fs::read_to_string(&p).is_ok_and(|t| t.contains(KATE_TEXT)), Duration::from_secs(3)) },
            scripted: |l| {
                let doc = l.desk.observe(400).ok().and_then(|s| first_editable(&s).ok());
                l.desk.type_text(KATE_TEXT, doc, false, "auto").map_err(|e| e.to_string())?;
                l.desk.key("ctrl+s").map(|_| ()).map_err(|e| e.to_string())
            },
            requires: &["kate"],
        },
        Task {
            id: "switch-window",
            goal: "Switch to the System Settings window (it is already open behind Dolphin).".into(),
            setup: |l| {
                reset_sandbox(&l.dir)?;
                spawn(&["systemsettings"])?;
                wait(|| active(l, "systemsettings", ""), Duration::from_secs(8));
                let d = l.dir.clone();
                open_dolphin(l, &d)
            },
            check: |l| wait(|| active(l, "systemsettings", ""), Duration::from_secs(3)),
            scripted: |l| l.desk.focus_window("systemsettings", true).map(|_| ()).map_err(|e| e.to_string()),
            requires: &["dolphin", "systemsettings"],
        },
        Task {
            id: "settings-search",
            goal: "In System Settings, type 'mouse' into the search field.".into(),
            setup: |l| {
                spawn(&["systemsettings"])?;
                wait(|| active(l, "systemsettings", ""), Duration::from_secs(8));
                // baseline: list items before searching (stable for 0.5 s)
                let mut last = 0;
                wait(|| { let n = list_items(l); let stable = n > 0 && n == last; last = n; stable }, Duration::from_secs(4));
                SETTINGS_BASELINE.store(last, Ordering::Relaxed);
                Ok(())
            },
            check: |l| wait(|| settings_filtered(l), Duration::from_secs(3)),
            scripted: |l| {
                let id = first_editable(&l.desk.observe(400).map_err(|e| e.to_string())?)?;
                l.desk.type_text("mouse", Some(id), false, "auto").map_err(|e| e.to_string())?;
                if !wait(|| settings_filtered(l), Duration::from_secs(1)) {
                    // Live 21. 12.: AT-SPI insert did not reach the field. Click it
                    // with the real pointer, clear it and type with keys.
                    let snap = l.desk.observe(400).map_err(|e| e.to_string())?;
                    let id = first_editable(&snap)?;
                    let c = snap.by_id(id).map(|n| n.bbox.center()).ok_or("field vanished")?;
                    l.desk.click(None, Some(c), "left", 1).map_err(|e| e.to_string())?;
                    std::thread::sleep(Duration::from_millis(200));
                    l.desk.key("ctrl+a").map_err(|e| e.to_string())?;
                    l.desk.type_text("mouse", None, false, "keys").map_err(|e| e.to_string())?;
                    if !wait(|| settings_filtered(l), Duration::from_secs(2)) {
                        let s = l.desk.observe(400).map_err(|e| e.to_string())?;
                        let named: Vec<String> = s.nodes.iter().filter(|n| n.name.to_lowercase().contains("mouse"))
                            .map(|n| format!("[{}] {} '{}'", n.id, n.role, n.name)).collect();
                        return Err(format!("list not filtered: {} list items now, {} before; named mouse: {}",
                            list_items(l), SETTINGS_BASELINE.load(Ordering::Relaxed), named.join("; ")));
                    }
                }
                Ok(())
            },
            requires: &["systemsettings"],
        },
    ]
}

pub fn select<P: Platform>(spec: &str) -> Result<Vec<Task<P>>, String> {
    let all = tasks::<P>();
    if spec == "all" {
        return Ok(all);
    }
    let want: Vec<&str> = spec.split(',').map(str::trim).collect();
    if let Some(bad) = want.iter().find(|w| !all.iter().any(|t| t.id == **w)) {
        return Err(format!("unknown task {bad:?}"));
    }
    Ok(all.into_iter().filter(|t| want.contains(&t.id)).collect())
}

#[derive(Debug, Clone)]
pub struct Row {
    pub config: String,
    pub task: String,
    pub rep: u32,
    pub ok: bool,
    pub steps: usize,
    pub decide_per_step: f64,
    pub total_s: f64,
    pub error: String,
    pub trace: Vec<Value>,
}

impl Row {
    pub fn total_per_step(&self) -> f64 {
        self.total_s / self.steps.max(1) as f64
    }
    pub fn to_json(&self) -> Value {
        json!({"config": self.config, "task": self.task, "rep": self.rep, "ok": self.ok, "steps": self.steps,
               "decide_per_step": self.decide_per_step, "total_per_step": self.total_per_step(), "total_s": self.total_s,
               "error": self.error, "trace": self.trace})
    }
}

pub fn md_table(rows: &[Row]) -> String {
    let mut out = vec!["| config | task | ok | steps | s/step (decide) | s/step (total) | total s |".to_string(), "|---|---|---|---|---|---|---|".to_string()];
    for r in rows {
        out.push(format!("| {} | {} | {} | {} | {:.2} | {:.2} | {:.1} |", r.config, r.task, if r.ok { "✓" } else { "✗" }, r.steps, r.decide_per_step, r.total_per_step(), r.total_s));
    }
    out.join("\n")
}

fn window_ids<P: Platform>(l: &mut Live<P>) -> Vec<String> {
    l.kwin.find(".", true).unwrap_or_default()
}

/// Teardown: close only benchmark-app windows that appeared during the task.
fn close_new_windows<P: Platform>(l: &mut Live<P>, before: &[String]) {
    for wid in window_ids(l).into_iter().filter(|w| !before.contains(w)) {
        if l.kwin.window(&wid).is_ok_and(|w| TEARDOWN_CLASSES.iter().any(|c| w.wm_class.to_lowercase().contains(c))) {
            let _ = l.kwin.close(&wid);
        }
    }
    std::thread::sleep(Duration::from_millis(500));
}

pub fn run_tasks<P: Platform>(l: &mut Live<P>, tasks: &[Task<P>], mut decider: Option<&mut dyn Decider>, config: &str, mode: Mode, max_steps: u32, repeat: u32) -> Vec<Row> {
    let mut rows = vec![];
    for t in tasks {
        if !t.missing().is_empty() {
            eprintln!("skip {}: needs {}", t.id, t.missing().join(", "));
            continue;
        }
        for rep in 0..repeat {
            let before = window_ids(l);
            if let Err(e) = (t.setup)(l) {
                eprintln!("{} rep{rep}: setup failed: {e}", t.id);
                close_new_windows(l, &before);
                continue;
            }
            std::thread::sleep(Duration::from_millis(800));
            let t0 = Instant::now();
            let (mut err, mut steps, mut trace, mut decide) = (String::new(), 1, vec![], vec![]);
            match decider.as_deref_mut() {
                None => {
                    if let Err(e) = (t.scripted)(l) {
                        err = e;
                        steps = 0;
                    }
                }
                Some(d) => {
                    let res = run_task(&l.desk, d, &t.goal, mode, max_steps, Duration::from_millis(400));
                    steps = res.steps.len();
                    decide = res.steps.iter().map(|s| s.decide_s).collect();
                    trace = res.steps.iter().map(|s| json!({"index": s.index, "action": s.action, "observe_s": s.observe_s, "decide_s": s.decide_s, "act_s": s.act_s, "detail": s.detail})).collect();
                    err = res.error;
                }
            }
            let total_s = t0.elapsed().as_secs_f64();
            let ok = (t.check)(l);
            let decide_per_step = if decide.is_empty() { 0.0 } else { decide.iter().sum::<f64>() / decide.len() as f64 };
            eprintln!("{} rep{rep}: {} {total_s:.1}s {err}", t.id, if ok { "OK" } else { "FAIL" });
            rows.push(Row { config: config.into(), task: t.id.into(), rep, ok, steps, decide_per_step, total_s, error: err, trace });
            close_new_windows(l, &before);
        }
    }
    rows
}

// -------------------------------------------------------------- grounding

pub const GROUNDABLE: [&str; 10] = ["push button", "button", "toggle button", "page tab", "menu item", "check box", "radio button", "list item", "link", "combo box"];

/// Named, unambiguous, big enough elements to ask the model about.
pub fn grounding_targets(snap: &Snapshot, limit: usize) -> Vec<&Node> {
    let t: Vec<&Node> = snap.nodes.iter().filter(|n| GROUNDABLE.contains(&n.role.as_str()) && !n.name.trim().is_empty() && n.bbox.w >= 6.0 && n.bbox.h >= 6.0).collect();
    t.iter().filter(|n| t.iter().filter(|m| m.name == n.name).count() == 1).take(limit).copied().collect()
}

pub fn grounding<P: Platform>(desk: &Controller<P>, model: &LocalVlm, delay: Duration, limit: usize) -> Result<Value, String> {
    eprintln!("switch to the target window; measuring in {}s", delay.as_secs_f64());
    std::thread::sleep(delay);
    let snap = desk.observe(400).map_err(|e| e.to_string())?;
    let raw = desk.screenshot(None).map_err(|e| e.to_string())?;
    let target = model.image_target(raw.raw_size);
    let cap = fit_capture(raw, target, 1280)?;
    let mut rows = vec![];
    for n in grounding_targets(&snap, limit) {
        let (pt, dt, raw) = model.ground(&cap, &format!("the {} '{}'", n.role, n.name))?;
        let g = pt.and_then(|(x, y)| image_point_to_global(x, y, cap.size, cap.area));
        let hit = g.is_some_and(|(x, y)| n.bbox.contains(x as f64, y as f64));
        let dist = g.map(|(x, y)| {
            let (cx, cy) = n.bbox.center();
            (((x - cx).pow(2) + (y - cy).pow(2)) as f64).sqrt()
        });
        eprintln!("{} {dt:5.2}s  {} '{}'", if hit { "HIT " } else { "MISS" }, n.role, n.name);
        rows.push(json!({"element": format!("{} '{}'", n.role, n.name), "hit": hit, "dist_px": dist, "seconds": dt, "raw": raw.chars().take(200).collect::<String>()}));
    }
    Ok(json!({"model": model.name(), "window": snap.app, "rows": rows}))
}

// -------------------------------------------------------------------- CLI

pub const USAGE: &str = "\
usage: waydive bench check [--base-url URL]
       waydive bench synthetic [--model M] [--base-url URL] [--profile P]
       waydive bench tasks [--decider scripted|local] [--mode tree|vision] [--tasks all|id,id]
                           [--repeat N] [--max-steps N] [model options] [--live]
       waydive bench grounding [--limit N] [--delay S] [model options] --live
Nothing touches the desktop without --live.";

#[derive(Debug, Clone)]
pub struct Args {
    pub cmd: String,
    pub model: String,
    pub base_url: String,
    pub base_url_given: bool,
    pub profile: String,
    pub mode: String,
    pub decider: String,
    pub tasks: String,
    pub repeat: u32,
    pub max_steps: u32,
    pub limit: usize,
    pub delay: f64,
    pub live: bool,
}

pub fn parse(args: &[String]) -> Result<Args, String> {
    let mut a = Args {
        cmd: args.first().cloned().ok_or("missing bench command")?,
        model: "qwen3-vl:4b-instruct-q4_K_M".into(), base_url: "http://127.0.0.1:11434/v1".into(), base_url_given: false,
        profile: "qwen-vl".into(), mode: "tree".into(), decider: "local".into(), tasks: "all".into(),
        repeat: 1, max_steps: 8, limit: 15, delay: 3.0, live: false,
    };
    if !["check", "synthetic", "tasks", "grounding"].contains(&a.cmd.as_str()) {
        return Err(format!("unknown bench command {:?}", a.cmd));
    }
    let mut it = args[1..].iter();
    while let Some(o) = it.next() {
        let mut v = || it.next().cloned().ok_or_else(|| format!("{o} needs a value"));
        let num = |s: String| s.parse::<f64>().map_err(|_| format!("{o} needs a number"));
        match o.as_str() {
            "--model" => a.model = v()?,
            "--base-url" => { a.base_url = v()?; a.base_url_given = true }
            "--profile" => a.profile = v()?,
            "--mode" => a.mode = v()?,
            "--decider" => a.decider = v()?,
            "--tasks" => a.tasks = v()?,
            "--repeat" => a.repeat = num(v()?)? as u32,
            "--max-steps" => a.max_steps = num(v()?)? as u32,
            "--limit" => a.limit = num(v()?)? as usize,
            "--delay" => a.delay = num(v()?)?,
            "--live" => a.live = true,
            _ => return Err(format!("unknown option {o}")),
        }
    }
    if !["scripted", "local"].contains(&a.decider.as_str()) {
        return Err(format!("--decider must be scripted or local, not {:?}", a.decider));
    }
    Profile::parse(&a.profile)?;
    Mode::parse(&a.mode)?;
    Ok(a)
}

/// Dry-run description of `tasks`; the same text the CLI prints without --live.
pub fn dry_run_text<P: Platform>(a: &Args, list: &[Task<P>]) -> String {
    let config = config_name(a);
    let mut s = format!("DRY RUN ({config}); add --live to act on the desktop. Would run {}x:\n", a.repeat);
    for t in list {
        let miss = t.missing();
        s += &format!("  {}: {}{}\n", t.id, t.goal, if miss.is_empty() { String::new() } else { format!("  [skipped: needs {}]", miss.join(", ")) });
    }
    s
}

pub fn config_name(a: &Args) -> String {
    if a.decider == "scripted" { "scripted".into() } else { format!("{} {} {}", a.model, a.profile, a.mode) }
}

/// Run a bench command. `live` builds the desktop controller only when needed.
pub fn main<P: Platform>(args: &[String], live: impl FnOnce() -> Result<Controller<P>, String>) -> Result<i32, String> {
    let a = parse(args)?;
    match a.cmd.as_str() {
        "check" => {
            for (name, ok, note) in env_report(a.base_url_given.then_some(a.base_url.as_str())) {
                println!("{}  {name}  {note}", if ok { "ok " } else { "MISSING" });
            }
            println!();
            for t in tasks::<P>() {
                let miss = t.missing();
                println!("task {:22} {}  - {}", t.id, if miss.is_empty() { "ready".into() } else { format!("needs {}", miss.join(", ")) }, t.goal);
            }
            Ok(0)
        }
        "synthetic" => {
            let r = synthetic(&a.model, &a.base_url, Profile::parse(&a.profile)?, &mut |l| println!("{l}"))?;
            println!("| {} | synthetic | grounding {}/{} (median {:.2} s) | tree {}/{} (median {:.2} s) |",
                a.model, r.grounding_hits, r.grounding_total, r.grounding_median_s, r.tree_ok, r.tree_total, r.tree_median_s);
            Ok(0)
        }
        "tasks" => {
            let list = select::<P>(&a.tasks)?;
            if !a.live {
                print!("{}", dry_run_text(&a, &list));
                return Ok(0);
            }
            let mode = Mode::parse(&a.mode)?;
            let mut model = if a.decider == "local" { Some(LocalVlm::new(&a.model, &a.base_url, Profile::parse(&a.profile)?, mode)?) } else { None };
            let mut l = Live { desk: live()?, kwin: KWin::new(waydive_desktop::kwin::system_runner()), dir: sandbox() };
            let rows = run_tasks(&mut l, &list, model.as_mut().map(|m| m as &mut dyn Decider), &config_name(&a), mode, a.max_steps, a.repeat);
            let p = save("tasks", &Value::Array(rows.iter().map(Row::to_json).collect()))?;
            println!("{}", md_table(&rows));
            eprintln!("\nsaved {}", p.display());
            Ok(0)
        }
        "grounding" => {
            if !a.live {
                println!("DRY RUN: with --live this waits --delay seconds (switch to the window you want measured), reads its AT-SPI tree, takes ONE screenshot of it and asks the local model where up to {} named elements are. No clicks or keys are sent.", a.limit);
                return Ok(0);
            }
            let model = LocalVlm::new(&a.model, &a.base_url, Profile::parse(&a.profile)?, Mode::Vision)?;
            let desk = live()?;
            let v = grounding(&desk, &model, Duration::from_secs_f64(a.delay), a.limit)?;
            let p = save("grounding", &v)?;
            let rows = v["rows"].as_array().cloned().unwrap_or_default();
            let hits = rows.iter().filter(|r| r["hit"] == true).count();
            let secs: Vec<f64> = rows.iter().filter_map(|r| r["seconds"].as_f64()).collect();
            println!("| {} | {} | {hits}/{} | {:.2} |", model.name(), rows.len(), rows.len(), median(&secs));
            eprintln!("saved {}", p.display());
            Ok(0)
        }
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use waydive_core::testing::Fake;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// Local OpenAI-style server answering every request with `answer(body)`.
    fn model_server(answer: impl Fn(&Value) -> String + Send + 'static) -> String {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/v1", l.local_addr().unwrap().port());
        std::thread::spawn(move || {
            for conn in l.incoming() {
                let mut s = conn.unwrap();
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut len = 0;
                loop {
                    let mut line = String::new();
                    r.read_line(&mut line).unwrap();
                    if line.to_ascii_lowercase().starts_with("content-length:") {
                        len = line[15..].trim().parse().unwrap();
                    }
                    if line == "\r\n" {
                        break;
                    }
                }
                let mut body = vec![0; len];
                r.read_exact(&mut body).unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap_or(json!({}));
                let reply = json!({"choices": [{"message": {"content": answer(&body)}}], "usage": {"prompt_tokens": 100}}).to_string();
                write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{reply}", reply.len()).unwrap();
            }
        });
        url
    }

    fn prompt_text(body: &Value) -> String {
        let c = &body["messages"].as_array().unwrap().last().unwrap()["content"];
        c.as_str().map(String::from).unwrap_or_else(|| c[0]["text"].as_str().unwrap_or("").to_string())
    }

    #[test]
    fn synthetic_layout_and_image() {
        let b = synthetic_layout();
        assert_eq!(b.len(), 15);
        for (i, (_, r)) in b.iter().enumerate() {
            assert!(r.x + r.w < 1280.0 && r.y + r.h < 800.0);
            for (_, q) in &b[i + 1..] {
                assert!(r.x + r.w < q.x || q.x + q.w < r.x || r.y + r.h < q.y || q.y + q.h < r.y, "boxes overlap");
            }
        }
        assert_eq!(b, synthetic_layout(), "deterministic");
        let png = synthetic_image(&b, (1280, 800)).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgb8();
        let inside = (b[0].1.x as u32 + 14..b[0].1.x as u32 + 60).any(|x| (b[0].1.y as u32 + 12..b[0].1.y as u32 + 30).any(|y| img.get_pixel(x, y).0[0] < 120));
        assert!(inside, "label text drawn");
    }

    #[test]
    fn synthetic_scores_a_perfect_and_a_wrong_model() {
        let boxes = synthetic_layout();
        let b2 = boxes.clone();
        let url = model_server(move |body| {
            let p = prompt_text(body);
            if let Some(task) = p.strip_prefix("Task: ") {
                let goal = task.lines().next().unwrap();
                let want = TREE_GOALS.iter().find(|(g, _)| *g == goal).unwrap().1;
                let id = LABELS.iter().position(|l| *l == want).unwrap() + 1;
                return format!("{{\"action\":\"click\",\"element\":{id}}}");
            }
            let label = p.split('\'').nth(1).unwrap();
            let (cx, cy) = b2.iter().find(|(l, _)| *l == label).unwrap().1.center();
            format!("{{\"point\":[{},{}]}}", cx as f64 / 1280.0 * 1000.0, cy as f64 / 800.0 * 1000.0)
        });
        let mut log = vec![];
        let r = synthetic("m", &url, Profile::QwenVl, &mut |l| log.push(l)).unwrap();
        assert_eq!((r.grounding_hits, r.grounding_total, r.tree_ok, r.tree_total), (15, 15, 5, 5), "{log:#?}");
        let url = model_server(|_| "{\"action\":\"click\",\"element\":1,\"point\":[0,0]}".into());
        let r = synthetic("m", &url, Profile::QwenVl, &mut |_| {}).unwrap();
        assert_eq!((r.grounding_hits, r.tree_ok), (0, 1), "only 'Back' is element 1");
    }

    #[test]
    fn cli_parsing_and_dry_run() {
        let a = parse(&s(&["tasks", "--decider", "scripted", "--tasks", "kate-type-save,switch-window", "--repeat", "2"])).unwrap();
        assert!(!a.live && a.repeat == 2 && config_name(&a) == "scripted");
        let list = select::<Fake>(&a.tasks).unwrap();
        assert_eq!(list.iter().map(|t| t.id).collect::<Vec<_>>(), ["kate-type-save", "switch-window"]);
        let text = dry_run_text(&a, &list);
        assert!(text.starts_with("DRY RUN (scripted); add --live to act on the desktop. Would run 2x:\n  kate-type-save: In the open Kate window"), "{text}");
        assert!(select::<Fake>("nope").is_err());
        assert!(parse(&s(&["tasks", "--decider", "cloud"])).is_err());
        assert!(parse(&s(&["tasks", "--mode", "x"])).is_err());
        assert!(parse(&s(&["fly"])).is_err());
        assert_eq!(config_name(&parse(&s(&["tasks"])).unwrap()), "qwen3-vl:4b-instruct-q4_K_M qwen-vl tree");
    }

    #[test]
    fn dry_runs_never_build_the_desktop() {
        for cmd in [&["tasks"][..], &["tasks", "--decider", "scripted"], &["grounding"]] {
            let code = main::<Fake>(&s(cmd), || panic!("desktop built in a dry run: {cmd:?}")).unwrap();
            assert_eq!(code, 0);
        }
    }

    #[test]
    fn sandbox_reset_is_confined() {
        assert!(reset_sandbox(Path::new("/tmp/not-the-sandbox")).is_err());
        let base = std::env::temp_dir().join(format!("wd-test-{}", std::process::id()));
        let dir = base.join("waydive-bench");
        std::fs::create_dir_all(dir.join("old")).unwrap();
        reset_sandbox(&dir).unwrap();
        assert!(dir.join("projekty/web").is_dir() && dir.join("dokumenty/poznamka.txt").is_file() && !dir.join("old").exists());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn table_targets_and_median() {
        let rows = vec![Row { config: "scripted".into(), task: "t".into(), rep: 0, ok: true, steps: 0, decide_per_step: 0.0, total_s: 1.25, error: String::new(), trace: vec![] }];
        assert!(md_table(&rows).ends_with("| scripted | t | ✓ | 0 | 0.00 | 1.25 | 1.2 |"), "{}", md_table(&rows));
        assert_eq!(median(&[3.0, 1.0, 2.0]), 2.0);
        assert_eq!(median(&[4.0, 1.0]), 2.5);
        let n = |id, role: &str, name: &str, w| Node { id, role: role.into(), name: name.into(), bbox: Rect::new(0.0, 0.0, w, 20.0), ..Default::default() };
        let snap = Snapshot { nodes: vec![n(1, "push button", "OK", 40.0), n(2, "push button", "Copy", 40.0), n(3, "menu item", "Copy", 40.0),
            n(4, "label", "Title", 40.0), n(5, "push button", "x", 3.0), n(6, "push button", " ", 40.0)], ..Default::default() };
        assert_eq!(grounding_targets(&snap, 15).iter().map(|n| n.id).collect::<Vec<_>>(), [1]);
    }
}
