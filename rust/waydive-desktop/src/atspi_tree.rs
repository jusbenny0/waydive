//! Read the AT-SPI tree of a window over D-Bus (pure Rust, `atspi` + `zbus`).
//!
//! Port of `snapshot()` in `src/waydive/atspi.py`. The reader builds a
//! platform-independent [`RawNode`] tree; filtering, numbering and the
//! coordinate conversion live in `waydive_core::tree` and are unit tested.
//!
//! Not run against a live desktop yet: that needs the accessibility bus
//! switched on, which only happens with the user's go-ahead.

use atspi::proxy::accessible::{AccessibleProxy, ObjectRefExt};
use atspi::proxy::action::ActionProxy;
use atspi::proxy::application::ApplicationProxy;
use atspi::proxy::component::ComponentProxy;
use atspi::proxy::editable_text::EditableTextProxy;
use atspi::proxy::text::TextProxy;
use atspi::zbus;
use atspi::{AccessibilityConnection, CoordType, Interface, ObjectRefOwned, State, StateSet};
use std::collections::BTreeSet;
use waydive_core::geometry::{Rect, WindowFrame};
use waydive_core::tree::{choose_frame, flatten_with_popups, is_popup_toplevel, Limits, RawNode, Snapshot};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// Turns `org.a11y.Status.IsEnabled` on and restores the previous value.
/// Call [`A11ySwitch::restore`] when done (async, so not in `Drop`).
pub struct A11ySwitch {
    previous: bool,
}

/// Set while the switch is on because of us, for the signal handler.
static ENABLED_BY_US: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl A11ySwitch {
    pub async fn enable() -> Result<Self> {
        let previous = atspi::connection::read_session_accessibility().await?;
        if !previous {
            atspi::connection::set_session_accessibility(true).await?;
            ENABLED_BY_US.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        Ok(Self { previous })
    }

    /// Switch it back on if someone turned it off meanwhile (e.g. another
    /// Waydive server that had enabled it and then exited); from then on this
    /// process owns it and turns it off when it ends.
    pub async fn ensure(&mut self) -> Result<()> {
        if !atspi::connection::read_session_accessibility().await? {
            atspi::connection::set_session_accessibility(true).await?;
            self.previous = false;
            ENABLED_BY_US.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        Ok(())
    }

    pub async fn restore(self) -> Result<()> {
        if !self.previous {
            atspi::connection::set_session_accessibility(false).await?;
            ENABLED_BY_US.store(false, std::sync::atomic::Ordering::SeqCst);
        }
        Ok(())
    }
}

/// On SIGTERM/SIGINT/SIGHUP: switch accessibility back off if we turned it
/// on, then exit. (SIGKILL cannot be handled: known limitation.)
pub fn restore_on_sigterm() {
    use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
    let Ok(mut signals) = signal_hook::iterator::Signals::new([SIGTERM, SIGINT, SIGHUP]) else { return };
    std::thread::spawn(move || {
        if signals.forever().next().is_some() {
            if ENABLED_BY_US.load(std::sync::atomic::Ordering::SeqCst) {
                if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    let _ = rt.block_on(atspi::connection::set_session_accessibility(false));
                }
            }
            std::process::exit(0);
        }
    });
}

/// State names as the core expects them.
pub fn state_names(ss: StateSet) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (st, label) in [
        (State::Focused, "focused"),
        (State::Checked, "checked"),
        (State::Selected, "selected"),
        (State::Expanded, "expanded"),
        (State::Showing, "showing"),
        (State::Active, "active"),
        (State::Editable, "editable"),
    ] {
        if ss.contains(st) {
            out.insert(label.to_string());
        }
    }
    if !ss.contains(State::Enabled) {
        out.insert("disabled".to_string());
    }
    out
}

pub struct Reader {
    conn: AccessibilityConnection,
    started: std::time::Instant,
    menus: MenuWatch,
}

/// Menus that became visible, learned from AT-SPI events.
///
/// Qt popups (context menus, combo lists) are not among the application's
/// AT-SPI children: seen live 21. 12. (the Dolphin context menu was on
/// screen, the app listed only its frame) and in an isolated session with a
/// PyQt6 QMenu, where the menu was found only through its `showing` event.
/// So a thread with its own connection registers for
/// `object:state-changed` events (Qt sends them only once someone has
/// registered), keeps draining them (an undrained zbus queue would block the
/// connection) and remembers the bus name and path of every menu that was
/// shown. Readers check them later; ones no longer showing are skipped.
/// Limit: a menu that was already open before the watch started is not seen.
#[derive(Clone, Default)]
pub struct MenuWatch {
    seen: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>,
}

