//! Local model decider over an OpenAI-compatible endpoint (Ollama,
//! llama.cpp `llama-server`, vLLM). Port of `deciders/local_vlm.py`.
//!
//! Only plain-HTTP loopback endpoints are accepted: the point of a local
//! model is that the screen never leaves the machine. That also keeps the
//! HTTP client tiny (no TLS), see [`post_json`].

use crate::mcp::base64;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};
use waydive_core::action::{parse_json_action, parse_ui_tars, Action};
use waydive_core::controller::Capture;
use waydive_core::geometry::{norm1000_to_pixels, smart_resize_default};
use waydive_core::tree::Snapshot;

pub const ACTION_SCHEMA_TEXT: &str = r#"Reply with ONE JSON object and nothing else, one of:
{"action":"click","element":12}
{"action":"double_click","element":12}
{"action":"type","element":5,"text":"hello","submit":false}
{"action":"key","combo":"ctrl+l"}
{"action":"scroll","element":3,"amount":3}
{"action":"launch","app":"org.kde.dolphin"}
{"action":"done","reason":"..."}
{"action":"fail","reason":"..."}"#;

const SYSTEM_TREE_HEAD: &str = "You operate a KDE Plasma desktop for the user.
You get the task, the recent history and a numbered list of visible elements of the
active window: [id] role 'name' {state} actions @(x,y).
Pick exactly one next action. Use element ids from the list.
Hints: in Dolphin a single click only selects; open a folder or file with
double_click. Only the active window is listed: to get to another app's
window, use launch with its id (it brings a running app to the front).
If the history says an action changed nothing, do not repeat it.
";

const SYSTEM_VISION_HEAD: &str = "You operate a KDE Plasma desktop for the user.
You get the task, the recent history and a screenshot of the active window.
Pick exactly one next action. For click/double_click/scroll give \"point\":[x,y]
on a 0-1000 grid relative to the screenshot (0,0 top-left, 1000,1000 bottom-right)
instead of \"element\". For type, click the field first in an earlier step or give \"point\".
";

/// UI-TARS-1.5 computer-use prompt (abridged from the official template).
pub const SYSTEM_UI_TARS: &str = r#"You are a GUI agent. You are given a task and your action history, with screenshots. You need to perform the next action to complete the task.

## Output Format
```
Thought: ...
Action: ...
```

## Action Space
click(start_box='<|box_start|>(x1,y1)<|box_end|>')
left_double(start_box='<|box_start|>(x1,y1)<|box_end|>')
right_single(start_box='<|box_start|>(x1,y1)<|box_end|>')
hotkey(key='')
type(content='') #If you want to submit your input, use "\n" at the end of `content`.
scroll(start_box='<|box_start|>(x1,y1)<|box_end|>', direction='down or up or right or left')
wait()
finished(content='xxx')

## Note
- Use English in `Thought` part.
- Write a small plan and finally summarize your next action (with its target element) in one sentence in `Thought` part.
"#;

pub fn system_tree() -> String {
    format!("{SYSTEM_TREE_HEAD}{ACTION_SCHEMA_TEXT}")
}

