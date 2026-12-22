//! High-level desktop control: observe, act, with safety checks and audit.
//!
//! Port of `controller.py`. Platform independent: everything that touches the
//! desktop goes through [`Platform`], so the whole policy (one action at a
//! time, stale-id check, confirmation, audit, dry run, AT-SPI first) is unit
//! tested with a fake platform. Linux implements it in `waydive-desktop`.

use crate::audit::Audit;
use crate::presence::{NoPresence, Presence};
use crate::geometry::Rect;
use crate::safety::{assess, ActionContext, Verdict};
use crate::tree::{Node, Snapshot};
use serde_json::{json, Value};
use std::sync::{Mutex, TryLockError};
use std::time::Instant;

/// Roles where the AT-SPI action means "activate" (safe instead of a click).
/// For list items "Toggle" only selects, so they get a pointer click.
pub const ACTION_ROLES: &[&str] = &[
    "push button", "button", "toggle button", "check box", "radio button",
    "menu item", "check menu item", "radio menu item", "page tab", "link",
];

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WindowInfo {
    pub id: String,
    pub title: String,
    pub wm_class: String,
    pub pid: u32,
    pub frame: Rect,
}

pub type PResult<T> = Result<T, String>;

/// A menu/toolbar action an app exports (KDE apps over D-Bus).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AppAction {
    /// Stable id, e.g. `create_dir`.
    pub name: String,
    /// Label as in the menu, e.g. "Create Folder".
    pub text: String,
    pub enabled: bool,
    /// For checkable actions (e.g. "Show Hidden Files"): checked or not.
    pub checked: Option<bool>,
}

/// A screenshot as sent to a model.
#[derive(Debug, Clone, PartialEq)]
pub struct Capture {
    pub png: Vec<u8>,
    /// Size of `png`.
    pub size: (u32, u32),
    /// Physical capture size.
    pub raw_size: (u32, u32),
    /// Global logical rectangle shown in the image.
    pub area: Rect,
}

/// Everything the controller needs from a desktop.
pub trait Platform: Send {
    fn active_window(&mut self) -> PResult<WindowInfo>;
    fn snapshot(&mut self, win: &WindowInfo, max_nodes: usize) -> PResult<Snapshot>;
    /// Run the element's default action; returns the action name used.
    fn do_default_action(&mut self, node: &Node) -> Option<String>;
    fn grab_focus(&mut self, node: &Node) -> bool;
    fn insert_text(&mut self, node: &Node, text: &str) -> bool;
    fn click(&mut self, x: i64, y: i64, button: &str, count: u32) -> PResult<()>;
    fn scroll(&mut self, x: i64, y: i64, amount: i32) -> PResult<()>;
    fn key(&mut self, combo: &str) -> PResult<()>;
    fn type_ascii(&mut self, text: &str) -> PResult<()>;
    fn paste(&mut self, text: &str, terminal: bool) -> PResult<()>;
    fn launch(&mut self, desktop_id: &str) -> PResult<()>;
    fn open(&mut self, path: &str) -> PResult<()>;
    fn find_windows(&mut self, pattern: &str, by_class: bool) -> PResult<Vec<String>>;
    fn activate(&mut self, wid: &str) -> PResult<()>;
    /// Actions exported by the app of `win` (empty when it exports none).
    fn app_actions(&mut self, _win: &WindowInfo) -> PResult<Vec<AppAction>> {
        Err("this desktop has no app actions".into())
    }
    fn trigger_app_action(&mut self, _win: &WindowInfo, _name: &str) -> PResult<()> {
        Err("this desktop has no app actions".into())
    }
    /// Normal windows (no panels), for `list_apps`. Read only.
    fn list_windows(&mut self) -> PResult<Vec<WindowInfo>> {
        Ok(vec![])
    }
    /// Keyboard focus of `win`: (has focus, title bar height). None when unknown;
    /// unknown is treated as focused so apps without accessibility still get keys.
    fn keyboard_focus(&mut self, _win: &WindowInfo) -> Option<(bool, Option<f64>)> {
        None
    }
    /// Capture the active window `win` (its frame is the expected area).
    fn screenshot(&mut self, win: &WindowInfo, max_side: Option<u32>) -> PResult<Capture>;
}

/// Asks the human. Must default to "no" (timeout, error, closed dialog).
pub trait Confirmer: Send + Sync {
    fn confirm(&self, ctx: &ActionContext, verdict: &Verdict) -> bool;
}

#[derive(Debug, Clone, PartialEq)]
pub enum Error {
    /// Refused: concurrent action, user said no, executable file …
    Denied(String),
    /// Bad request from the model: unknown id, stale observation …
    Invalid(String),
    Platform(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Denied(s) => write!(f, "denied: {s}"),
            Error::Invalid(s) => write!(f, "{s}"),
            Error::Platform(s) => write!(f, "desktop error: {s}"),
        }
    }
}
impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(s: String) -> Self {
        Error::Platform(s)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub ok: bool,
    pub detail: String,
    pub seconds: f64,
}

struct State<P> {
    platform: P,
    last: Option<Snapshot>,
    last_window: Option<WindowInfo>,
    last_capture: Option<Capture>,
}

pub struct Controller<P: Platform> {
    state: Mutex<State<P>>,
    confirmer: Box<dyn Confirmer>,
    audit: Box<dyn Audit>,
    presence: Box<dyn Presence>,
    pub dry_run: bool,
}

/// `{x!r}`-style quoting used in descriptions, as in Python.
fn q(s: &str) -> String {
    format!("'{}'", s.replace('\'', "\\'"))
}

