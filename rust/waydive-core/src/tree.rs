//! Accessibility tree -> numbered element list for the model.
//!
//! Platform-independent: a reader (AT-SPI on Linux, later AX / UIA) builds a
//! [`RawNode`] tree in window-local coordinates; [`flatten`] keeps visible,
//! interactive elements, moves them to global coordinates and numbers them.
//! Same filter and render format as `src/waydive/atspi.py`.

use crate::geometry::{Rect, WindowFrame};
use std::collections::BTreeSet;

/// Roles worth showing to a model. Unnamed containers are skipped but still
/// walked, so their children appear.
pub const INTERACTIVE_ROLES: &[&str] = &[
    "push button", "button", "toggle button", "check box", "radio button",
    "menu item", "check menu item", "radio menu item", "menu", "menu bar",
    "combo box", "list item", "tree item", "table cell", "page tab", "link",
    "text", "entry", "password text", "spin button", "slider", "scroll bar",
    "tool bar", "icon", "terminal", "document text", "document frame",
    "dialog", "alert", "label", "heading", "status bar", "tree table",
];

/// Roles shown even without a name (fields are often unnamed).
const UNNAMED_OK: &[&str] = &["text", "entry", "password text", "terminal", "document text"];

/// States shown to the model, in this order after sorting.
const SHOWN_STATES: &[&str] = &["checked", "disabled", "expanded", "focused", "selected"];