impl MenuWatch {
    /// Start the watch and wait (up to 2 s) until it is registered, so a
    /// menu opened right after this is not missed.
    pub fn start() -> Self {
        let w = Self::default();
        let seen = w.seen.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let _ = std::thread::Builder::new().name("atspi-menus".into()).spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            let _ = rt.block_on(watch_menus(seen, tx));
        });
        if rx.recv_timeout(std::time::Duration::from_secs(2)).is_ok() {
            // apps learn of the new listener from a registry signal
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        w
    }

    /// Menus seen so far (newest last).
    pub fn menus(&self) -> Vec<(String, String)> {
        self.seen.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

async fn watch_menus(seen: std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>, ready: std::sync::mpsc::Sender<()>) -> Result<()> {
    use atspi::events::object::StateChangedEvent;
    use futures_lite::StreamExt;
    use tokio::time::timeout;
    const T: std::time::Duration = std::time::Duration::from_millis(500);
    let conn = AccessibilityConnection::new().await?;
    let bus = conn.connection().clone();
    let mut stream = zbus::MessageStream::from(&bus);
    conn.register_event::<StateChangedEvent>().await?;
    let _ = ready.send(());
    while let Some(msg) = stream.next().await {
        // the Reader that started us is gone (e.g. a11y was switched off and on)
        if std::sync::Arc::strong_count(&seen) == 1 {
            break;
        }
        let Ok(msg) = msg else { continue };
        let Ok(ev) = StateChangedEvent::try_from(&msg) else { continue };
        if ev.state != State::Showing || !ev.enabled {
            continue;
        }
        // short timeouts: one hung app must not stall the watch
        let Ok(Ok(p)) = timeout(T, ev.item.as_accessible_proxy(&bus)).await else { continue };
        let role = match timeout(T, p.get_role()).await {
            Ok(Ok(r)) => r.name().to_string(),
            _ => continue,
        };
        // the menu itself, or the menu of a shown menu item
        let menu = if waydive_core::tree::POPUP_ROLES.contains(&role.as_str()) {
            Some(ev.item.clone())
        } else if role == "menu item" {
            timeout(T, p.parent()).await.ok().and_then(|r| r.ok()).map(ObjectRefOwned::from)
        } else {
            None
        };
        let Some(m) = menu else { continue };
        let key = (m.name_as_str().unwrap_or("").to_string(), m.path_as_str().to_string());
        if let Ok(mut v) = seen.lock() {
            v.retain(|k| *k != key);
            v.push(key);
            let n = v.len();
            if n > 32 {
                v.drain(..n - 32);
            }
        }
    }
    Ok(())
}

/// Apps that were running before accessibility was switched on register on
/// the AT-SPI bus only some time after the switch (seen live 21. 12.: the
/// first observe right after start found no Dolphin and returned an empty
/// tree, so the open context menu was missed). This long after connecting,
/// a missing app is waited for; later a missing app is answered at once.
pub const REGISTER_GRACE: std::time::Duration = std::time::Duration::from_secs(4);

impl Reader {
    pub async fn connect() -> Result<Self> {
        Ok(Self { conn: AccessibilityConnection::new().await?, started: std::time::Instant::now(), menus: MenuWatch::start() })
    }

    /// [`Reader::find_app`], waiting up to [`REGISTER_GRACE`] after connecting.
    pub async fn find_app_waiting(&self, pid: u32) -> Result<Option<ObjectRefOwned>> {
        loop {
            if let Some(a) = self.find_app(pid).await? {
                return Ok(Some(a));
            }
            if self.started.elapsed() >= REGISTER_GRACE {
                return Ok(None);
            }
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
        }
    }

    fn bus(&self) -> &zbus::Connection {
        self.conn.connection()
    }

    async fn proxy<'a>(&'a self, r: &'a ObjectRefOwned) -> Result<AccessibleProxy<'a>> {
        Ok(r.as_accessible_proxy(self.bus()).await?)
    }

    /// AT-SPI application for a process id.
    pub async fn find_app(&self, pid: u32) -> Result<Option<ObjectRefOwned>> {
        let root = self.conn.root_accessible_on_registry().await?;
        let dbus = zbus::fdo::DBusProxy::new(self.bus()).await?;
        for app in root.get_children().await? {
            let Some(name) = app.name() else { continue };
            let bus_name = zbus::names::BusName::Unique(name.clone());
            if let Ok(p) = dbus.get_connection_unix_process_id(bus_name).await {
                if p == pid {
                    return Ok(Some(app));
                }
            }
        }
        Ok(None)
    }

    /// The app's window as the user sees it, see [`choose_frame`].
    pub async fn active_frame(&self, app: &ObjectRefOwned, title: &str) -> Result<Option<ObjectRefOwned>> {
        let app = self.proxy(app).await?;
        let mut refs = vec![];
        let mut info = vec![];
        for top in app.get_children().await? {
            let Ok(p) = self.proxy(&top).await else { continue };
            let Ok(ss) = p.get_state().await else { continue };
            let role = p.get_role().await.map(|r| r.name().to_string()).unwrap_or_default();
            let name = p.name().await.unwrap_or_default();
            info.push((role, name, state_names(ss)));
            refs.push(top);
        }
        Ok(choose_frame(&info, title).map(|i| refs.swap_remove(i)))
    }

    /// Every toplevel of the app with role, name, states and size (diagnostics).
    pub async fn describe_toplevels(&self, pid: u32) -> Result<Vec<String>> {
        let Some(app) = self.find_app_waiting(pid).await? else { return Ok(vec!["no AT-SPI app for this pid".into()]) };
        let p = self.proxy(&app).await?;
        let mut out = vec![];
        for (i, top) in p.get_children().await?.into_iter().enumerate() {
            let Ok(t) = self.proxy(&top).await else { continue };
            let role = t.get_role().await.map(|r| r.name().to_string()).unwrap_or_default();
            let st: Vec<String> = t.get_state().await.map(|s| state_names(s).into_iter().collect()).unwrap_or_default();
            let n = t.child_count().await.unwrap_or(0);
            out.push(format!("[{i}] {role} {:?} {{{}}} children={n} extents={:?}", t.name().await.unwrap_or_default(), st.join(","), self.extents(&top).await));
        }
        let app_bus = app.name_as_str().unwrap_or("").to_string();
        for (name, path) in self.menus.menus() {
            let Some(r) = object_ref(&name, &path) else { continue };
            let Ok(t) = self.proxy(&r).await else { continue };
            let role = t.get_role().await.map(|r| r.name().to_string()).unwrap_or_default();
            let st: Vec<String> = t.get_state().await.map(|s| state_names(s).into_iter().collect()).unwrap_or_default();
            let mine = if name == app_bus { "this app" } else { "other app" };
            out.push(format!("[event, {mine}] {role} {:?} {{{}}} children={} extents={:?}", t.name().await.unwrap_or_default(), st.join(","), t.child_count().await.unwrap_or(0), self.extents(&r).await));
        }
        Ok(out)
    }

    async fn extents(&self, r: &ObjectRefOwned) -> Option<Rect> {
        let name = r.name()?.clone();
        let comp = ComponentProxy::builder(self.bus()).destination(name).ok()?.path(r.path().clone()).ok()?.build().await.ok()?;
        let (x, y, w, h) = comp.get_extents(CoordType::Window).await.ok()?;
        Some(Rect::new(x as f64, y as f64, w as f64, h as f64))
    }

    async fn actions(&self, r: &ObjectRefOwned) -> Vec<String> {
        let Some(name) = r.name().cloned() else { return vec![] };
        let Ok(b) = ActionProxy::builder(self.bus()).destination(name) else { return vec![] };
        let Ok(b) = b.path(r.path().clone()) else { return vec![] };
        let Ok(act) = b.build().await else { return vec![] };
        act.get_actions().await.map(|a| a.into_iter().map(|x| x.name).collect()).unwrap_or_default()
    }

    async fn text(&self, r: &ObjectRefOwned) -> String {
        let Some(name) = r.name().cloned() else { return String::new() };
        let Ok(b) = TextProxy::builder(self.bus()).destination(name) else { return String::new() };
        let Ok(b) = b.path(r.path().clone()) else { return String::new() };
        let Ok(t) = b.build().await else { return String::new() };
        let n = t.character_count().await.unwrap_or(0);
        // Some fields (Qt Quick, suspected live 21. 12. in System Settings'
        // search) report 0 characters while holding text: then ask for the
        // whole text (-1 = to the end) and cut it here.
        let text = if n > 0 { t.get_text(0, n.min(200)).await.unwrap_or_default() } else { t.get_text(0, -1).await.unwrap_or_default() };
        text.chars().take(200).collect()
    }

    /// Diagnostics for one element: (character_count, text by count, text to the end).
    pub async fn text_probe(&self, handle: &str) -> Option<(i32, String, String)> {
        let (name, path) = split_handle(handle)?;
        let t = TextProxy::builder(self.bus()).destination(name.to_string()).ok()?.path(path.to_string()).ok()?.build().await.ok()?;
        let n = t.character_count().await.unwrap_or(-1);
        let a = t.get_text(0, n.max(0)).await.unwrap_or_else(|e| format!("<error {e}>"));
        let b = t.get_text(0, -1).await.unwrap_or_else(|e| format!("<error {e}>"));
        Some((n, a, b))
    }

    /// Read one subtree into a [`RawNode`]; hidden subtrees are cut early.
    pub async fn read(&self, r: &ObjectRefOwned, depth: u32, limits: &Limits, budget: &mut usize) -> Option<RawNode> {
        if depth > limits.max_depth || *budget == 0 {
            return None;
        }
        *budget -= 1;
        let p = self.proxy(r).await.ok()?;
        let states = state_names(p.get_state().await.ok()?);
        if !states.contains("showing") {
            return Some(RawNode { states, ..Default::default() });
        }
        // Role names from the enum, like libatspi does locally ("button", not Qt's "push button").
        let role = match p.get_role().await {
            Ok(r) => r.name().to_string(),
            Err(_) => p.get_role_name().await.unwrap_or_default(),
        };
        let name = p.name().await.unwrap_or_default();
        let ifaces = p.get_interfaces().await.unwrap_or_default();
        let editable_iface = ifaces.contains(Interface::EditableText);
        let mut node = RawNode {
            local: self.extents(r).await,
            actions: if ifaces.contains(Interface::Action) { self.actions(r).await } else { vec![] },
            text: if editable_iface && role != "password text" && ifaces.contains(Interface::Text) {
                self.text(r).await
            } else {
                String::new()
            },
            handle: format!("{}{}", r.name_as_str().unwrap_or(""), r.path_as_str()),
            role,
            name,
            states,
            editable_iface,
            children: vec![],
        };
        // ChildCount + GetChildAtIndex like libatspi: Qt's GetChildren can
        // leave out children (seen on Dolphin's disabled Back/Forward).
        let count = p.child_count().await.unwrap_or(0);
        for i in 0..count {
            let Ok(c) = p.get_child_at_index(i).await else { continue };
            if let Some(child) = Box::pin(self.read(&c, depth + 1, limits, budget)).await {
                node.children.push(child);
            }
        }
        Some(node)
    }

    /// Snapshot of the window owned by `pid`, whose KWin frame is `frame`.
    /// Open popups (menus, combo lists) of the app: showing toplevels other
    /// than the active frame, see [`is_popup_toplevel`].
    pub async fn popups(&self, app: &ObjectRefOwned, top: &ObjectRefOwned, limits: &Limits, budget: &mut usize) -> Vec<RawNode> {
        let mut out = vec![];
        let Ok(app_p) = self.proxy(app).await else { return out };
        let Ok(mut children) = app_p.get_children().await else { return out };
        // Qt popups are not among the children: add the menus the event watch
        // saw for this app (same bus name), newest first.
        let app_bus = app.name_as_str().unwrap_or("").to_string();
        for (name, path) in self.menus.menus().into_iter().rev() {
            if name != app_bus {
                continue;
            }
            let Some(r) = object_ref(&name, &path) else { continue };
            if !children.contains(&r) {
                children.push(r);
            }
        }
        if std::env::var_os("WAYDIVE_DEBUG_MENUS").is_some() {
            for (name, path) in self.menus.menus().into_iter().rev().take(4) {
                let Some(r) = object_ref(&name, &path) else { continue };
                let Ok(t) = self.proxy(&r).await else { continue };
                let role = t.get_role().await.map(|r| r.name().to_string()).unwrap_or_default();
                let st: Vec<String> = t.get_state().await.map(|s| state_names(s).into_iter().collect()).unwrap_or_default();
                eprintln!("menuwatch: {} {role} {{{}}} n={} {:?}", if name == app_bus { "this" } else { "other" }, st.join(","), t.child_count().await.unwrap_or(0), self.extents(&r).await);
            }
        }
        for c in children {
            if c == *top {
                continue;
            }
            let Ok(p) = self.proxy(&c).await else { continue };
            let (Ok(role), Ok(ss)) = (p.get_role().await, p.get_state().await) else { continue };
            if !is_popup_toplevel(role.name(), &state_names(ss)) {
                continue;
            }
            if let Some(raw) = Box::pin(self.read(&c, 0, limits, budget)).await {
                out.push(raw);
            }
        }
        out
    }

    /// Does the window have keyboard focus (AT-SPI `active` on its frame), and the height of its
    /// title bar (frame height minus client height). None when the app is not on the a11y bus.
    pub async fn focus_state(&self, pid: u32, title: &str, frame: Rect) -> Result<Option<(bool, Option<f64>)>> {
        let Some(app) = self.find_app(pid).await? else { return Ok(None) };
        let Some(top) = self.active_frame(&app, title).await? else { return Ok(None) };
        let p = self.proxy(&top).await?;
        let active = state_names(p.get_state().await?).contains("active");
        let deco = self.extents(&top).await.map(|c| frame.h - c.h).filter(|d| (10.0..=80.0).contains(d));
        Ok(Some((active, deco)))
    }

    pub async fn snapshot(&self, pid: u32, title: &str, wm_class: &str, frame: Rect, limits: &Limits) -> Result<Snapshot> {
        let mut snap = Snapshot { window_title: title.into(), app: wm_class.into(), ..Default::default() };
        let Some(app) = self.find_app_waiting(pid).await? else { return Ok(snap) };
        if let Ok(p) = self.proxy(&app).await {
            snap.app = p.name().await.unwrap_or_else(|_| wm_class.into());
        }
        let Some(top) = self.active_frame(&app, title).await? else { return Ok(snap) };
        let client = self.extents(&top).await;
        let wf = WindowFrame { frame, client_width: client.map(|c| c.w), client_height: client.map(|c| c.h) };
        // Read more than max_nodes: hidden and non-interactive nodes are filtered later.
        let mut budget = limits.max_nodes * 8;
        let popups = self.popups(&app, &top, limits, &mut budget).await;
        if let Some(raw) = self.read(&top, 0, limits, &mut budget).await {
            let (nodes, n_popup, truncated) = flatten_with_popups(&raw, &popups, &wf, limits);
            snap.nodes = nodes;
            snap.popup_nodes = n_popup;
            snap.truncated = truncated || budget == 0;
        }
        snap.frame = Some(wf);
        Ok(snap)
    }
}

fn object_ref(name: &str, path: &str) -> Option<ObjectRefOwned> {
    let n = zbus::names::UniqueName::try_from(name.to_string()).ok()?;
    let p = zbus::zvariant::ObjectPath::try_from(path.to_string()).ok()?;
    Some(atspi::ObjectRef::new_owned(n, p))
}

/// Actions tried in this order when "clicking" through AT-SPI.
pub const PREFERRED_ACTIONS: &[&str] = &["Press", "press", "click", "Click", "activate", "Activate", "Toggle", "toggle"];

/// Index and name of the best action, as in `atspi.do_default_action`.
pub fn pick_action(names: &[String]) -> Option<(i32, &str)> {
    PREFERRED_ACTIONS
        .iter()
        .find_map(|want| names.iter().position(|n| n == want).map(|i| (i as i32, *want)))
}

/// Split a node handle ("<unique bus name><object path>") into its parts.
pub fn split_handle(handle: &str) -> Option<(&str, &str)> {
    let i = handle.find('/')?;
    let (name, path) = handle.split_at(i);
    (name.starts_with(':') && name.len() > 1).then_some((name, path))
}

impl Reader {
    /// Run the best action of the element behind `handle`; returns its name.
    pub async fn do_default_action(&self, handle: &str) -> Option<String> {
        let (name, path) = split_handle(handle)?;
        let act = ActionProxy::builder(self.bus()).destination(name.to_string()).ok()?.path(path.to_string()).ok()?.build().await.ok()?;
        let names: Vec<String> = act.get_actions().await.ok()?.into_iter().map(|a| a.name).collect();
        let (i, want) = pick_action(&names)?;
        act.do_action(i).await.ok()?.then(|| want.to_string())
    }

    pub async fn grab_focus(&self, handle: &str) -> bool {
        let Some((name, path)) = split_handle(handle) else { return false };
        let Ok(b) = ComponentProxy::builder(self.bus()).destination(name.to_string()) else { return false };
        let Ok(b) = b.path(path.to_string()) else { return false };
        let Ok(c) = b.build().await else { return false };
        c.grab_focus().await.unwrap_or(false)
    }

    /// Is the app that owns this object a Qt app? (asks the object for its application)
    async fn toolkit_is_qt(&self, name: &str, path: &str) -> bool {
        let Ok(b) = AccessibleProxy::builder(self.bus()).destination(name.to_string()) else { return false };
        let Ok(b) = b.path(path.to_string()) else { return false };
        let Ok(acc) = b.build().await else { return false };
        let Ok(app) = acc.get_application().await else { return false };
        let app_path = app.path_as_str().to_string();
        // no property cache: Qt answers Get but not GetAll for org.a11y.atspi.Application
        let Ok(b) = ApplicationProxy::builder(self.bus()).destination(name.to_string()) else { return false };
        let Ok(b) = b.path(app_path) else { return false };
        let Ok(a) = b.cache_properties(zbus::proxy::CacheProperties::No).build().await else { return false };
        match a.toolkit_name().await {
            Ok(t) => t.to_ascii_lowercase().contains("qt"),
            Err(e) => { eprintln!("waydive: toolkit_name: {e}"); false }
        }
    }

    /// Insert `text` at the caret (or at the end). False if unsupported.
    pub async fn insert_text(&self, handle: &str, text: &str) -> bool {
        let Some((name, path)) = split_handle(handle) else { return false };
        let mut pos = -1;
        if let Ok(b) = TextProxy::builder(self.bus()).destination(name.to_string()) {
            if let Ok(b) = b.path(path.to_string()) {
                if let Ok(t) = b.build().await {
                    pos = t.caret_offset().await.unwrap_or(-1);
                    if pos < 0 {
                        pos = t.character_count().await.unwrap_or(0);
                    }
                }
            }
        }
        let Ok(b) = EditableTextProxy::builder(self.bus()).destination(name.to_string()) else { return false };
        let Ok(b) = b.path(path.to_string()) else { return false };
        let Ok(e) = b.build().await else { return false };
        // The length argument is read differently: GTK (and libatspi) take bytes,
        // Qt resizes a QString to it, so it takes characters. Bytes sent to Qt
        // made it read past the text and type garbage after Czech diacritics.
        let qt = self.toolkit_is_qt(name, path).await;
        e.insert_text(pos.max(0), text, insert_length(text, qt)).await.unwrap_or(false)
    }
}

/// The InsertText length for a toolkit: characters for Qt, bytes otherwise.
pub fn insert_length(text: &str, qt: bool) -> i32 {
    if qt { text.chars().count() as i32 } else { text.len() as i32 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_length_follows_the_toolkit() {
        let t = "Příliš žluťoučký kůň úpěl ďábelské ódy.";
        assert_eq!(insert_length(t, true), 39);   // Qt: characters
        assert_eq!(insert_length(t, false), 54);  // GTK: bytes
        assert_eq!(insert_length("abc", true), insert_length("abc", false));
    }

    #[test]
    fn states_map_to_core_names() {
        let ss: StateSet = [State::Showing, State::Focused, State::Enabled].into_iter().collect();
        let names = state_names(ss);
        assert!(names.contains("showing") && names.contains("focused") && !names.contains("disabled"));
        let ss: StateSet = [State::Showing].into_iter().collect();
        assert!(state_names(ss).contains("disabled"));
    }

    #[test]
    fn action_choice_and_handles() {
        let names: Vec<String> = ["SetFocus", "Toggle", "Press"].iter().map(|s| s.to_string()).collect();
        assert_eq!(pick_action(&names), Some((2, "Press")));
        assert_eq!(pick_action(&names[..2]), Some((1, "Toggle")));
        assert_eq!(pick_action(&names[..1]), None);
        assert_eq!(split_handle(":1.42/org/a11y/atspi/accessible/7"), Some((":1.42", "/org/a11y/atspi/accessible/7")));
        assert_eq!(split_handle("/no/name"), None);
        assert_eq!(split_handle("h1"), None);
    }
}