impl<P: Platform> Controller<P> {
    pub fn new(platform: P, confirmer: Box<dyn Confirmer>, audit: Box<dyn Audit>, dry_run: bool) -> Self {
        Self { state: Mutex::new(State { platform, last: None, last_window: None, last_capture: None }), confirmer, audit, presence: Box::new(NoPresence), dry_run }
    }

    /// Tell a watcher (the voice window) before every input; see [`Presence`].
    pub fn with_presence(mut self, p: Box<dyn Presence>) -> Self {
        self.presence = p;
        self
    }

    /// After the safety check, before the input (also in a dry run, so the
    /// watcher can show where it would happen).
    fn present(&self, kind: &str, at: Option<(i64, i64)>, desc: &str) -> Result<(), Error> {
        self.presence.before(kind, at, desc).map_err(|r| {
            self.audit.write("presence_cancel", json!({"kind": kind, "reason": r}));
            Error::Denied(format!("not done: {r}"))
        })
    }

    /// One action at a time: while an action or its confirmation dialog is
    /// running, others are refused (not queued), so a model cannot act or
    /// click the dialog before the human answers.
    fn exclusive(&self) -> Result<std::sync::MutexGuard<'_, State<P>>, Error> {
        match self.state.try_lock() {
            Ok(g) => Ok(g),
            Err(TryLockError::WouldBlock) => Err(Error::Denied("another action or a confirmation is still pending".into())),
            Err(TryLockError::Poisoned(p)) => Ok(p.into_inner()),
        }
    }

    fn blocking(&self) -> std::sync::MutexGuard<'_, State<P>> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    // ------------------------------------------------------------ perception

    pub fn observe(&self, max_nodes: usize) -> Result<Snapshot, Error> {
        let t = Instant::now();
        let mut st = self.blocking();
        let win = st.platform.active_window()?;
        let mut snap = st.platform.snapshot(&win, max_nodes)?;
        snap.window_id = win.id.clone();
        snap.no_keyboard = matches!(st.platform.keyboard_focus(&win), Some((false, _)));
        self.audit.write("observe", json!({"window": win.title, "app": snap.app, "nodes": snap.nodes.len(),
            "seconds": round3(t.elapsed().as_secs_f64())}));
        st.last = Some(snap.clone());
        st.last_window = Some(win);
        Ok(snap)
    }

    /// Menu actions of the active window's app, optionally filtered by name
    /// or label (case and diacritics ignored). Read only.
    pub fn app_actions(&self, filter: &str) -> Result<Vec<AppAction>, Error> {
        let mut st = self.blocking();
        let win = st.platform.active_window()?;
        let all = st.platform.app_actions(&win)?;
        let f = crate::find::fold(filter);
        Ok(all.into_iter().filter(|a| f.is_empty() || crate::find::fold(&a.name).contains(&f) || crate::find::fold(&a.text).contains(&f)).collect())
    }

    /// Trigger a menu action of the active window's app by its id.
    pub fn app_action(&self, name: &str) -> Result<Outcome, Error> {
        if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || "._-".contains(c)) {
            return Err(Error::Invalid("action id may only contain letters, digits, . _ -".into()));
        }
        let t0 = Instant::now();
        let mut st = self.exclusive()?;
        let win = st.platform.active_window()?;
        st.last_window = Some(win.clone());
        let desc = format!("run menu action {} in {}", q(name), q(&win.title));
        let mut ctx = ActionContext::new("app_action", &desc);
        ctx.window_title = win.title.clone();
        ctx.window_class = win.wm_class.clone();
        ctx.target_name = name.to_string();
        self.guard(&ctx)?;
        self.present("app_action", None, &desc)?;
        if let Some(o) = self.dry("app_action", t0, &desc, json!({"action": name})) {
            return Ok(o);
        }
        st.platform.trigger_app_action(&win, name)?;
        Ok(self.done("app_action", t0, desc, json!({"action": name})))
    }

    /// Open windows (read only, nothing is focused or moved).
    pub fn windows(&self) -> Result<Vec<WindowInfo>, Error> {
        let mut st = self.blocking();
        Ok(st.platform.list_windows()?)
    }

    /// Active window, recorded as the reference for the next checks.
    pub fn active_window(&self) -> Result<WindowInfo, Error> {
        let mut st = self.blocking();
        let w = st.platform.active_window()?;
        st.last_window = Some(w.clone());
        Ok(w)
    }

    /// Screenshot of the active window. Rejected if the active window changed
    /// during the capture (a popup or the user switching windows), so a point
    /// in the image is never mapped onto another window.
    pub fn screenshot(&self, max_side: Option<u32>) -> Result<Capture, Error> {
        let t = Instant::now();
        let mut st = self.blocking();
        let before = st.platform.active_window()?;
        let cap = st.platform.screenshot(&before, max_side)?;
        let after = st.platform.active_window()?;
        if after.id != before.id || after.frame != before.frame {
            return Err(Error::Invalid("the active window changed during the screenshot; try again".into()));
        }
        self.audit.write("screenshot", json!({"window": before.title, "size": [cap.size.0, cap.size.1],
            "seconds": round3(t.elapsed().as_secs_f64())}));
        st.last_window = Some(before);
        st.last_capture = Some(cap.clone());
        Ok(cap)
    }

    /// Click a pixel of the last screenshot (for things missing from the tree).
    pub fn click_in_screenshot(&self, x: f64, y: f64, double: bool) -> Result<Outcome, Error> {
        let (cap, win) = {
            let st = self.blocking();
            (st.last_capture.clone(), st.last_window.clone())
        };
        let Some(cap) = cap else {
            return Err(Error::Invalid("take a screenshot first".into()));
        };
        if win.is_some_and(|w| w.frame != cap.area) {
            return Err(Error::Invalid("the window moved since the screenshot; take a new one".into()));
        }
        let inside = (0.0..=cap.size.0 as f64).contains(&x) && (0.0..=cap.size.1 as f64).contains(&y);
        let (gx, gy) = crate::geometry::image_point_to_global(x, y, cap.size, cap.area)
            .filter(|_| inside)
            .ok_or_else(|| Error::Invalid(format!("({x},{y}) is outside the {}x{} screenshot", cap.size.0, cap.size.1)))?;
        self.click(None, Some((gx, gy)), "left", if double { 2 } else { 1 })
    }

    pub fn last_snapshot(&self) -> Option<Snapshot> {
        self.blocking().last.clone()
    }

    // --------------------------------------------------------------- helpers

    fn refresh_window(st: &mut State<P>) {
        if let Ok(w) = st.platform.active_window() {
            st.last_window = Some(w);
        }
    }

    /// Element ids and positions are only valid for the window they came from.
    fn current(st: &State<P>) -> Option<&Snapshot> {
        match (&st.last, &st.last_window) {
            (Some(s), Some(w)) if s.window_id == w.id => Some(s),
            _ => None,
        }
    }

    fn node(st: &State<P>, id: u32) -> Result<Node, Error> {
        let Some(snap) = &st.last else {
            return Err(Error::Invalid("observe first: element ids come from the last observation".into()));
        };
        if let Some(w) = &st.last_window {
            if !snap.window_id.is_empty() && w.id != snap.window_id {
                return Err(Error::Invalid(format!(
                    "the active window changed since the last observation (now {}); if that is not the window of the task, \
                     go back with focus_window, then observe again",
                    q(&w.title)
                )));
            }
        }
        snap.by_id(id).cloned().ok_or_else(|| Error::Invalid(format!("no element [{id}] in the last observation")))
    }

    /// Popup positions are not confirmed on Wayland yet (see
    /// docs/live-tests.md), so popup elements are acted on through AT-SPI only.
    fn in_popup(st: &State<P>, id: u32) -> bool {
        st.last.as_ref().is_some_and(|s| id as usize <= s.popup_nodes)
    }

    /// Smallest element of the last observation containing (x, y).
    fn node_at(st: &State<P>, x: i64, y: i64) -> Option<Node> {
        let snap = Self::current(st)?;
        snap.nodes
            .iter()
            .filter(|n| n.id as usize > snap.popup_nodes && n.bbox.contains(x as f64, y as f64))
            .min_by(|a, b| (a.bbox.w * a.bbox.h).total_cmp(&(b.bbox.w * b.bbox.h)))
            .cloned()
    }

    /// Keys go only to a window that has the keyboard: KWin can call a window active while no
    /// surface has keyboard focus (seen 22. 12. after `kdotool windowactivate`). Then one click on
    /// the middle of the title bar gives it the keyboard; if that is not possible or does not help,
    /// the action is refused instead of typing blind.
    fn ensure_keyboard(st: &mut State<P>) -> Result<(), Error> {
        let Some(win) = st.last_window.clone() else { return Ok(()) };
        match st.platform.keyboard_focus(&win) {
            None | Some((true, _)) => Ok(()),
            Some((false, deco)) => {
                let Some(h) = deco else {
                    return Err(Error::Invalid(format!(
                        "the window {} does not have the keyboard and has no title bar to click; click into it first (click an element), then retry",
                        q(&win.title)
                    )));
                };
                let (x, y) = ((win.frame.x + win.frame.w / 2.0) as i64, (win.frame.y + h / 2.0) as i64);
                st.platform.click(x, y, "left", 1)?;
                std::thread::sleep(std::time::Duration::from_millis(150));
                match st.platform.keyboard_focus(&win) {
                    Some((false, _)) => Err(Error::Invalid(format!(
                        "the window {} still does not have the keyboard after a click on its title bar; nothing was typed. Observe and click into the window first",
                        q(&win.title)
                    ))),
                    _ => Ok(()),
                }
            }
        }
    }

    fn focused(st: &State<P>) -> Option<Node> {
        Self::current(st)?.nodes.iter().find(|n| n.states.contains("focused")).cloned()
    }

    fn ctx(st: &State<P>, kind: &str, desc: &str, node: Option<&Node>, text: &str, key: &str) -> ActionContext {
        let w = st.last_window.clone().unwrap_or_default();
        ActionContext {
            kind: kind.into(),
            description: desc.into(),
            window_title: w.title,
            window_class: w.wm_class,
            target_role: node.map(|n| n.role.clone()).unwrap_or_default(),
            target_name: node.map(|n| n.name.clone()).unwrap_or_default(),
            text: text.into(),
            key: key.into(),
        }
    }

    fn guard(&self, ctx: &ActionContext) -> Result<(), Error> {
        if crate::safety::is_confirmation_dialog(&ctx.window_class, &ctx.window_title) {
            self.audit.write("refused", json!({"kind": ctx.kind, "reason": "confirmation dialog"}));
            return Err(Error::Denied("this is a confirmation dialog: only the human answers it".into()));
        }
        let v = assess(ctx);
        if v.needs_confirmation {
            self.audit.write("confirm_asked", json!({"kind": ctx.kind, "description": ctx.description, "reasons": v.reasons}));
            let ok = self.confirmer.confirm(ctx, &v);
            self.audit.write("confirm_answer", json!({"kind": ctx.kind, "allowed": ok}));
            if !ok {
                return Err(Error::Denied(format!("denied by user ({})", v.reasons.join(", "))));
            }
        }
        Ok(())
    }

    fn done(&self, kind: &str, t0: Instant, detail: String, mut extra: Value) -> Outcome {
        let dt = t0.elapsed().as_secs_f64();
        let mut rec = json!({"detail": detail, "dry_run": self.dry_run, "seconds": round3(dt)});
        if let (Some(r), Some(e)) = (rec.as_object_mut(), extra.as_object_mut()) {
            r.append(e);
        }
        self.audit.write(kind, rec);
        Outcome { ok: true, detail, seconds: dt }
    }

    fn dry(&self, kind: &str, t0: Instant, desc: &str, extra: Value) -> Option<Outcome> {
        self.dry_run.then(|| self.done(kind, t0, format!("dry-run: {desc}"), extra))
    }

    // ---------------------------------------------------------------- actions

    pub fn click(&self, element: Option<u32>, point: Option<(i64, i64)>, button: &str, count: u32) -> Result<Outcome, Error> {
        if !["left", "right", "middle"].contains(&button) {
            return Err(Error::Invalid(format!("unknown button {button:?}")));
        }
        let t0 = Instant::now();
        let mut st = self.exclusive()?;
        Self::refresh_window(&mut st);
        let prefix = if count == 2 { "double-" } else { "" };
        if let Some(id) = element {
            let node = Self::node(&st, id)?;
            let (x, y) = node.bbox.center();
            let desc = format!("{prefix}{button} click on {} {} at ({x},{y})", node.role, q(&node.name));
            self.guard(&Self::ctx(&st, "click", &desc, Some(&node), "", ""))?;
            self.present("click", Some((x, y)), &desc)?;
            if let Some(o) = self.dry("click", t0, &desc, json!({})) {
                return Ok(o);
            }
            if button == "left" && count == 1 && ACTION_ROLES.contains(&node.role.as_str()) {
                if let Some(used) = st.platform.do_default_action(&node) {
                    return Ok(self.done("click", t0, format!("{desc} via AT-SPI action {used}"), json!({"method": "atspi"})));
                }
            }
            if Self::in_popup(&st, id) {
                return Err(Error::Invalid(format!("[{id}] is in a popup and has no AT-SPI action; use keys (arrows, Enter) or a screenshot")));
            }
            st.platform.click(x, y, button, count)?;
            return Ok(self.done("click", t0, desc, json!({"method": "pointer"})));
        }
        let Some((x, y)) = point else {
            return Err(Error::Invalid("click needs an element id or x and y".into()));
        };
        let mut desc = format!("{button} click at ({x},{y})");
        let target = Self::node_at(&st, x, y);
        if let Some(t) = &target {
            desc += &format!(" (on {} {})", t.role, q(&t.name));
        }
        self.guard(&Self::ctx(&st, "click", &desc, target.as_ref(), "", ""))?;
        self.present("click", Some((x, y)), &desc)?;
        if let Some(o) = self.dry("click", t0, &desc, json!({})) {
            return Ok(o);
        }
        st.platform.click(x, y, button, count)?;
        Ok(self.done("click", t0, desc, json!({"method": "pointer"})))
    }

    /// `method`: "auto" (AT-SPI insert when editable, else paste), "paste", "keys" (ASCII only).
    pub fn type_text(&self, text: &str, element: Option<u32>, submit: bool, method: &str) -> Result<Outcome, Error> {
        let t0 = Instant::now();
        let mut st = self.exclusive()?;
        Self::refresh_window(&mut st);
        let node = element.map(|id| Self::node(&st, id)).transpose()?;
        let target = node.clone().or_else(|| Self::focused(&st));
        let place = node.as_ref().map_or("focused widget".to_string(), |n| format!("{} {}", n.role, q(&n.name)));
        let desc = format!("type {} characters into {place}{}", text.chars().count(), if submit { " and press Enter" } else { "" });
        self.guard(&Self::ctx(&st, "type", &desc, target.as_ref(), text, ""))?;
        self.present("type", target.as_ref().map(|n| n.bbox.center()), &desc)?;
        if let Some(o) = self.dry("type", t0, &desc, json!({"text": text})) {
            return Ok(o);
        }
        let mut used = None;
        if let Some(n) = &node {
            if !st.platform.grab_focus(n) {
                let (cx, cy) = n.bbox.center();
                st.platform.click(cx, cy, "left", 1)?;
            }
            if method == "auto" && n.editable && st.platform.insert_text(n, text) {
                used = Some("atspi");
            }
        }
        if used.is_none() && node.is_none() {
            Self::ensure_keyboard(&mut st)?;
        }
        if used.is_none() {
            if method == "keys" && crate::keys::is_ascii_typable(text) {
                st.platform.type_ascii(text)?;
                used = Some("keys");
            } else {
                let terminal = st.last_window.as_ref().is_some_and(|w| w.wm_class.to_lowercase().contains("konsole"));
                st.platform.paste(text, terminal)?;
                used = Some("paste");
            }
        }
        if submit {
            st.platform.key("enter")?;
        }
        let used = used.unwrap_or("paste");
        Ok(self.done("type", t0, format!("{desc} via {used}"), json!({"text": text, "method": used})))
    }

    pub fn key(&self, combo: &str) -> Result<Outcome, Error> {
        crate::keys::parse_combo(combo).map_err(Error::Invalid)?;
        let t0 = Instant::now();
        let mut st = self.exclusive()?;
        Self::refresh_window(&mut st);
        let desc = format!("press {combo}");
        let f = Self::focused(&st);
        self.guard(&Self::ctx(&st, "key", &desc, f.as_ref(), "", combo))?;
        self.present("key", f.as_ref().map(|n| n.bbox.center()), &desc)?;
        if let Some(o) = self.dry("key", t0, &desc, json!({})) {
            return Ok(o);
        }
        Self::ensure_keyboard(&mut st)?;
        st.platform.key(combo)?;
        Ok(self.done("key", t0, desc, json!({})))
    }

    pub fn scroll(&self, amount: i32, element: Option<u32>, point: Option<(i64, i64)>) -> Result<Outcome, Error> {
        let t0 = Instant::now();
        let mut st = self.exclusive()?;
        Self::refresh_window(&mut st);
        if let Some(id) = element.filter(|id| Self::in_popup(&st, *id)) {
            return Err(Error::Invalid(format!("[{id}] is in a popup; scroll it with keys (arrows, Page Down)")));
        }
        let node = element.map(|id| Self::node(&st, id)).transpose()?;
        let (x, y) = match (&node, point) {
            (Some(n), _) => n.bbox.center(),
            (None, Some(p)) => p,
            _ => return Err(Error::Invalid("scroll needs an element id or x and y".into())),
        };
        let node = node.or_else(|| Self::node_at(&st, x, y));
        let desc = format!("scroll {amount} at ({x},{y})");
        self.guard(&Self::ctx(&st, "scroll", &desc, node.as_ref(), "", ""))?;
        self.present("scroll", Some((x, y)), &desc)?;
        if let Some(o) = self.dry("scroll", t0, &desc, json!({})) {
            return Ok(o);
        }
        st.platform.scroll(x, y, amount)?;
        Ok(self.done("scroll", t0, desc, json!({})))
    }

    /// Start an application by its .desktop id, e.g. `org.kde.dolphin`.
    pub fn launch(&self, desktop_id: &str) -> Result<Outcome, Error> {
        let id = desktop_id.strip_suffix(".desktop").unwrap_or(desktop_id);
        if id.is_empty() || !id.chars().all(|c| c.is_alphanumeric() || ".-_".contains(c)) {
            return Err(Error::Invalid("desktop id may only contain letters, digits, . - _".into()));
        }
        let t0 = Instant::now();
        let mut st = self.exclusive()?;
        let desc = format!("launch application {id}");
        self.guard(&ActionContext::new("launch", &desc))?;
        self.present("launch", None, &desc)?;
        if let Some(o) = self.dry("launch", t0, &desc, json!({})) {
            return Ok(o);
        }
        st.platform.launch(id)?;
        Ok(self.done("launch", t0, desc, json!({})))
    }

    /// Open a folder or a non-executable file in its default application.
    pub fn open_path(&self, path: &str) -> Result<Outcome, Error> {
        let expanded = expand_home(path);
        let p = std::fs::canonicalize(&expanded).map_err(|e| Error::Invalid(format!("{}: {e}", expanded.display())))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let md = std::fs::metadata(&p).map_err(|e| Error::Invalid(e.to_string()))?;
            if md.is_file() && md.permissions().mode() & 0o111 != 0 {
                return Err(Error::Denied("refusing to open an executable file".into()));
            }
        }
        let t0 = Instant::now();
        let mut st = self.exclusive()?;
        let desc = format!("open {}", p.display());
        self.guard(&ActionContext::new("launch", &desc))?;
        self.present("open", None, &desc)?;
        if let Some(o) = self.dry("open", t0, &desc, json!({})) {
            return Ok(o);
        }
        st.platform.open(&p.to_string_lossy())?;
        Ok(self.done("open", t0, desc, json!({})))
    }

    pub fn focus_window(&self, pattern: &str, by_class: bool) -> Result<Outcome, Error> {
        let t0 = Instant::now();
        let mut st = self.exclusive()?;
        let ids = st.platform.find_windows(pattern, by_class)?;
        let Some(last) = ids.last() else {
            return Ok(Outcome { ok: false, detail: format!("no window matches {}", q(pattern)), seconds: t0.elapsed().as_secs_f64() });
        };
        let desc = format!("focus window {}", q(pattern));
        self.present("focus", None, &desc)?;
        if let Some(o) = self.dry("focus", t0, &desc, json!({})) {
            return Ok(o);
        }
        st.platform.activate(last)?;
        Ok(self.done("focus", t0, desc, json!({})))
    }
}