/// One element as read from the platform, before filtering.
#[derive(Debug, Clone, Default)]
pub struct RawNode {
    pub role: String,
    pub name: String,
    /// Window-local logical coordinates.
    pub local: Option<Rect>,
    /// Lower-case state names: showing, focused, checked, selected, expanded,
    /// active, editable, disabled.
    pub states: BTreeSet<String>,
    pub actions: Vec<String>,
    /// Has an editable-text interface.
    pub editable_iface: bool,
    pub text: String,
    pub children: Vec<RawNode>,
    /// Opaque handle for acting on the element later (e.g. D-Bus path).
    pub handle: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Node {
    pub id: u32,
    pub role: String,
    pub name: String,
    /// Global logical coordinates.
    pub bbox: Rect,
    pub states: BTreeSet<String>,
    pub actions: Vec<String>,
    pub editable: bool,
    pub text: String,
    pub depth: u32,
    pub handle: String,
}

/// Python `repr()` of a str, enough for names shown to the model.
fn py_repr(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

fn truncate(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

impl Node {
    pub fn render(&self) -> String {
        let (cx, cy) = self.bbox.center();
        let mut parts = vec![format!("[{}] {}", self.id, self.role)];
        if !self.name.is_empty() {
            parts.push(py_repr(truncate(&self.name, 60)));
        }
        if self.editable {
            parts.push(format!("value={}", py_repr(truncate(&self.text, 40))));
        }
        let flags: Vec<&str> = SHOWN_STATES.iter().copied().filter(|s| self.states.contains(*s)).collect();
        if !flags.is_empty() {
            parts.push(format!("{{{}}}", flags.join(",")));
        }
        if !self.actions.is_empty() {
            parts.push(format!("actions={}", self.actions.join("/")));
        }
        parts.push(format!("@({cx},{cy})"));
        parts.join(" ")
    }
}

#[derive(Debug, Clone, Default)]
pub struct Snapshot {
    pub window_title: String,
    pub app: String,
    pub nodes: Vec<Node>,
    pub frame: Option<WindowFrame>,
    pub truncated: bool,
    pub window_id: String,
    /// The first `popup_nodes` nodes belong to an open popup (menu, combo
    /// list) of the same application, listed first because it is on top.
    pub popup_nodes: usize,
    /// KWin calls the window active but it has no keyboard focus (AT-SPI frame not `active`).
    pub no_keyboard: bool,
}

impl Snapshot {
    pub fn by_id(&self, id: u32) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn find(&self, name: &str, role: Option<&str>) -> Vec<&Node> {
        let name_l = name.to_lowercase();
        self.nodes
            .iter()
            .filter(|n| n.name.to_lowercase().contains(&name_l) && role.is_none_or(|r| n.role == r))
            .collect()
    }

    pub fn render(&self, limit: Option<usize>) -> String {
        let mut lines = vec![format!("window: {} app: {}", py_repr(&self.window_title), self.app)];
        if self.no_keyboard {
            lines.push("keyboard: this window does not have the keyboard yet; keys and paste click its title bar first".into());
        }
        if self.popup_nodes > 0 {
            lines.push(format!("popup open: [1]..[{}] are in it (Escape closes it)", self.popup_nodes));
        }
        let shown = limit.map_or(self.nodes.len(), |l| l.min(self.nodes.len()));
        for n in &self.nodes[..shown] {
            lines.push(format!("{}{}", "  ".repeat(n.depth.min(6) as usize), n.render()));
        }
        if self.truncated || shown < self.nodes.len() {
            lines.push("... (tree truncated)".into());
        }
        lines.join("\n")
    }
}

pub struct Limits {
    pub max_nodes: usize,
    pub max_depth: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self { max_nodes: 400, max_depth: 40 }
    }
}

/// Toplevels that are popups rather than windows: Qt menus and combo lists
/// are separate toplevels of the application in AT-SPI, outside the active
/// frame, so a frame-only walk never sees them.
/// Narrow on purpose: "window" or "list" could catch a second window of the
/// app, "tool tip" is not interactive. Combo lists: add once seen live.
pub const POPUP_ROLES: &[&str] = &["popup menu", "menu"];

/// A showing menu toplevel. An open menu usually holds the keyboard focus, so
/// it may well be "active"; it is still never the window itself.
pub fn is_popup_toplevel(role: &str, states: &BTreeSet<String>) -> bool {
    POPUP_ROLES.contains(&role) && states.contains("showing")
}

/// Which toplevel of an app is the window the user sees, given (role, name,
/// states) of each: popups never; then the active one; then the one named
/// like the KWin window title; then the first showing one.
pub fn choose_frame(tops: &[(String, String, BTreeSet<String>)], title: &str) -> Option<usize> {
    let ok = |i: &usize| {
        let (role, _, st) = &tops[*i];
        !POPUP_ROLES.contains(&role.as_str()) && st.contains("showing")
    };
    let idx = || (0..tops.len()).filter(ok);
    idx().find(|i| tops[*i].2.contains("active"))
        .or_else(|| idx().find(|i| !tops[*i].1.is_empty() && (tops[*i].1 == title || title.starts_with(&tops[*i].1))))
        .or_else(|| idx().next())
}

/// Like [`flatten`], with open popups first. Popup coordinates are taken to
/// be in the parent window's space, which is how Qt positions xdg popups on
/// Wayland (to be confirmed live, see docs/live-tests.md).
/// Returns (nodes, number of popup nodes, truncated).
pub fn flatten_with_popups(top: &RawNode, popups: &[RawNode], frame: &WindowFrame, limits: &Limits) -> (Vec<Node>, usize, bool) {
    let mut nodes = Vec::new();
    let mut truncated = false;
    for p in popups {
        walk(p, 0, frame, limits, &mut nodes, &mut truncated);
    }
    let n_popup = nodes.len();
    walk(top, 0, frame, limits, &mut nodes, &mut truncated);
    (nodes, n_popup, truncated)
}

/// Filter and number the tree of one toplevel. Returns (nodes, truncated).
pub fn flatten(top: &RawNode, frame: &WindowFrame, limits: &Limits) -> (Vec<Node>, bool) {
    let mut nodes = Vec::new();
    let mut truncated = false;
    walk(top, 0, frame, limits, &mut nodes, &mut truncated);
    (nodes, truncated)
}

fn walk(acc: &RawNode, depth: u32, frame: &WindowFrame, limits: &Limits, out: &mut Vec<Node>, truncated: &mut bool) {
    if depth > limits.max_depth {
        return;
    }
    if out.len() >= limits.max_nodes {
        *truncated = true;
        return;
    }
    if !acc.states.contains("showing") {
        return; // hidden subtree
    }
    if let Some(local) = acc.local {
        let wanted = INTERACTIVE_ROLES.contains(&acc.role.as_str())
            && !local.is_empty()
            && (!acc.name.is_empty() || UNNAMED_OK.contains(&acc.role.as_str()));
        if wanted {
            let editable = acc.editable_iface && acc.states.contains("editable");
            let text = if editable && acc.role != "password text" { truncate(&acc.text, 200).to_string() } else { String::new() };
            out.push(Node {
                id: out.len() as u32 + 1,
                role: acc.role.clone(),
                name: acc.name.clone(),
                bbox: frame.local_to_global(local),
                states: acc.states.clone(),
                actions: acc.actions.clone(),
                editable,
                text,
                depth,
                handle: acc.handle.clone(),
            });
        }
    }
    for c in &acc.children {
        walk(c, depth + 1, frame, limits, out, truncated);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(role: &str, name: &str, r: (f64, f64, f64, f64), states: &[&str], children: Vec<RawNode>) -> RawNode {
        RawNode {
            role: role.into(),
            name: name.into(),
            local: Some(Rect::new(r.0, r.1, r.2, r.3)),
            states: states.iter().map(|s| s.to_string()).collect(),
            children,
            ..Default::default()
        }
    }

    fn sample() -> RawNode {
        let mut loc = n("text", "Location", (100.0, 10.0, 400.0, 30.0), &["showing", "editable", "focused"], vec![]);
        loc.editable_iface = true;
        loc.text = "/home/user/Documents".into();
        let mut pw = n("password text", "Heslo", (100.0, 50.0, 200.0, 30.0), &["showing", "editable"], vec![]);
        pw.editable_iface = true;
        pw.text = "secret".into();
        let mut btn = n("push button", "Create Folder", (10.0, 10.0, 80.0, 30.0), &["showing"], vec![]);
        btn.actions = vec!["Press".into(), "SetFocus".into()];
        n("frame", "Documents — Dolphin", (0.0, 0.0, 800.0, 600.0), &["showing", "active"], vec![
            n("panel", "", (0.0, 0.0, 800.0, 600.0), &["showing"], vec![btn, loc, pw]),
            // hidden subtree: its child must not appear
            n("panel", "", (0.0, 0.0, 800.0, 600.0), &[], vec![n("push button", "Hidden", (1.0, 1.0, 5.0, 5.0), &["showing"], vec![])]),
            n("label", "", (0.0, 0.0, 10.0, 10.0), &["showing"], vec![]),                // unnamed label: skipped
            n("push button", "Zero", (5.0, 5.0, 0.0, 10.0), &["showing"], vec![]),       // empty box: skipped
        ])
    }

    fn frame() -> WindowFrame {
        WindowFrame { frame: Rect::new(446.0, 286.0, 800.0, 628.0), client_width: Some(800.0), client_height: Some(600.0) }
    }

    #[test]
    fn filters_and_numbers() {
        let (nodes, trunc) = flatten(&sample(), &frame(), &Limits::default());
        assert!(!trunc);
        let names: Vec<&str> = nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["Create Folder", "Location", "Heslo"]);
        assert_eq!(nodes.iter().map(|n| n.id).collect::<Vec<_>>(), [1, 2, 3]);
        // window-local -> global: titlebar 28 px
        assert_eq!(nodes[0].bbox, Rect::new(456.0, 324.0, 80.0, 30.0));
        // password text is never read
        assert!(nodes[2].editable && nodes[2].text.is_empty());
    }

    #[test]
    fn render_matches_python_format() {
        let (nodes, _) = flatten(&sample(), &frame(), &Limits::default());
        let s = Snapshot { window_title: "Documents — Dolphin".into(), app: "dolphin".into(), nodes, ..Default::default() };
        assert_eq!(
            s.render(None),
            "window: 'Documents — Dolphin' app: dolphin\n\
             \x20   [1] push button 'Create Folder' actions=Press/SetFocus @(496,339)\n\
             \x20   [2] text 'Location' value='/home/user/Documents' {focused} @(746,339)\n\
             \x20   [3] password text 'Heslo' value='' @(646,379)"
        );
        assert!(s.render(Some(1)).ends_with("... (tree truncated)"));
        assert_eq!(s.find("loc", None).len(), 1);
        assert_eq!(s.find("loc", Some("push button")).len(), 0);
        assert_eq!(s.by_id(3).unwrap().role, "password text");
    }

    #[test]
    fn max_nodes_truncates() {
        let (nodes, trunc) = flatten(&sample(), &frame(), &Limits { max_nodes: 1, max_depth: 40 });
        assert_eq!(nodes.len(), 1);
        assert!(trunc);
    }

    #[test]
    fn repr_quotes() {
        assert_eq!(py_repr("it's"), "\"it's\"");
        assert_eq!(py_repr("a\nb"), "'a\\nb'");
    }

    #[test]
    fn popups_come_first_and_are_announced() {
        let st = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let leaf = |role: &str, name: &str, y: f64| RawNode { role: role.into(), name: name.into(), local: Some(Rect::new(10.0, y, 80.0, 20.0)), states: st(&["showing"]), ..Default::default() };
        let top = RawNode { role: "frame".into(), states: st(&["showing", "active"]), children: vec![leaf("push button", "Open", 5.0)], ..Default::default() };
        let menu = RawNode { role: "popup menu".into(), states: st(&["showing"]), children: vec![leaf("menu item", "Copy", 40.0), leaf("menu item", "Paste", 60.0)], ..Default::default() };
        let wf = WindowFrame { frame: Rect::new(100.0, 200.0, 400.0, 300.0), client_width: Some(400.0), client_height: Some(300.0) };
        let (nodes, n, _) = flatten_with_popups(&top, &[menu.clone()], &wf, &Limits::default());
        assert_eq!(n, 2);
        assert_eq!(nodes.iter().map(|n| (n.id, n.name.as_str())).collect::<Vec<_>>(), [(1, "Copy"), (2, "Paste"), (3, "Open")]);
        assert_eq!(nodes[0].bbox, wf.local_to_global(Rect::new(10.0, 40.0, 80.0, 20.0)), "parent-space mapping");
        let snap = Snapshot { window_title: "Doc".into(), app: "kate".into(), nodes, popup_nodes: n, ..Default::default() };
        assert!(snap.render(None).starts_with("window: 'Doc' app: kate\npopup open: [1]..[2] are in it (Escape closes it)\n"));
        assert!(is_popup_toplevel("popup menu", &st(&["showing"])));
        assert!(!is_popup_toplevel("popup menu", &st(&[])), "hidden menu");
        assert!(!is_popup_toplevel("frame", &st(&["showing"])), "another main window");
        assert!(is_popup_toplevel("popup menu", &st(&["showing", "active"])), "a focused menu is still a popup");
        assert!(!is_popup_toplevel("tool tip", &st(&["showing"])));
        let t = |r: &str, n: &str, s: &[&str]| (r.to_string(), n.to_string(), st(s));
        // live 21. 12.: with the context menu open the tree came back empty
        let tops = [t("frame", "waydive-bench — Dolphin", &["showing"]), t("popup menu", "", &["showing", "active"])];
        assert_eq!(choose_frame(&tops, "waydive-bench — Dolphin"), Some(0));
        let tops = [t("frame", "Other", &["showing"]), t("frame", "Stažené — Dolphin", &["showing"])];
        assert_eq!(choose_frame(&tops, "Stažené — Dolphin"), Some(1), "named like the window title");
        let tops = [t("frame", "A", &["showing"]), t("dialog", "Nová složka", &["showing", "active"])];
        assert_eq!(choose_frame(&tops, "A"), Some(1), "an active dialog wins");
        assert_eq!(choose_frame(&[t("popup menu", "", &["showing"])], "x"), None);
        let (same, n0, _) = flatten_with_popups(&top, &[], &wf, &Limits::default());
        assert_eq!((same, n0), (flatten(&top, &wf, &Limits::default()).0, 0));
    }
}