pub fn system_vision_qwen() -> String {
    let schema = ACTION_SCHEMA_TEXT
        .replace(r#""element":12"#, r#""point":[500,120]"#)
        .replace(r#""element":5,"#, r#""point":[400,60],"#)
        .replace(r#""element":3,"#, r#""point":[500,500],"#);
    format!("{SYSTEM_VISION_HEAD}{schema}")
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Profile {
    /// Qwen-VL style: points on a 0..1000 grid of the image.
    QwenVl,
    /// UI-TARS-1.5: pixels of the image after the reference smart_resize.
    UiTars,
}

impl Profile {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "qwen-vl" => Ok(Self::QwenVl),
            "ui-tars" => Ok(Self::UiTars),
            _ => Err(format!("unknown profile {s:?} (qwen-vl | ui-tars)")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    Tree,
    Vision,
}

impl Mode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "tree" => Ok(Self::Tree),
            "vision" => Ok(Self::Vision),
            _ => Err(format!("unknown mode {s:?} (tree | vision)")),
        }
    }
}

pub struct Observation {
    pub task: String,
    pub snapshot: Option<Snapshot>,
    pub capture: Option<Capture>,
}

pub struct Decision {
    pub action: Action,
    pub seconds: f64,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
}

pub trait Decider {
    fn name(&self) -> String;
    fn decide(&mut self, obs: &Observation, history: &[String]) -> Result<Decision, String>;
    /// Size the screenshot is sent at, if the model needs a specific one.
    fn image_target(&self, _raw: (u32, u32)) -> Option<(u32, u32)> {
        None
    }
}

/// `http://host:port/path` with a loopback host.
#[derive(Debug, Clone, PartialEq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl Endpoint {
    pub fn parse(url: &str) -> Result<Self, String> {
        let rest = url.strip_prefix("http://").ok_or_else(|| format!("refusing endpoint {url:?}: only http:// on this machine"))?;
        let (hostport, path) = rest.split_once('/').map_or((rest, ""), |(h, p)| (h, p));
        let (host, port) = if let Some(h) = hostport.strip_prefix('[') {
            let (h, p) = h.split_once(']').ok_or("bad IPv6 host")?;
            (h.to_string(), p.strip_prefix(':').unwrap_or("80"))
        } else {
            let (h, p) = hostport.rsplit_once(':').unwrap_or((hostport, "80"));
            (h.to_string(), p)
        };
        if !["127.0.0.1", "localhost", "::1"].contains(&host.as_str()) {
            return Err(format!("refusing non-local endpoint {url:?}"));
        }
        let port = port.parse().map_err(|_| format!("bad port in {url:?}"))?;
        Ok(Self { host, port, path: format!("/{}", path.trim_end_matches('/')) })
    }
}

/// Minimal HTTP/1.1 POST with a JSON body; handles Content-Length and chunked replies.
pub fn post_json(ep: &Endpoint, path: &str, body: &Value, timeout: Duration) -> Result<Value, String> {
    request(ep, "POST", path, Some(body), timeout)
}

/// GET returning JSON (e.g. `/models`).
pub fn get_json(ep: &Endpoint, path: &str, timeout: Duration) -> Result<Value, String> {
    request(ep, "GET", path, None, timeout)
}

fn request(ep: &Endpoint, method: &str, path: &str, body: Option<&Value>, timeout: Duration) -> Result<Value, String> {
    let host = if ep.host.contains(':') { format!("[{}]", ep.host) } else { ep.host.clone() };
    let mut s = TcpStream::connect((ep.host.as_str(), ep.port)).map_err(|e| format!("cannot reach {host}:{}: {e}", ep.port))?;
    s.set_read_timeout(Some(timeout)).ok();
    s.set_write_timeout(Some(timeout)).ok();
    let data = body.map(Value::to_string).unwrap_or_default();
    let full = format!("{}{}", ep.path.trim_end_matches('/'), path);
    write!(s, "{method} {full} HTTP/1.1\r\nHost: {host}:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", ep.port, data.len())
        .and_then(|_| s.write_all(data.as_bytes()))
        .map_err(|e| e.to_string())?;
    let mut r = BufReader::new(s);
    let mut status = String::new();
    r.read_line(&mut status).map_err(|e| e.to_string())?;
    let code: u16 = status.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or_else(|| format!("bad HTTP status line {status:?}"))?;
    let (mut len, mut chunked) = (None, false);
    loop {
        let mut line = String::new();
        r.read_line(&mut line).map_err(|e| e.to_string())?;
        let l = line.trim_end();
        if l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            match k.trim().to_ascii_lowercase().as_str() {
                "content-length" => len = v.trim().parse::<usize>().ok(),
                "transfer-encoding" => chunked = v.to_ascii_lowercase().contains("chunked"),
                _ => {}
            }
        }
    }
    let mut buf = Vec::new();
    if chunked {
        loop {
            let mut size = String::new();
            r.read_line(&mut size).map_err(|e| e.to_string())?;
            let n = usize::from_str_radix(size.trim().split(';').next().unwrap_or("0"), 16).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            let mut chunk = vec![0; n + 2];
            r.read_exact(&mut chunk).map_err(|e| e.to_string())?;
            buf.extend_from_slice(&chunk[..n]);
        }
    } else if let Some(n) = len {
        buf.resize(n, 0);
        r.read_exact(&mut buf).map_err(|e| e.to_string())?;
    } else {
        r.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    }
    let text = String::from_utf8_lossy(&buf);
    if !(200..300).contains(&code) {
        return Err(format!("HTTP {code}: {}", text.chars().take(300).collect::<String>()));
    }
    serde_json::from_str(&text).map_err(|e| format!("bad JSON from model server: {e}"))
}

pub struct LocalVlm {
    pub model: String,
    pub endpoint: Endpoint,
    pub profile: Profile,
    pub mode: Mode,
    pub temperature: f64,
    pub max_tokens: u32,
    pub timeout: Duration,
}

fn data_url(png: &[u8]) -> String {
    format!("data:image/png;base64,{}", base64(png))
}

impl LocalVlm {
    pub fn new(model: &str, base_url: &str, profile: Profile, mode: Mode) -> Result<Self, String> {
        Ok(Self { model: model.into(), endpoint: Endpoint::parse(base_url)?, profile, mode, temperature: 0.0, max_tokens: 256, timeout: Duration::from_secs(120) })
    }