fn round3(x: f64) -> f64 {
    (x * 1000.0).round() / 1000.0
}

fn expand_home(path: &str) -> std::path::PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default().join(rest),
        None if path == "~" => std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default(),
        None => path.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::MemoryAudit;
    use crate::testing::{node, Answer, Fake};
    use std::sync::{Arc, Mutex as M};

    fn tree() -> Vec<Node> {
        let mut loc = node(2, "text", "Location", (100.0, 10.0, 400.0, 30.0), &["focused"]);
        loc.editable = true;
        let mut pw = node(3, "password text", "Heslo", (100.0, 50.0, 200.0, 30.0), &[]);
        pw.editable = true;
        vec![node(1, "push button", "Create Folder", (10.0, 10.0, 80.0, 30.0), &[]), loc, pw,
             node(4, "list item", "notes.txt", (10.0, 100.0, 300.0, 20.0), &[])]
    }

    fn make(class: &str, allow: bool, dry: bool) -> (Controller<Fake>, Fake, MemoryAudit, Arc<M<u32>>) {
        let fake = Fake::new(class, tree());
        let audit = MemoryAudit::default();
        let asked = Arc::new(M::new(0));
        let c = Controller::new(fake.clone(), Box::new(Answer(allow, asked.clone())), Box::new(audit.clone()), dry);
        (c, fake, audit, asked)
    }

    #[test]
    fn click_prefers_atspi_action_for_buttons() {
        let (c, f, _, _) = make("dolphin", false, false);
        c.observe(400).unwrap();
        let o = c.click(Some(1), None, "left", 1).unwrap();
        assert!(o.detail.ends_with("via AT-SPI action Press"), "{}", o.detail);
        // list items get a real click (their action only selects)
        c.click(Some(4), None, "left", 1).unwrap();
        assert_eq!(f.calls(), ["action 1", "click 160,110 left 1"]);
    }

    #[test]
    fn needs_observe_and_rejects_stale_ids() {
        let (c, f, _, _) = make("dolphin", true, false);
        assert!(matches!(c.click(Some(1), None, "left", 1), Err(Error::Invalid(_))));
        c.observe(400).unwrap();
        f.win.lock().unwrap().id = "w2".into();
        let e = c.click(Some(1), None, "left", 1).unwrap_err();
        assert!(e.to_string().contains("observe again"));
        assert!(matches!(c.click(Some(99), None, "left", 1), Err(Error::Invalid(_))));
    }

    #[test]
    fn password_field_asks_and_denial_blocks() {
        let (c, f, audit, asked) = make("dolphin", false, false);
        c.observe(400).unwrap();
        let e = c.type_text("hunter2", Some(3), false, "auto").unwrap_err();
        assert!(matches!(e, Error::Denied(_)));
        assert_eq!(*asked.lock().unwrap(), 1);
        assert!(f.calls().is_empty(), "nothing typed after denial");
        // typed text never reaches the audit log
        assert!(!audit.dump().contains("hunter2"));
        assert!(audit.dump().contains("confirm_answer"));
    }

    #[test]
    fn terminal_always_asks_and_pastes_with_ctrl_shift_v() {
        let (c, f, _, asked) = make("org.kde.konsole", true, false);
        c.observe(400).unwrap();
        c.type_text("ls", None, true, "auto").unwrap();
        assert_eq!(*asked.lock().unwrap(), 1);
        assert_eq!(f.calls(), ["paste ls terminal=true", "key enter"]);
    }

    #[test]
    fn typing_uses_atspi_then_falls_back() {
        let (c, f, audit, _) = make("dolphin", true, false);
        c.observe(400).unwrap();
        let o = c.type_text("Příliš žluťoučký", Some(2), false, "auto").unwrap();
        assert!(o.detail.contains("16 characters") && o.detail.ends_with("via atspi"), "{}", o.detail);
        c.type_text("abc", Some(2), false, "keys").unwrap();
        c.type_text("čšř", Some(2), false, "keys").unwrap(); // not ASCII -> paste
        assert_eq!(f.calls(), ["focus 2", "insert 2 Příliš žluťoučký", "focus 2", "keys abc", "focus 2", "paste čšř terminal=false"]);
        let log = audit.dump();
        assert!(log.contains("\"text_len\":16") && !log.contains("žluťoučký"));
    }

    #[test]
    fn point_click_reports_element_under_point() {
        let (c, f, _, _) = make("dolphin", true, false);
        c.observe(400).unwrap();
        let o = c.click(None, Some((150, 20)), "right", 1).unwrap();
        assert_eq!(o.detail, "right click at (150,20) (on text 'Location')");
        assert_eq!(f.calls(), ["click 150,20 right 1"]);
        assert!(c.click(None, None, "left", 1).is_err());
        assert!(c.click(None, Some((1, 1)), "nose", 1).is_err());
    }

    #[test]
    fn dry_run_does_nothing() {
        let (c, f, _, _) = make("dolphin", true, true);
        c.observe(400).unwrap();
        assert!(c.click(Some(1), None, "left", 1).unwrap().detail.starts_with("dry-run: "));
        c.key("ctrl+l").unwrap();
        c.scroll(3, Some(4), None).unwrap();
        c.launch("org.kde.dolphin").unwrap();
        assert!(f.calls().is_empty());
    }

    #[test]
    fn system_keys_ask_and_bad_keys_fail() {
        let (c, f, _, asked) = make("dolphin", true, false);
        c.key("ctrl+alt+delete").unwrap();
        assert_eq!(*asked.lock().unwrap(), 1);
        c.key("ctrl+l").unwrap();
        assert_eq!(*asked.lock().unwrap(), 1);
        assert!(matches!(c.key("ctrl+nope"), Err(Error::Invalid(_))));
        assert_eq!(f.calls(), ["key ctrl+alt+delete", "key ctrl+l"]);
    }

    #[test]
    fn launch_validates_id_and_terminal_asks() {
        let (c, f, _, asked) = make("dolphin", true, false);
        assert!(c.launch("foo; rm -rf ~").is_err());
        c.launch("org.kde.dolphin.desktop").unwrap();
        assert_eq!(*asked.lock().unwrap(), 0);
        c.launch("org.kde.konsole").unwrap();
        assert_eq!(*asked.lock().unwrap(), 1);
        assert_eq!(f.calls(), ["launch org.kde.dolphin", "launch org.kde.konsole"]);
    }

    #[test]
    fn open_refuses_executables() {
        let (c, f, _, _) = make("dolphin", true, false);
        let dir = std::env::temp_dir().join(format!("waydive-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("run.sh");
        std::fs::write(&exe, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert!(matches!(c.open_path(exe.to_str().unwrap()), Err(Error::Denied(_))));
        }
        c.open_path(dir.to_str().unwrap()).unwrap();
        assert!(c.open_path("/nonexistent/waydive").is_err());
        assert_eq!(f.calls().len(), 1);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn screenshot_then_click_maps_to_screen() {
        let (c, f, _, _) = make("dolphin", true, false);
        assert!(c.click_in_screenshot(1.0, 1.0, false).is_err(), "needs a screenshot first");
        let cap = c.screenshot(Some(1280)).unwrap();
        assert_eq!(cap.size, (400, 300));
        // image is half size: pixel (100, 50) -> global (200, 100)
        let o = c.click_in_screenshot(100.0, 50.0, true).unwrap();
        assert!(o.detail.starts_with("left click at (200,100)"), "{}", o.detail);
        assert!(c.click_in_screenshot(401.0, 5.0, false).is_err(), "outside the image");
        assert_eq!(f.calls(), ["screenshot", "click 200,100 left 2"]);
    }

    #[test]
    fn screenshot_rejected_when_window_changes() {
        let (c, f, _, _) = make("dolphin", true, false);
        let mut popup = f.win.lock().unwrap().clone();
        popup.id = "popup".into();
        popup.frame = Rect::new(1543.0, 784.0, 444.0, 444.0);
        *f.switch_after_shot.lock().unwrap() = Some(popup);
        let e = c.screenshot(None).unwrap_err();
        assert!(e.to_string().contains("changed during the screenshot"));
        assert!(c.click_in_screenshot(10.0, 10.0, false).is_err());
    }

    #[test]
    fn keys_never_go_to_a_window_without_the_keyboard() {
        // unknown focus (no a11y): keys go through as before
        let (c, f, _, _) = make("dolphin", true, false);
        c.key("ctrl+a").unwrap();
        assert_eq!(f.calls(), ["key ctrl+a"]);
        // no keyboard, title bar 30 px: one click on its middle, then the key
        let (c, f, _, _) = make("dolphin", true, false);
        *f.focus.lock().unwrap() = vec![(false, Some(30.0)), (true, Some(30.0))];
        c.key("ctrl+a").unwrap();
        assert_eq!(f.calls(), ["click 400,15 left 1", "key ctrl+a"]);
        // still no keyboard after the click: refused, nothing typed
        let (c, f, _, _) = make("dolphin", true, false);
        *f.focus.lock().unwrap() = vec![(false, Some(30.0))];
        let e = c.key("ctrl+a").unwrap_err().to_string();
        assert!(e.contains("still does not have the keyboard"), "{e}");
        assert!(c.type_text("hello", None, false, "auto").is_err());
        assert!(!f.calls().iter().any(|x| x.starts_with("key") || x.starts_with("paste")), "{:?}", f.calls());
        // no title bar to click: refused at once
        let (c, f, _, _) = make("dolphin", true, false);
        *f.focus.lock().unwrap() = vec![(false, None)];
        assert!(c.key("enter").unwrap_err().to_string().contains("no title bar"));
        assert!(f.calls().is_empty());
        // observe tells the model
        let (c, f, _, _) = make("dolphin", true, false);
        *f.focus.lock().unwrap() = vec![(false, Some(30.0))];
        assert!(c.observe(400).unwrap().render(None).contains("does not have the keyboard"));
        let (c, _, _, _) = make("dolphin", true, false);
        assert!(!c.observe(400).unwrap().render(None).contains("keyboard"));
        // typing by element (AT-SPI insert) does not need the keyboard
        let (c, f, _, _) = make("dolphin", true, false);
        *f.focus.lock().unwrap() = vec![(false, None)];
        c.observe(400).unwrap();
        c.type_text("x", Some(2), false, "auto").unwrap();
        assert!(f.calls().iter().any(|x| x.starts_with("insert 2")), "{:?}", f.calls());
    }

    #[test]
    fn focus_window() {
        let (c, f, _, _) = make("dolphin", true, false);
        assert!(c.focus_window("dolphin", true).unwrap().ok);
        assert!(!c.focus_window("gimp", true).unwrap().ok);
        assert_eq!(f.calls(), ["activate w1"]);
    }

    /// Blocks inside the confirmation until released, to test exclusivity.
    struct Gate(Arc<(M<bool>, std::sync::Condvar)>, Arc<std::sync::Barrier>);
    impl Confirmer for Gate {
        fn confirm(&self, _: &ActionContext, _: &Verdict) -> bool {
            self.1.wait();
            let (m, cv) = &*self.0;
            let mut open = m.lock().unwrap();
            while !*open {
                open = cv.wait(open).unwrap();
            }
            false
        }
    }

    #[test]
    fn one_action_at_a_time_while_confirming() {
        let fake = Fake::new("org.kde.konsole", tree());
        let gate = Arc::new((M::new(false), std::sync::Condvar::new()));
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let c = Arc::new(Controller::new(fake.clone(), Box::new(Gate(gate.clone(), barrier.clone())), Box::new(MemoryAudit::default()), false));
        let c2 = c.clone();
        let h = std::thread::spawn(move || c2.key("enter"));
        barrier.wait(); // the first action is now inside the dialog
        let e = c.key("enter").unwrap_err();
        assert!(e.to_string().contains("still pending"));
        *gate.0.lock().unwrap() = true;
        gate.1.notify_all();
        assert!(matches!(h.join().unwrap(), Err(Error::Denied(_))));
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn app_actions_list_trigger_and_ask_for_destructive_ones() {
        let (d, f, _, asked) = make("org.kde.dolphin", false, false);
        let found: Vec<String> = d.app_actions("slozk").unwrap().into_iter().map(|a| a.name).collect();
        assert_eq!(found, ["create_dir"], "label match without diacritics");
        assert_eq!(d.app_actions("").unwrap().len(), 3);
        assert!(d.app_action("create_dir").is_ok());
        assert!(matches!(d.app_action("move_to_trash"), Err(Error::Denied(_))));
        assert!(matches!(d.app_action("bad id;rm"), Err(Error::Invalid(_))));
        assert_eq!(f.calls(), ["app_action create_dir"]);
        assert_eq!(*asked.lock().unwrap(), 1, "only the trash action asked");
    }

    #[test]
    fn popup_elements_never_get_pointer_clicks() {
        let mut fake = Fake::new("org.kde.dolphin", vec![
            node(1, "menu item", "Copy", (10.0, 40.0, 80.0, 20.0), &[]),
            node(2, "push button", "Open", (10.0, 40.0, 80.0, 20.0), &[]),
        ]);
        fake.popup = 1;
        fake.atspi_ok = false;
        let d = Controller::new(fake.clone(), Box::new(Answer(true, Arc::new(Mutex::new(0)))), Box::new(MemoryAudit::default()), false);
        d.observe(400).unwrap();
        assert!(matches!(d.click(Some(1), None, "left", 1), Err(Error::Invalid(m)) if m.contains("popup")));
        assert!(matches!(d.scroll(3, Some(1), None), Err(Error::Invalid(_))));
        // a point click lands on the window element under it, not the popup one
        let o = d.click(None, Some((50, 50)), "left", 1).unwrap();
        assert!(o.detail.contains("'Open'"), "{}", o.detail);
        assert_eq!(fake.calls(), ["action 1", "click 50,50 left 1"]);
    }

    #[test]
    fn allowed_dry_run_does_not_leak_text() {
        let (c, f, audit, asked) = make("org.kde.konsole", true, true);
        c.observe(400).unwrap();
        let o = c.type_text("hunter2", None, false, "auto").unwrap();
        assert!(o.ok && o.detail.contains("dry-run"), "{}", o.detail);
        assert_eq!(*asked.lock().unwrap(), 1, "terminal asks even in a dry run");
        assert!(!audit.dump().contains("hunter2") && !o.detail.contains("hunter2"));
        assert!(f.calls().is_empty());
    }

    #[test]
    fn focused_password_field_needs_confirmation() {
        let mut pw = node(1, "password text", "", (0.0, 0.0, 100.0, 20.0), &["focused"]);
        pw.editable = true;
        let fake = Fake::new("org.kde.dolphin", vec![pw]);
        let c = Controller::new(fake.clone(), Box::new(Answer(false, Arc::new(M::new(0)))), Box::new(MemoryAudit::default()), false);
        c.observe(400).unwrap();
        assert!(matches!(c.type_text("hunter2", None, false, "auto"), Err(Error::Denied(_))), "no element id: focused node is used");
        assert!(matches!(c.key("enter"), Err(Error::Denied(_))));
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn safe_action_needs_no_confirmation() {
        let (c, _, _, asked) = make("org.kde.dolphin", false, false);
        c.observe(400).unwrap();
        assert!(c.click(Some(1), None, "left", 1).unwrap().ok);
        assert_eq!(*asked.lock().unwrap(), 0);
    }

    #[test]
    fn presence_is_told_before_input_and_can_cancel() {
        use crate::presence::Presence;
        struct Watch(Arc<M<Vec<String>>>, bool);
        impl Presence for Watch {
            fn before(&self, kind: &str, at: Option<(i64, i64)>, _: &str) -> Result<(), String> {
                self.0.lock().unwrap().push(format!("{kind} {at:?}"));
                if self.1 { Err("the user has the mouse".into()) } else { Ok(()) }
            }
        }
        let (c, fake, _, _) = make("org.kde.dolphin", true, false);
        let seen = Arc::new(M::new(vec![]));
        let c = c.with_presence(Box::new(Watch(seen.clone(), false)));
        c.click(None, Some((5, 6)), "left", 1).unwrap();
        assert_eq!(seen.lock().unwrap().as_slice(), ["click Some((5, 6))"]);
        let n = fake.calls().len();
        let (c2, fake2, _, _) = make("org.kde.dolphin", true, false);
        let c2 = c2.with_presence(Box::new(Watch(seen.clone(), true)));
        let e = c2.click(None, Some((5, 6)), "left", 1).unwrap_err();
        assert!(e.to_string().contains("the user has the mouse"), "{e}");
        assert!(!fake2.calls().iter().any(|x| x.starts_with("click")), "cancelled click must not happen");
        assert!(n > 0);
    }

    #[test]
    fn never_acts_in_a_confirmation_dialog() {
        let (c, fake, _, asked) = make("zenity", true, false);
        c.observe(50).unwrap();
        let e = c.click(Some(1), None, "left", 1).unwrap_err();
        assert!(e.to_string().contains("confirmation dialog"), "{e}");
        assert!(c.key("enter").is_err());
        assert_eq!(*asked.lock().unwrap(), 0);
        assert!(!fake.calls().iter().any(|x| x.starts_with("click") || x.starts_with("key") || x.starts_with("action")));
    }
}