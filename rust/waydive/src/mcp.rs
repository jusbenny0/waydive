//! MCP server over stdio (newline-delimited JSON-RPC 2.0), same tools and
//! texts as `mcp_server.py`.
//!
//! Small on purpose: initialize, ping, tools/list, tools/call. Written by
//! hand instead of pulling in an SDK, so the whole protocol path is unit
//! tested here without a desktop. Loading the server touches nothing: the
//! controller (and with it AT-SPI) is created at the first tool call.

use serde_json::{json, Value};
use std::io::{BufRead, Write};
use waydive_core::controller::{Controller, Error, Outcome, Platform};
use waydive_core::find::{find_nodes, fold, pick, resolve_folder, App};

pub const INSTRUCTIONS_KDE: &str = "\
Waydive controls the user's KDE Plasma desktop (Wayland): it sees windows
through the accessibility tree and moves the real mouse and keyboard.

Use it when the user asks to do something in a desktop application
(\"otevři v Dolphinu Stažené\", \"v Nastavení zapni noční barvy\"), or when a
task needs a native window or dialog. If the same result is reachable through
a shell, files, an API or a browser tool and the user did not ask for the app,
use that instead: it is faster and does not take over the screen.

How to do a task from one sentence:
1. list_apps (optionally with a query) shows open windows and installed apps.
   Reuse an open window with focus_window; otherwise open_path for a folder or
   file (user folders by name: \"Stažené\", \"Downloads\", \"Dokumenty\") or
   launch_app with the app id (for an app that runs only as a tray icon,
   e.g. a chat client, launch_app brings its window back).
2. wait_for a word you expect (window title or a label) after opening.
3. Act by visible label: click_text, find; or by id from observe. Every action
   returns the new tree, so check it before the next step. For a menu command
   in a KDE app, app_actions + app_action is the most reliable way (no menu has
   to be opened); keyboard shortcuts (press_key) are next.
4. Finish by saying what is now on screen. Call guide(app) for recipes
   (Dolphin, Kate, System Settings, Konsole, Okular, file dialogs).

Labels are in the UI language (often Czech); matching ignores case and
diacritics. If the tree is empty or unclear, use screenshot and
click_in_screenshot. Terminals, password fields, payments and system keys pop
up a confirmation for the human; on NOT DONE, do not retry: ask the user.
";

pub const INSTRUCTIONS_WIN: &str = "\
Waydive controls the user's Windows desktop: it sees windows through UI
Automation and moves the real mouse and keyboard.

Use it when the user asks to do something in a desktop application
(\"otevři v Průzkumníku Stažené soubory\", \"v Nastavení zapni noční světlo\"), or
when a task needs a native window or dialog. If the same result is reachable
through a shell, files, an API or a browser tool and the user did not ask for
the app, use that instead: it is faster and does not take over the screen.

How to do a task from one sentence:
1. list_apps (optionally with a query) shows open windows and installed apps
   (Start menu). Reuse an open window with focus_window; otherwise open_path
   for a folder or file (user folders by name: \"Stažené\", \"Downloads\",
   \"Dokumenty\") or launch_app with the app id from list_apps.
2. wait_for a word you expect (window title or a label) after opening.
3. Act by visible label: click_text, find; or by id from observe. Every action
   returns the new tree, so check it before the next step. Keyboard shortcuts
   (press_key) are often faster than menus. app_actions is KDE only.
4. Finish by saying what is now on screen. Call guide(app) for recipes
   (Explorer, Notepad, Settings, terminals, file dialogs).

Labels are in the UI language (often Czech); matching ignores case and
diacritics. If the tree is empty or unclear, use screenshot and
click_in_screenshot. Windows of programs running as administrator cannot be
controlled. Terminals, password fields, payments, sign-in and UAC windows and
system keys pop up a confirmation for the human; on NOT DONE, do not retry:
ask the user.
";

pub const WINDOWS: bool = cfg!(windows);

pub fn instructions() -> &'static str {
    if WINDOWS { INSTRUCTIONS_WIN } else { INSTRUCTIONS_KDE }
}

/// Windows recipes for the `guide` tool.
pub const GUIDES_WIN: &[(&str, &str)] = &[
    ("general", "\
General: one action, then read the returned tree. Prefer element ids or click_text
over coordinates. Menus: click the menu name, then the item; an open context menu is
listed first in observe ('popup open'). Escape closes menus and dialogs. Alt shows
the menu bar of classic apps. Ctrl+L or Alt+D focuses an address bar. If a click seems
to do nothing, observe again: the UI may still be loading (wait_for)."),
    ("explorer", "\
File Explorer / Průzkumník souborů (id explorer):
- Open a folder: open_path('Stažené' | '~/Documents' | 'C:\\\\Temp') opens it in Explorer.
  In an open window: press_key ctrl+l, type_text the path with submit=true.
- Views: ctrl+shift+6 details (columns Name/Date modified/Size), ctrl+shift+2 large icons.
- Newest file first: in details view click_text the column header 'Datum změny'/'Date modified'.
- Search in the folder: ctrl+e or F3, then type_text.
- New folder ctrl+shift+n, rename F2, open the selected file enter.
- Delete moves to the Recycle Bin; do it only when the user asked for it."),
    ("notepad", "\
Notepad / Poznámkový blok (id notepad): new tab/document ctrl+n, open ctrl+o, save
ctrl+s (file dialog, see 'dialog'), find ctrl+f, replace ctrl+h. type_text into the
'document text' or 'text' element; any text (Czech included) is typed as unicode."),
    ("settings", "\
Settings / Nastavení (id settings): launch_app('settings'), wait_for('Najít nastavení'
or 'Find a setting'), type_text into that search box, then click_text the result.
Change one setting at a time. Settings that affect security or accounts need the
user's explicit request; UAC prompts cannot be clicked by waydive (secure desktop)."),
    ("terminal", "\
Terminals (Windows Terminal, PowerShell, cmd): every typed command asks the human
for confirmation. If you have your own shell tool, run commands there instead and only
use the terminal window when the user wants to see it there."),
    ("dialog", "\
File dialogs (Open/Save): the file name field ('Název souboru'/'File name') is focused
when the dialog opens. type_text a full path and submit=true. Escape cancels."),
    ("tray", "\
Apps in the notification area (tray): the taskbar is not part of the active window,
so observe does not list it. launch_app('<id>') with the id from list_apps usually
brings a running app's window back; otherwise tell the user rather than clicking
around the taskbar blindly."),
    ("browser", "\
Browsers (Edge, Chrome, Firefox, Brave): if a browser tool (e.g. Claude in Chrome) is
available, use it for web pages. Waydive is for the browser's native parts:
file pickers, download prompts, permission bubbles, window management."),
];

/// Recipes returned by the `guide` tool, by app.
pub const GUIDES: &[(&str, &str)] = &[
    ("general", "\
General: one action, then read the returned tree. Prefer element ids or click_text
over coordinates. Menus: click the menu name (e.g. 'Zobrazit'/'View'), then the item;
an open menu is listed first in observe ('popup open'). Escape closes menus and
dialogs. Ctrl+L focuses an address/location bar in most apps. If a click seems to do
nothing, observe again: the UI may still be loading (wait_for)."),
    ("dolphin", "\
Dolphin (file manager, id org.kde.dolphin):
- Open a folder: open_path('Stažené' | '~/Projekty' | '/tmp') opens it in Dolphin.
  In an open window: press_key ctrl+l, type_text the path with submit=true.
- Views: ctrl+1 icons, ctrl+2 compact, ctrl+3 details (columns Name/Size/Modified).
- Newest file first: in details view click_text the column header 'Změněno'/'Modified'
  (click again to flip the order), or menu Zobrazit/View > Řadit podle/Sort By >
  Změněno/Modified and Sestupně/Descending.
- Only some files: ctrl+i opens the filter bar, type e.g. '.pdf'. Search in the
  folder tree: ctrl+f.
- Select a file: click_text its name; open it: press_key enter (PDF opens in Okular).
- Rename F2, hidden files alt+. (or app_action 'show_hidden_files'), new folder:
  app_action 'create_dir' opens the 'Create Folder' dialog (F10 did not work in tests).
- Any menu command: app_actions('<word>') lists matching actions with their labels.
- Delete moves to the trash; do it only when the user asked for it."),
    ("kate", "\
Kate / KWrite (text editor, ids org.kde.kate, org.kde.kwrite):
- Open a file: open_path('~/poznamky.txt') or ctrl+o (file dialog, see 'dialog').
- New document ctrl+n, save ctrl+s, find ctrl+f, replace ctrl+r, go to line ctrl+g.
- type_text into the 'document text' element; long text is pasted."),
    ("systemsettings", "\
System Settings (id systemsettings):
- launch_app('systemsettings'), wait_for('Hledat' or 'Search'), type_text into the
  search field at the top left, then click_text the module in the results.
- Change one setting at a time and click_text 'Použít'/'Apply' when it is shown.
- Settings that affect security or accounts need the user's explicit request."),
    ("konsole", "\
Konsole (terminal, id org.kde.konsole): every typed command asks the human for
confirmation. If you have your own shell tool, run commands there instead and only
use Konsole when the user wants to see it in the terminal window."),
    ("okular", "\
Okular (PDF/document viewer, id org.kde.okular): open_path('file.pdf') opens it.
Find ctrl+f, go to page ctrl+g, zoom ctrl+plus/ctrl+minus, next page space."),
    ("dialog", "\
File dialogs (Open/Save): the file name field is focused when the dialog opens.
type_text a full path (folders end with /) and submit=true; several files can be
given as \"a.pdf\" \"b.pdf\" after entering their folder. Escape cancels."),
    ("tray", "\
Apps in the system tray (chat clients, sync tools): the tray is part of the panel,
not of the active window, so observe does not list it. launch_app('<app id>') asks a
running app over D-Bus to show its window (org.freedesktop.Application.Activate), the
same as a double click on its tray icon; list_apps shows the id. If the app does not
support that, the window stays hidden: then tell the user, do not click around the
panel blindly."),
    ("browser", "\
Browsers (Brave, Firefox, Chrome): if a browser tool (e.g. Claude in Chrome) is
available, use it for web pages. Waydive is for the browser's native parts:
file pickers, download prompts, permission bubbles, window management."),
];

pub fn guide(app: &str) -> String {
    if WINDOWS { guide_win(app) } else { guide_kde(app) }
}

pub fn guide_win(app: &str) -> String {
    let a = waydive_core::find::fold(app);
    let key = match a.as_str() {
        "" | "general" | "obecne" => "general",
        x if x.contains("explorer") || x.contains("pruzkumnik") || x.contains("soubor") || x.contains("file manager") || x.contains("slozk") => "explorer",
        x if x.contains("notepad") || x.contains("poznamkov") || x.contains("editor") => "notepad",
        x if x.contains("settings") || x.contains("nastaveni") => "settings",
        x if x.contains("terminal") || x.contains("powershell") || x.contains("cmd") || x.contains("prikazov") => "terminal",
        x if x.contains("dialog") || x.contains("open") || x.contains("save") || x.contains("ulozit") || x.contains("otevrit") => "dialog",
        x if x.contains("tray") || x.contains("liste") || x.contains("lista") || x.contains("oznamovac") || x.contains("chat") => "tray",
        x if x.contains("edge") || x.contains("firefox") || x.contains("chrom") || x.contains("brave") || x.contains("prohlizec") || x.contains("browser") => "browser",
        _ => {
            let names: Vec<&str> = GUIDES_WIN.iter().map(|g| g.0).collect();
            return format!("No recipe for '{app}'. Available: {}.\n\n{}", names.join(", "), GUIDES_WIN[0].1);
        }
    };
    let body = GUIDES_WIN.iter().find(|g| g.0 == key).map(|g| g.1).unwrap_or("");
    if key == "general" { body.to_string() } else { format!("{body}\n\n{}", GUIDES_WIN[0].1) }
}

pub fn guide_kde(app: &str) -> String {
    let a = waydive_core::find::fold(app);
    let key = match a.as_str() {
        "" | "general" | "obecne" => "general",
        x if x.contains("dolphin") || x.contains("soubor") || x.contains("file manager") => "dolphin",
        x if x.contains("kate") || x.contains("kwrite") || x.contains("editor") => "kate",
        x if x.contains("systemsettings") || x.contains("nastaveni") || x.contains("settings") => "systemsettings",
        x if x.contains("konsole") || x.contains("terminal") => "konsole",
        x if x.contains("okular") || x.contains("pdf") => "okular",
        x if x.contains("dialog") || x.contains("open") || x.contains("save") || x.contains("ulozit") || x.contains("otevrit") => "dialog",
        x if x.contains("tray") || x.contains("lista") || x.contains("liste") || x.contains("listy") || x.contains("zapzap") || x.contains("chat") => "tray",
        x if x.contains("brave") || x.contains("firefox") || x.contains("chrom") || x.contains("prohlizec") || x.contains("browser") => "browser",
        _ => {
            let names: Vec<&str> = GUIDES.iter().map(|g| g.0).collect();
            return format!("No recipe for '{app}'. Available: {}.\n\n{}", names.join(", "), GUIDES[0].1);
        }
    };
    let body = GUIDES.iter().find(|g| g.0 == key).map(|g| g.1).unwrap_or("");
    if key == "general" { body.to_string() } else { format!("{body}\n\n{}", GUIDES[0].1) }
}

/// Text of the `do` prompt: the procedure plus the user's task.
pub fn do_prompt(task: &str) -> String {
    let desk = if WINDOWS { "Windows" } else { "KDE" };
    format!("Do this on my {desk} desktop with the waydive tools: {task}\n\n\
Work step by step: list_apps, open or focus the right app, wait_for it, then use \
click_text / find / press_key / type_text and read the returned tree after every \
action. Call guide with the app name for its shortcuts. Stop and ask me if \
something is denied (NOT DONE) or ambiguous, and tell me at the end what is on \
screen now.")
}

const RENDER_LIMIT: usize = 150;

fn schema(props: Value, required: &[&str]) -> Value {
    json!({"type": "object", "properties": props, "required": required})
}

pub fn tool_list() -> Value {
    let int = json!({"type": "integer"});
    let opt_int = json!({"type": ["integer", "null"], "default": null});
    json!([
        {"name": "observe", "description": "List visible elements of the active window: [id] role 'name' {state} actions @(x,y).",
         "inputSchema": schema(json!({"max_elements": {"type": "integer", "default": 150}}), &[])},
        {"name": "screenshot", "description": "Screenshot of the active window (fallback when the tree is empty or unclear).\nTo click something seen only here, use click_in_screenshot with image pixels.",
         "inputSchema": schema(json!({}), &[])},
        {"name": "click_in_screenshot", "description": "Click a pixel of the LAST screenshot (for things missing from the tree).\nx,y are pixels of that image; they are converted to screen coordinates.",
         "inputSchema": schema(json!({"x": int, "y": int, "double": {"type": "boolean", "default": false}}), &["x", "y"])},
        {"name": "click", "description": "Click an element from the last observation (preferred) or global logical x,y.",
         "inputSchema": schema(json!({"element": opt_int, "x": opt_int, "y": opt_int,
            "button": {"type": "string", "default": "left"}, "double": {"type": "boolean", "default": false}}), &[])},
        {"name": "type_text", "description": "Type text into an element (or the focused widget). submit=True presses Enter after.",
         "inputSchema": schema(json!({"text": {"type": "string"}, "element": opt_int, "submit": {"type": "boolean", "default": false}}), &["text"])},
        {"name": "press_key", "description": "Press a key or combination, e.g. 'enter', 'ctrl+l', 'alt+tab', 'ctrl+shift+t'.",
         "inputSchema": schema(json!({"combo": {"type": "string"}}), &["combo"])},
        {"name": "scroll", "description": "Scroll by wheel notches (positive = down) over an element or point.",
         "inputSchema": schema(json!({"amount": int, "element": opt_int, "x": opt_int, "y": opt_int}), &["amount"])},
        {"name": "launch_app", "description": (if WINDOWS { "Start an application by its id from list_apps (Start menu), e.g. 'notepad', 'settings', 'explorer'." } else { "Start an application by .desktop id, e.g. 'org.kde.dolphin', 'systemsettings'." }),
         "inputSchema": schema(json!({"desktop_id": {"type": "string"}}), &["desktop_id"])},
        {"name": "open_path", "description": "Open a folder or document in its default application (no executables).",
         "inputSchema": schema(json!({"path": {"type": "string"}}), &["path"])},
        {"name": "focus_window", "description": "Bring a window to front by class ('dolphin') or title regex (by='name').",
         "inputSchema": schema(json!({"pattern": {"type": "string"}, "by": {"type": "string", "default": "class"}}), &["pattern"])},
        {"name": "list_apps", "description": "Open windows (class, title, which is active) and installed apps matching query (name, Czech name, category, id). Touches nothing.",
         "inputSchema": schema(json!({"query": {"type": "string", "default": ""}}), &[])},
        {"name": "find", "description": "Find elements of the active window by visible text (case and diacritics ignored), best match first. role filters, e.g. 'button', 'list item'.",
         "inputSchema": schema(json!({"text": {"type": "string"}, "role": {"type": ["string", "null"], "default": null}}), &["text"])},
        {"name": "click_text", "description": "Click the element whose label matches text (see find). If several match equally, nothing is clicked and the candidates are listed.",
         "inputSchema": schema(json!({"text": {"type": "string"}, "role": {"type": ["string", "null"], "default": null},
            "button": {"type": "string", "default": "left"}, "double": {"type": "boolean", "default": false}}), &["text"])},
        {"name": "wait_for", "description": "Wait until text appears in the active window (title or an element), e.g. after open_path or launch_app. gone=true waits until it disappears.",
         "inputSchema": schema(json!({"text": {"type": "string"}, "timeout_s": {"type": "number", "default": 10}, "gone": {"type": "boolean", "default": false}}), &["text"])},
        {"name": "app_actions", "description": "Menu actions of the active window's app (KDE apps: every menu and toolbar command, also ones without a shortcut), filtered by id or label. Touches nothing.",
         "inputSchema": schema(json!({"filter": {"type": "string", "default": ""}}), &[])},
        {"name": "app_action", "description": "Run a menu action of the active window's app by its id from app_actions, e.g. 'create_dir' in Dolphin. No pointer, no open menu needed. Deleting/closing actions ask the human.",
         "inputSchema": schema(json!({"name": {"type": "string"}}), &["name"])},
        {"name": "guide", "description": "Recipes and shortcuts for an app: dolphin, kate, systemsettings, konsole, okular, dialog, tray, browser, general.",
         "inputSchema": schema(json!({"app": {"type": "string", "default": "general"}}), &[])},
    ])
}

/// Standard base64 (for image content).
pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub enum Content {
    Text(String),
    Png(Vec<u8>),
}

impl Content {
    fn to_json(&self) -> Value {
        match self {
            Content::Text(t) => json!({"type": "text", "text": t}),
            Content::Png(p) => json!({"type": "image", "data": base64(p), "mimeType": "image/png"}),
        }
    }
}

/// Tool implementations on top of a lazily created controller.
pub struct Tools<P: Platform> {
    make: Box<dyn FnMut() -> Result<Controller<P>, String>>,
    desk: Option<Controller<P>>,
    /// Environment for list_apps / open_path, replaceable in tests.
    pub env: Env,
    /// Wait between polls of wait_for.
    pub poll: std::time::Duration,
}

/// What the "just say it" tools read from the system (files, not the desktop).
pub struct Env {
    pub home: String,
    pub folders: Vec<(String, String)>,
    pub apps: Box<dyn Fn() -> Vec<App>>,
}

impl Env {
    pub fn empty() -> Self {
        Env { home: String::new(), folders: vec![], apps: Box::new(Vec::new) }
    }
}

fn arg_i64(a: &Value, k: &str) -> Option<i64> {
    a.get(k).and_then(Value::as_i64)
}
fn arg_str<'a>(a: &'a Value, k: &str, default: &'a str) -> &'a str {
    a.get(k).and_then(Value::as_str).unwrap_or(default)
}
fn arg_bool(a: &Value, k: &str) -> bool {
    a.get(k).and_then(Value::as_bool).unwrap_or(false)
}
fn point(a: &Value) -> Option<(i64, i64)> {
    Some((arg_i64(a, "x")?, arg_i64(a, "y")?))
}
fn need_str<'a>(a: &'a Value, k: &str) -> Result<&'a str, Error> {
    a.get(k).and_then(Value::as_str).ok_or_else(|| Error::Invalid(format!("missing argument {k:?}")))
}

impl<P: Platform> Tools<P> {
    pub fn new(make: Box<dyn FnMut() -> Result<Controller<P>, String>>) -> Self {
        Self { make, desk: None, env: Env::empty(), poll: std::time::Duration::from_millis(400) }
    }

    fn desk(&mut self) -> Result<&Controller<P>, Error> {
        if self.desk.is_none() {
            self.desk = Some((self.make)().map_err(Error::Platform)?);
        }
        Ok(self.desk.as_ref().unwrap())
    }

    fn after(&mut self, detail: String, observe_after: bool) -> Result<Vec<Content>, Error> {
        if !observe_after {
            return Ok(vec![Content::Text(detail)]);
        }
        let d = self.desk()?;
        Ok(vec![Content::Text(match d.observe(400) {
            Ok(s) => format!("{detail}\n\n{}", s.render(Some(RENDER_LIMIT))),
            Err(e) => format!("{detail}\n\n(observe failed: {e})"),
        })])
    }

    fn guarded(&mut self, r: Result<Outcome, Error>, observe_after: bool) -> Result<Vec<Content>, Error> {
        match r {
            Ok(o) => self.after(o.detail, observe_after),
            Err(Error::Denied(e)) => Ok(vec![Content::Text(format!("NOT DONE: {e}"))]),
            Err(e) => Err(e),
        }
    }

    /// Run a tool. `Err` becomes an MCP tool error (`isError: true`).
    pub fn call(&mut self, name: &str, a: &Value) -> Result<Vec<Content>, Error> {
        let double = |a: &Value| if arg_bool(a, "double") { 2 } else { 1 };
        match name {
            "observe" => {
                let limit = arg_i64(a, "max_elements").unwrap_or(RENDER_LIMIT as i64).max(1) as usize;
                Ok(vec![Content::Text(self.desk()?.observe(400)?.render(Some(limit)))])
            }
            "screenshot" => Ok(vec![Content::Png(self.desk()?.screenshot(Some(1280))?.png)]),
            "click_in_screenshot" => {
                let (Some(x), Some(y)) = (arg_i64(a, "x"), arg_i64(a, "y")) else {
                    return Err(Error::Invalid("x and y are required".into()));
                };
                let r = self.desk()?.click_in_screenshot(x as f64, y as f64, arg_bool(a, "double"));
                if let Err(Error::Invalid(m)) = &r {
                    if m.contains("screenshot first") {
                        return Ok(vec![Content::Text("NOT DONE: take a screenshot first".into())]);
                    }
                }
                self.guarded(r, true)
            }
            "click" => {
                let el = arg_i64(a, "element").map(|v| v as u32);
                let r = self.desk()?.click(el, point(a), arg_str(a, "button", "left"), double(a));
                self.guarded(r, true)
            }
            "type_text" => {
                let text = need_str(a, "text")?.to_string();
                let el = arg_i64(a, "element").map(|v| v as u32);
                let r = self.desk()?.type_text(&text, el, arg_bool(a, "submit"), "auto");
                self.guarded(r, true)
            }
            "press_key" => {
                let combo = need_str(a, "combo")?.to_string();
                let r = self.desk()?.key(&combo);
                self.guarded(r, true)
            }
            "scroll" => {
                let amount = arg_i64(a, "amount").ok_or_else(|| Error::Invalid("missing argument \"amount\"".into()))? as i32;
                let el = arg_i64(a, "element").map(|v| v as u32);
                let r = self.desk()?.scroll(amount, el, point(a));
                self.guarded(r, true)
            }
            "launch_app" => {
                let id = need_str(a, "desktop_id")?.to_string();
                let r = self.desk()?.launch(&id);
                self.guarded(r, false)
            }
            "open_path" => {
                let p = resolve_folder(need_str(a, "path")?, &self.env.folders, &self.env.home);
                let r = self.desk()?.open_path(&p);
                self.guarded(r, false)
            }
            "focus_window" => {
                let pat = need_str(a, "pattern")?.to_string();
                let by_class = arg_str(a, "by", "class") != "name";
                let o = self.desk()?.focus_window(&pat, by_class)?;
                let ok = o.ok;
                self.after(o.detail, ok)
            }
            "list_apps" => {
                let q = arg_str(a, "query", "").to_string();
                let wins = self.desk()?.windows()?;
                let active = self.desk()?.active_window().map(|w| w.id).unwrap_or_default();
                let mut out = vec!["open windows:".to_string()];
                out.extend(wins.iter().filter(|w| q.is_empty() || fold(&format!("{} {}", w.wm_class, w.title)).contains(&fold(&q)))
                    .map(|w| format!("- {} '{}'{}", w.wm_class, w.title, if w.id == active { " (active)" } else { "" })));
                if out.len() == 1 {
                    out.push("- (none matching)".into());
                }
                let apps: Vec<App> = (self.env.apps)().into_iter().filter(|x| x.matches(&q)).collect();
                let limit = if q.is_empty() { 60 } else { 25 };
                out.push(format!("installed apps{} ({}):", if q.is_empty() { String::new() } else { format!(" matching '{q}'") }, apps.len()));
                out.extend(apps.iter().take(limit).map(|x| format!("- {}", x.line())));
                if apps.len() > limit {
                    out.push(format!("- … {} more, pass a query", apps.len() - limit));
                }
                if !self.env.folders.is_empty() {
                    let f: Vec<String> = self.env.folders.iter().map(|(k, v)| format!("{}={v}", k.to_lowercase())).collect();
                    out.push(format!("user folders: {}", f.join(", ")));
                }
                Ok(vec![Content::Text(out.join("\n"))])
            }
            "find" => {
                let text = need_str(a, "text")?.to_string();
                let role = a.get("role").and_then(Value::as_str).map(String::from);
                let snap = self.desk()?.observe(400)?;
                let hits = find_nodes(&snap, &text, role.as_deref());
                let mut out = vec![format!("window: '{}' app: {}", snap.window_title, snap.app)];
                if hits.is_empty() {
                    out.push(format!("nothing matches '{text}'"));
                } else {
                    out.extend(hits.iter().take(15).map(|n| n.render()));
                }
                Ok(vec![Content::Text(out.join("\n"))])
            }
            "click_text" => {
                let text = need_str(a, "text")?.to_string();
                let role = a.get("role").and_then(Value::as_str).map(String::from);
                let snap = self.desk()?.observe(400)?;
                let id = match pick(&snap, &text, role.as_deref()) {
                    Ok(n) => n.id,
                    Err(e) => return Ok(vec![Content::Text(format!("NOT DONE: {e}"))]),
                };
                let r = self.desk()?.click(Some(id), None, arg_str(a, "button", "left"), double(a));
                self.guarded(r, true)
            }
            "wait_for" => {
                let text = need_str(a, "text")?.to_string();
                let gone = arg_bool(a, "gone");
                let timeout = a.get("timeout_s").and_then(Value::as_f64).unwrap_or(10.0).clamp(0.0, 60.0);
                let t0 = std::time::Instant::now();
                loop {
                    let snap = self.desk()?.observe(400)?;
                    let present = fold(&snap.window_title).contains(&fold(&text)) || !find_nodes(&snap, &text, None).is_empty();
                    if present != gone {
                        let what = if gone { "gone" } else { "found" };
                        return Ok(vec![Content::Text(format!("{what} '{text}' after {:.1} s\n\n{}", t0.elapsed().as_secs_f64(), snap.render(Some(RENDER_LIMIT))))]);
                    }
                    if t0.elapsed().as_secs_f64() >= timeout {
                        let what = if gone { "still there" } else { "not found" };
                        return Ok(vec![Content::Text(format!("NOT DONE: '{text}' {what} after {timeout} s\n\n{}", snap.render(Some(RENDER_LIMIT))))]);
                    }
                    std::thread::sleep(self.poll);
                }
            }
            "app_actions" => {
                let f = arg_str(a, "filter", "").to_string();
                let acts = self.desk()?.app_actions(&f)?;
                let mut out = vec![format!("{} actions{}:", acts.len(), if f.is_empty() { String::new() } else { format!(" matching '{f}'") })];
                out.extend(acts.iter().take(80).map(|x| {
                    let mut l = format!("{}  '{}'", x.name, x.text);
                    if !x.enabled { l += " (disabled)"; }
                    if let Some(c) = x.checked { l += if c { " [on]" } else { " [off]" }; }
                    l
                }));
                if acts.len() > 80 {
                    out.push(format!("… {} more, pass a filter", acts.len() - 80));
                }
                Ok(vec![Content::Text(out.join("\n"))])
            }
            "app_action" => {
                let n = need_str(a, "name")?.to_string();
                let r = self.desk()?.app_action(&n);
                std::thread::sleep(self.poll.min(std::time::Duration::from_millis(300)));
                self.guarded(r, true)
            }
            "guide" => Ok(vec![Content::Text(guide(arg_str(a, "app", "general")))]),
            other => Err(Error::Invalid(format!("unknown tool {other:?}"))),
        }
    }
}

/// Handle one JSON-RPC message; `None` for notifications.
pub fn handle<P: Platform>(tools: &mut Tools<P>, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let id = id?; // notifications (initialized, cancelled …) get no reply
    let result = match method {
        "initialize" => {
            let version = msg.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or("2025-06-18");
            json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}, "prompts": {"listChanged": false}},
                "serverInfo": {"name": "waydive", "version": env!("CARGO_PKG_VERSION")},
                "instructions": instructions(),
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tool_list()}),
        "prompts/list" => json!({"prompts": [{"name": "do", "description": (if WINDOWS { "Do a task on the Windows desktop from one sentence, e.g. 'otevři v Průzkumníku Stažené soubory a najdi poslední PDF'" } else { "Do a task on the KDE desktop from one sentence, e.g. 'otevři v Dolphinu Stažené a najdi poslední PDF'" }),
            "arguments": [{"name": "task", "description": "what to do, in any language", "required": true}]}]}),
        "prompts/get" => {
            let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            if name != "do" {
                return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32602, "message": format!("unknown prompt: {name}")}}));
            }
            let task = msg.pointer("/params/arguments/task").and_then(Value::as_str).unwrap_or("");
            json!({"description": "desktop task", "messages": [{"role": "user", "content": {"type": "text", "text": do_prompt(task)}}]})
        }
        "tools/call" => {
            let name = msg.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
            let args = msg.pointer("/params/arguments").cloned().unwrap_or(json!({}));
            match tools.call(name, &args) {
                Ok(c) => json!({"content": c.iter().map(Content::to_json).collect::<Vec<_>>(), "isError": false}),
                Err(e) => json!({"content": [{"type": "text", "text": e.to_string()}], "isError": true}),
            }
        }
        _ => {
            return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("method not found: {method}")}}));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// Serve until stdin closes.
pub fn serve<P: Platform>(tools: &mut Tools<P>, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => handle(tools, &msg),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}})),
        };
        if let Some(r) = reply {
            writeln!(output, "{r}")?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use waydive_core::audit::MemoryAudit;
    use waydive_core::testing::{node, Answer, Fake};

    fn tools(fake: Fake, allow: bool, made: Arc<Mutex<u32>>) -> Tools<Fake> {
        Tools::new(Box::new(move || {
            *made.lock().unwrap() += 1;
            Ok(Controller::new(fake.clone(), Box::new(Answer(allow, Arc::new(Mutex::new(0)))), Box::new(MemoryAudit::default()), false))
        }))
    }

    fn fake() -> Fake {
        let mut pw = node(2, "password text", "Heslo", (100.0, 50.0, 200.0, 30.0), &[]);
        pw.editable = true;
        Fake::new("dolphin", vec![node(1, "push button", "Create Folder", (10.0, 10.0, 80.0, 30.0), &[]), pw])
    }

    fn run(t: &mut Tools<Fake>, lines: &[Value]) -> Vec<Value> {
        let input = lines.iter().map(|l| l.to_string()).collect::<Vec<_>>().join("\n");
        let mut out = Vec::new();
        serve(t, input.as_bytes(), &mut out).unwrap();
        String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn handshake_and_list_do_not_touch_the_desktop() {
        let made = Arc::new(Mutex::new(0));
        let f = fake();
        let mut t = tools(f.clone(), true, made.clone());
        let r = run(&mut t, &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            json!({"jsonrpc": "2.0", "id": 3, "method": "ping"}),
            json!({"jsonrpc": "2.0", "id": 4, "method": "resources/list"}),
        ]);
        assert_eq!(r.len(), 4, "no reply to the notification");
        assert_eq!(r[0]["result"]["serverInfo"]["name"], "waydive");
        assert_eq!(r[0]["result"]["protocolVersion"], "2025-06-18");
        let names: Vec<&str> = r[1]["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["observe", "screenshot", "click_in_screenshot", "click", "type_text", "press_key", "scroll", "launch_app", "open_path", "focus_window",
                           "list_apps", "find", "click_text", "wait_for", "app_actions", "app_action", "guide"]);
        assert!(r[0]["result"]["capabilities"]["prompts"].is_object());
        assert!(r[0]["result"]["instructions"].as_str().unwrap().contains("list_apps"));
        assert_eq!(r[3]["error"]["code"], -32601);
        assert_eq!(*made.lock().unwrap(), 0, "controller not created before the first tool call");
        assert!(f.calls().is_empty());
    }

    #[test]
    fn tool_calls() {
        let made = Arc::new(Mutex::new(0));
        let f = fake();
        let mut t = tools(f.clone(), false, made.clone());
        let call = |id: i64, name: &str, args: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}});
        let r = run(&mut t, &[
            call(1, "observe", json!({})),
            call(2, "click", json!({"element": 1})),
            call(3, "type_text", json!({"text": "secret", "element": 2})),
            call(4, "press_key", json!({"combo": "ctrl+nope"})),
            call(5, "screenshot", json!({})),
            call(6, "click_in_screenshot", json!({"x": 10, "y": 10})),
            call(7, "nonsense", json!({})),
        ]);
        let text = |i: usize| r[i]["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
        assert!(text(0).starts_with("window: 'Documents — Dolphin' app: dolphin\n"), "{}", text(0));
        assert!(text(1).starts_with("click on push button 'Create Folder'") || text(1).contains("via AT-SPI action Press"), "{}", text(1));
        assert!(text(1).contains("\n\nwindow:"), "tree appended after an action");
        assert!(text(2).starts_with("NOT DONE: denied by user (password field)"), "{}", text(2));
        assert_eq!(r[2]["result"]["isError"], false);
        assert_eq!(r[3]["result"]["isError"], true);
        assert_eq!(r[4]["result"]["content"][0]["type"], "image");
        assert_eq!(r[4]["result"]["content"][0]["data"], base64(&[0x89, b'P', b'N', b'G']));
        assert!(text(5).starts_with("left click at (20,20)"), "{}", text(5));
        assert_eq!(r[6]["result"]["isError"], true);
        assert_eq!(*made.lock().unwrap(), 1, "controller created once");
        assert!(!f.calls().iter().any(|c| c.contains("secret")), "denied text never typed");
    }

    #[test]
    fn windows_guides_and_instructions() {
        assert!(guide_win("Průzkumník").starts_with("File Explorer") && guide_win("Průzkumník").contains("General:"));
        assert!(guide_win("poznámkový blok").starts_with("Notepad"));
        assert!(guide_win("Nastavení").starts_with("Settings"));
        assert!(guide_win("PowerShell").starts_with("Terminals"));
        assert!(guide_win("minecraft").starts_with("No recipe for 'minecraft'. Available: general, explorer"));
        assert!(INSTRUCTIONS_WIN.contains("UI\nAutomation") && !INSTRUCTIONS_WIN.contains("Dolphin"));
        for name in ["list_apps", "open_path", "launch_app", "wait_for", "click_text", "guide"] {
            assert!(INSTRUCTIONS_WIN.contains(name) && INSTRUCTIONS_KDE.contains(name), "{name}");
        }
        assert_eq!(instructions(), INSTRUCTIONS_KDE, "tests run on Linux");
    }

    #[test]
    fn just_say_it_tools() {
        let made = Arc::new(Mutex::new(0));
        let mut f = fake();
        f.nodes.push(node(3, "push button", "Create Folder", (300.0, 10.0, 80.0, 30.0), &["disabled"]));
        f.nodes.push(node(4, "list item", "Zpráva.pdf", (10.0, 100.0, 200.0, 20.0), &[]));
        f.nodes.push(node(5, "list item", "zprava.pdf", (10.0, 120.0, 200.0, 20.0), &[]));
        let mut t = tools(f.clone(), true, made);
        let dir = std::env::temp_dir().join("waydive-mcp-test-Stažené");
        std::fs::create_dir_all(&dir).unwrap();
        t.env = Env { home: "/home/u".into(), folders: vec![("DOWNLOAD".into(), dir.to_string_lossy().into())],
            apps: Box::new(|| vec![
                App { id: "org.kde.dolphin".into(), name: "Dolphin".into(), generic: "Správce souborů".into(), ..Default::default() },
                App { id: "org.kde.kcalc".into(), name: "KCalc".into(), local_name: "Kalkulačka".into(), ..Default::default() },
            ]) };
        t.poll = std::time::Duration::ZERO;
        let call = |id: i64, name: &str, args: Value| json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": args}});
        let r = run(&mut t, &[
            call(1, "list_apps", json!({"query": "spravce"})),
            call(2, "find", json!({"text": "zprava"})),
            call(3, "click_text", json!({"text": "create folder"})),
            call(4, "click_text", json!({"text": "zprava.pdf"})),
            call(5, "wait_for", json!({"text": "Dolphin"})),
            call(6, "wait_for", json!({"text": "nikde", "timeout_s": 0})),
            call(7, "open_path", json!({"path": "Stažené"})),
            call(8, "guide", json!({"app": "Dolphinu"})),
            call(9, "guide", json!({"app": "minecraft"})),
            call(13, "app_actions", json!({"filter": "hidden"})),
            call(14, "app_action", json!({"name": "create_dir"})),
            json!({"jsonrpc": "2.0", "id": 10, "method": "prompts/list"}),
            json!({"jsonrpc": "2.0", "id": 11, "method": "prompts/get", "params": {"name": "do", "arguments": {"task": "otevři Stažené"}}}),
            json!({"jsonrpc": "2.0", "id": 12, "method": "prompts/get", "params": {"name": "nope"}}),
        ]);
        let text = |i: usize| r[i]["result"]["content"][0]["text"].as_str().unwrap_or("").to_string();
        assert!(text(0).contains("- dolphin 'Documents — Dolphin' (active)") || text(0).contains("(none matching)"), "{}", text(0));
        assert!(text(0).contains("org.kde.dolphin  (Dolphin, Správce souborů)") && !text(0).contains("kcalc"), "{}", text(0));
        assert!(text(0).contains("user folders: download="), "{}", text(0));
        assert!(text(1).contains("[4] list item 'Zpráva.pdf'") && text(1).contains("[5] list item"), "{}", text(1));
        assert!(text(2).contains("Create Folder") && text(2).contains("\n\nwindow:"), "enabled button clicked, tree after: {}", text(2));
        assert!(text(3).starts_with("NOT DONE: 2 elements match"), "{}", text(3));
        assert!(text(4).starts_with("found 'Dolphin'"), "{}", text(4));
        assert!(text(5).starts_with("NOT DONE: 'nikde' not found"), "{}", text(5));
        assert!(!text(6).starts_with("NOT DONE") && r[6]["result"]["isError"] == false, "{}", r[6]);
        assert!(text(7).starts_with("Dolphin (file manager") && text(7).contains("General:"), "{}", text(7));
        assert!(text(8).starts_with("No recipe for 'minecraft'"), "{}", text(8));
        assert!(guide("ikony v liště").starts_with("Apps in the system tray"));
        assert!(text(9).contains("show_hidden_files  'Show Hidden Files' [off]") && text(9).starts_with("1 actions"), "{}", text(9));
        assert!(text(10).starts_with("run menu action 'create_dir'"), "{}", text(10));
        let r: Vec<Value> = r.into_iter().enumerate().filter(|(i, _)| *i != 9 && *i != 10).map(|(_, v)| v).collect();
        assert_eq!(r[9]["result"]["prompts"][0]["name"], "do");
        assert!(r[10]["result"]["messages"][0]["content"]["text"].as_str().unwrap().contains("otevři Stažené"));
        assert_eq!(r[11]["error"]["code"], -32602);
        let calls = f.calls();
        assert!(calls.contains(&"action 1".to_string()), "{calls:?}");
        assert!(calls.iter().any(|c| c.starts_with("open ") && c.contains("waydive-mcp-test-Stažené")), "{calls:?}");
        assert!(!calls.iter().any(|c| c.contains("action 3") || c.contains("action 4") || c.contains("action 5")), "{calls:?}");
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn base64_matches_reference() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0x00]), "//4A");
    }
}
