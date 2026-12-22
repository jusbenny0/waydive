//! Fakes for testing code built on the controller without a desktop.

use crate::controller::{Capture, Confirmer, PResult, Platform, WindowInfo};
use crate::geometry::Rect;
use crate::safety::{ActionContext, Verdict};
use crate::tree::{Node, Snapshot};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex as M};

pub fn node(id: u32, role: &str, name: &str, r: (f64, f64, f64, f64), states: &[&str]) -> Node {
    Node {
        id,
        role: role.into(),
        name: name.into(),
        bbox: Rect::new(r.0, r.1, r.2, r.3),
        states: states.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>(),
        actions: vec![],
        editable: false,
        text: String::new(),
        depth: 1,
        handle: format!("h{id}"),
    }
}

/// Records calls; window and tree are set by the test.
#[derive(Clone, Default)]
pub struct Fake {
    pub calls: Arc<M<Vec<String>>>,
    pub win: Arc<M<WindowInfo>>,
    pub nodes: Vec<Node>,
    pub atspi_ok: bool,
    /// The first `popup` nodes belong to an open popup.
    pub popup: usize,
    /// Window that becomes active right after the next screenshot.
    pub switch_after_shot: Arc<M<Option<WindowInfo>>>,
    /// Keyboard focus answers, used front to back (the last one repeats); empty = unknown.
    pub focus: Arc<M<Vec<(bool, Option<f64>)>>>,
}

impl Fake {
    pub fn new(class: &str, nodes: Vec<Node>) -> Self {
        let w = WindowInfo { id: "w1".into(), title: "Documents — Dolphin".into(), wm_class: class.into(), pid: 1, frame: Rect::new(0.0, 0.0, 800.0, 600.0) };
        Self { win: Arc::new(M::new(w)), nodes, atspi_ok: true, ..Default::default() }
    }
    fn log(&self, s: String) {
        self.calls.lock().unwrap().push(s);
    }
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl Platform for Fake {
    fn active_window(&mut self) -> PResult<WindowInfo> {
        Ok(self.win.lock().unwrap().clone())
    }
    fn snapshot(&mut self, win: &WindowInfo, _: usize) -> PResult<Snapshot> {
        Ok(Snapshot { window_title: win.title.clone(), app: "dolphin".into(), nodes: self.nodes.clone(), popup_nodes: self.popup, ..Default::default() })
    }
    fn do_default_action(&mut self, n: &Node) -> Option<String> {
        self.log(format!("action {}", n.id));
        self.atspi_ok.then(|| "Press".to_string())
    }
    fn grab_focus(&mut self, n: &Node) -> bool {
        self.log(format!("focus {}", n.id));
        true
    }
    fn insert_text(&mut self, n: &Node, t: &str) -> bool {
        self.log(format!("insert {} {t}", n.id));
        self.atspi_ok
    }
    fn click(&mut self, x: i64, y: i64, b: &str, c: u32) -> PResult<()> {
        self.log(format!("click {x},{y} {b} {c}"));
        Ok(())
    }
    fn scroll(&mut self, x: i64, y: i64, a: i32) -> PResult<()> {
        self.log(format!("scroll {x},{y} {a}"));
        Ok(())
    }
    fn key(&mut self, c: &str) -> PResult<()> {
        self.log(format!("key {c}"));
        Ok(())
    }
    fn type_ascii(&mut self, t: &str) -> PResult<()> {
        self.log(format!("keys {t}"));
        Ok(())
    }
    fn paste(&mut self, t: &str, term: bool) -> PResult<()> {
        self.log(format!("paste {t} terminal={term}"));
        Ok(())
    }
    fn launch(&mut self, id: &str) -> PResult<()> {
        self.log(format!("launch {id}"));
        Ok(())
    }
    fn open(&mut self, p: &str) -> PResult<()> {
        self.log(format!("open {p}"));
        Ok(())
    }
    fn find_windows(&mut self, p: &str, _: bool) -> PResult<Vec<String>> {
        Ok(if p == "dolphin" { vec!["w1".into()] } else { vec![] })
    }
    fn app_actions(&mut self, _: &WindowInfo) -> PResult<Vec<crate::controller::AppAction>> {
        use crate::controller::AppAction;
        Ok(vec![
            AppAction { name: "create_dir".into(), text: "Vytvořit složku".into(), enabled: true, checked: None },
            AppAction { name: "show_hidden_files".into(), text: "Show Hidden Files".into(), enabled: true, checked: Some(false) },
            AppAction { name: "move_to_trash".into(), text: "Move to Trash".into(), enabled: true, checked: None },
        ])
    }
    fn trigger_app_action(&mut self, _: &WindowInfo, n: &str) -> PResult<()> {
        self.log(format!("app_action {n}"));
        Ok(())
    }
    fn list_windows(&mut self) -> PResult<Vec<WindowInfo>> {
        Ok(vec![self.win.lock().unwrap().clone()])
    }
    fn activate(&mut self, w: &str) -> PResult<()> {
        self.log(format!("activate {w}"));
        Ok(())
    }
    fn keyboard_focus(&mut self, _: &WindowInfo) -> Option<(bool, Option<f64>)> {
        let mut f = self.focus.lock().unwrap();
        if f.len() > 1 { Some(f.remove(0)) } else { f.first().cloned() }
    }
    fn screenshot(&mut self, win: &WindowInfo, _: Option<u32>) -> PResult<Capture> {
        self.log("screenshot".into());
        if let Some(next) = self.switch_after_shot.lock().unwrap().take() {
            *self.win.lock().unwrap() = next;
        }
        let a = win.frame;
        Ok(Capture { png: vec![0x89, b'P', b'N', b'G'], size: (a.w as u32 / 2, a.h as u32 / 2), raw_size: (a.w as u32, a.h as u32), area: a })
    }
}

pub struct Answer(pub bool, pub Arc<M<u32>>);
impl Confirmer for Answer {
    fn confirm(&self, _: &ActionContext, _: &Verdict) -> bool {
        *self.1.lock().unwrap() += 1;
        self.0
    }
}

