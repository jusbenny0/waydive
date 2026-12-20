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

pub const INSTRUCTIONS: &str = "\
Controls the user's KDE Plasma (Wayland) desktop.
Last resort, not the default path: use it only when the job cannot be done
through a CLI, an API, files or a browser tool, and the user asked for it or
it clearly pays off. It moves the real mouse and keyboard.
Prefer `observe` (accessibility tree) over `screenshot`: it is faster and gives
element ids. Act by element id; use x/y only for things missing from the tree.
Some actions (terminals, password fields, payments) pop up a confirmation for
the human; if it is denied, do not retry the same action - ask the user.
";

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
        {"name": "launch_app", "description": "Start an application by .desktop id, e.g. 'org.kde.dolphin', 'systemsettings'.",
         "inputSchema": schema(json!({"desktop_id": {"type": "string"}}), &["desktop_id"])},
        {"name": "open_path", "description": "Open a folder or document in its default application (no executables).",
         "inputSchema": schema(json!({"path": {"type": "string"}}), &["path"])},
        {"name": "focus_window", "description": "Bring a window to front by class ('dolphin') or title regex (by='name').",
         "inputSchema": schema(json!({"pattern": {"type": "string"}, "by": {"type": "string", "default": "class"}}), &["pattern"])},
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
        Self { make, desk: None }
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
                let p = need_str(a, "path")?.to_string();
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
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "waydive", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tool_list()}),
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
        assert_eq!(names, ["observe", "screenshot", "click_in_screenshot", "click", "type_text", "press_key", "scroll", "launch_app", "open_path", "focus_window"]);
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
    fn base64_matches_reference() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0x00]), "//4A");
    }
}