    pub fn messages(&self, obs: &Observation, history: &[String]) -> Result<Value, String> {
        let recent = &history[history.len().saturating_sub(8)..];
        let hist = if recent.is_empty() { "(none)".to_string() } else { recent.iter().map(|h| format!("- {h}")).collect::<Vec<_>>().join("\n") };
        if self.mode == Mode::Tree {
            let snap = obs.snapshot.as_ref().ok_or("tree mode needs an observation")?;
            let user = format!("Task: {}\nHistory:\n{hist}\n\nElements:\n{}", obs.task, snap.render(Some(150)));
            return Ok(json!([{"role": "system", "content": system_tree()}, {"role": "user", "content": user}]));
        }
        let cap = obs.capture.as_ref().ok_or("vision mode needs a screenshot")?;
        let system = if self.profile == Profile::UiTars { SYSTEM_UI_TARS.to_string() } else { system_vision_qwen() };
        Ok(json!([{"role": "system", "content": system},
                  {"role": "user", "content": [{"type": "text", "text": format!("Task: {}\nHistory:\n{hist}", obs.task)},
                                               {"type": "image_url", "image_url": {"url": data_url(&cap.png)}}]}]))
    }

    pub fn to_image_pixels(&self, p: (f64, f64), size: (u32, u32)) -> (f64, f64) {
        match self.profile {
            Profile::QwenVl => norm1000_to_pixels(p.0, p.1, size.0 as f64, size.1 as f64),
            Profile::UiTars => p,
        }
    }

    fn post(&self, messages: Value) -> Result<(String, Value), String> {
        let body = json!({"model": self.model, "messages": messages, "temperature": self.temperature, "max_tokens": self.max_tokens});
        let resp = post_json(&self.endpoint, "/chat/completions", &body, self.timeout)?;
        let text = resp.pointer("/choices/0/message/content").and_then(Value::as_str).unwrap_or("").to_string();
        Ok((text, resp))
    }

    /// Grounding only: where is `instruction`? Image pixels of `cap`.
    pub fn ground(&self, cap: &Capture, instruction: &str) -> Result<(Option<(f64, f64)>, f64, String), String> {
        let prompt = if self.profile == Profile::UiTars {
            format!("{SYSTEM_UI_TARS}\n## User Instruction\nClick on: {instruction}")
        } else {
            format!("Find the UI element: {instruction}\nReply only with JSON {{\"point\":[x,y]}} on a 0-1000 grid relative to the image.")
        };
        let msgs = json!([{"role": "user", "content": [{"type": "text", "text": prompt}, {"type": "image_url", "image_url": {"url": data_url(&cap.png)}}]}]);
        let t = Instant::now();
        let (text, _) = self.post(msgs)?;
        let dt = t.elapsed().as_secs_f64();
        let a = if self.profile == Profile::UiTars { parse_ui_tars(&text) } else { parse_json_action(&text) };
        Ok((a.point.map(|p| self.to_image_pixels(p, cap.size)), dt, text))
    }
}

impl Decider for LocalVlm {
    fn name(&self) -> String {
        format!("local:{}:{}:{}", self.model, if self.profile == Profile::UiTars { "ui-tars" } else { "qwen-vl" }, if self.mode == Mode::Tree { "tree" } else { "vision" })
    }

    fn decide(&mut self, obs: &Observation, history: &[String]) -> Result<Decision, String> {
        let t = Instant::now();
        let (text, resp) = self.post(self.messages(obs, history)?)?;
        let dt = t.elapsed().as_secs_f64();
        let mut action = if self.profile == Profile::UiTars && self.mode == Mode::Vision { parse_ui_tars(&text) } else { parse_json_action(&text) };
        if let (Some(p), Some(cap)) = (action.point, &obs.capture) {
            action.point = Some(self.to_image_pixels(p, cap.size));
        }
        let usage = |k: &str| resp.pointer(&format!("/usage/{k}")).and_then(Value::as_u64);
        Ok(Decision { action, seconds: dt, input_tokens: usage("prompt_tokens"), output_tokens: usage("completion_tokens") })
    }

    fn image_target(&self, raw: (u32, u32)) -> Option<(u32, u32)> {
        (self.profile == Profile::UiTars).then(|| smart_resize_default(raw.0, raw.1)).flatten()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;

    /// One-shot local HTTP server answering with `reply`; returns the request body.
    pub fn fake_server(reply: Value, chunked: bool) -> (String, mpsc::Receiver<String>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/v1", l.local_addr().unwrap().port());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (s, _) = l.accept().unwrap();
            let mut r = BufReader::new(s.try_clone().unwrap());
            let (mut len, mut head) = (0, String::new());
            loop {
                let mut line = String::new();
                r.read_line(&mut line).unwrap();
                if line.to_ascii_lowercase().starts_with("content-length:") {
                    len = line[15..].trim().parse().unwrap();
                }
                head.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; len];
            r.read_exact(&mut body).unwrap();
            tx.send(format!("{head}{}", String::from_utf8(body).unwrap())).unwrap();
            let data = reply.to_string();
            let mut s = s;
            if chunked {
                let (a, b) = data.split_at(data.len() / 2);
                write!(s, "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{a}\r\n{:x}\r\n{b}\r\n0\r\n\r\n", a.len(), b.len()).unwrap();
            } else {
                write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{data}", data.len()).unwrap();
            }
        });
        (url, rx)
    }

    pub fn reply(content: &str) -> Value {
        json!({"choices": [{"message": {"content": content}}], "usage": {"prompt_tokens": 321, "completion_tokens": 9}})
    }

    #[test]
    fn only_local_http() {
        assert_eq!(Endpoint::parse("http://127.0.0.1:11434/v1").unwrap(), Endpoint { host: "127.0.0.1".into(), port: 11434, path: "/v1".into() });
        assert_eq!(Endpoint::parse("http://localhost:8080/").unwrap().path, "/");
        assert_eq!(Endpoint::parse("http://[::1]:9000/v1").unwrap().host, "::1");
        assert!(Endpoint::parse("http://192.168.1.5:11434/v1").is_err());
        assert!(Endpoint::parse("https://localhost:11434/v1").is_err());
        assert!(Endpoint::parse("http://localhost.evil.com/v1").is_err());
        assert!(Endpoint::parse("http://api.openai.com/v1").is_err());
    }

    #[test]
    fn tree_decision_over_http() {
        let (url, rx) = fake_server(reply("Sure: {\"action\":\"click\",\"element\":12}"), false);
        let mut m = LocalVlm::new("qwen3-vl:4b-instruct-q4_K_M", &url, Profile::QwenVl, Mode::Tree).unwrap();
        let snap = Snapshot { window_title: "Dolphin".into(), app: "dolphin".into(), ..Default::default() };
        let obs = Observation { task: "open Downloads".into(), snapshot: Some(snap), capture: None };
        let d = m.decide(&obs, &["key ctrl+l -> press ctrl+l".into()]).unwrap();
        assert_eq!((d.action.kind.as_str(), d.action.element), ("click", Some(12)));
        assert_eq!((d.input_tokens, d.output_tokens), (Some(321), Some(9)));
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"), "{req}");
        let body: Value = serde_json::from_str(&req[req.find("\r\n\r\n").unwrap() + 4..]).unwrap();
        assert_eq!(body["model"], "qwen3-vl:4b-instruct-q4_K_M");
        assert_eq!(body["temperature"], 0.0);
        let user = body["messages"][1]["content"].as_str().unwrap();
        assert!(user.starts_with("Task: open Downloads\nHistory:\n- key ctrl+l") && user.contains("Elements:\nwindow: 'Dolphin'"));
    }

    #[test]
    fn vision_points_are_converted() {
        let cap = Capture { png: vec![1, 2, 3], size: (800, 600), raw_size: (1000, 750), area: waydive_core::geometry::Rect::new(0.0, 0.0, 800.0, 600.0) };
        let (url, _rx) = fake_server(reply("{\"action\":\"click\",\"point\":[500,250]}"), true);
        let mut q = LocalVlm::new("m", &url, Profile::QwenVl, Mode::Vision).unwrap();
        let obs = Observation { task: "t".into(), snapshot: None, capture: Some(cap.clone()) };
        assert_eq!(q.decide(&obs, &[]).unwrap().action.point, Some((400.0, 150.0)));
        let (url, rx) = fake_server(reply("Thought: x\nAction: left_double(start_box='(120,340)')"), false);
        let mut u = LocalVlm::new("m", &url, Profile::UiTars, Mode::Vision).unwrap();
        let a = u.decide(&obs, &[]).unwrap().action;
        assert_eq!((a.kind.as_str(), a.point), ("double_click", Some((120.0, 340.0))));
        let req = rx.recv().unwrap();
        assert!(req.contains("data:image/png;base64,AQID") && req.contains("You are a GUI agent"));
        assert_eq!(u.image_target((2560, 1600)), smart_resize_default(2560, 1600));
        assert_eq!(q.image_target((2560, 1600)), None);
    }

    #[test]
    fn http_errors_are_reported() {
        let ep = Endpoint::parse("http://127.0.0.1:1/v1").unwrap();
        assert!(post_json(&ep, "/x", &json!({}), Duration::from_secs(1)).is_err());
    }

    #[test]
    fn prompts_match_python() {
        let v = system_vision_qwen();
        assert!(v.contains(r#"{"action":"click","point":[500,120]}"#));
        assert!(v.contains(r#"{"action":"type","point":[400,60],"text":"hello","submit":false}"#));
        assert!(system_tree().ends_with(r#"{"action":"fail","reason":"..."}"#));
    }
}
