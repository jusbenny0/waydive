//! Model replies -> actions. JSON schema used by tree/vision prompts, and the
//! UI-TARS call syntax. Same behaviour as `deciders/base.py` and `local_vlm.py`.

use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Action {
    /// click | double_click | right_click | type | key | scroll | launch | wait | done | fail
    pub kind: String,
    pub element: Option<u32>,
    pub point: Option<(f64, f64)>,
    pub text: String,
    pub combo: String,
    pub amount: i32,
    pub submit: bool,
    pub reason: String,
}

impl Action {
    fn fail(reason: &str) -> Self {
        Self { kind: "fail".into(), reason: reason.into(), ..Default::default() }
    }
    fn of(kind: &str) -> Self {
        Self { kind: kind.into(), ..Default::default() }
    }
}

fn as_f64(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}

fn as_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Parse the first JSON object in a model reply.
pub fn parse_json_action(text: &str) -> Action {
    let (Some(start), Some(end)) = (text.find('{'), text.rfind('}')) else {
        return Action::fail("no JSON in reply");
    };
    if end < start {
        return Action::fail("no JSON in reply");
    }
    let blob = &text[start..=end];
    // Models sometimes add trailing text: shrink to the longest valid object.
    let d: Option<serde_json::Map<String, Value>> = blob
        .match_indices('}')
        .map(|(i, _)| &blob[..=i])
        .rev()
        .find_map(|s| serde_json::from_str::<Value>(s).ok())
        .and_then(|v| v.as_object().cloned());
    let Some(d) = d else {
        return Action::fail("invalid JSON in reply");
    };
    let kind = as_string(d.get("action")).to_lowercase();
    let point = match (d.get("point"), d.get("x"), d.get("y")) {
        (Some(Value::Array(p)), _, _) if p.len() == 2 => as_f64(&p[0]).zip(as_f64(&p[1])),
        (_, Some(x), Some(y)) => as_f64(x).zip(as_f64(y)),
        _ => None,
    };
    let element = d.get("element").and_then(|e| match e {
        Value::Number(n) => n.as_u64().map(|v| v as u32),
        Value::String(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit()) => s.parse().ok(),
        _ => None,
    });
    let text_field = d.get("text").or_else(|| d.get("app"));
    let combo = d.get("combo").or_else(|| d.get("key"));
    Action {
        kind: if kind.is_empty() { "fail".into() } else { kind },
        element,
        point,
        text: as_string(text_field),
        combo: as_string(combo),
        amount: d.get("amount").and_then(as_f64).unwrap_or(0.0) as i32,
        submit: d.get("submit").and_then(Value::as_bool).unwrap_or(false),
        reason: as_string(d.get("reason")),
    }
}

static UT_ACTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)Action:\s*(.+)").unwrap());
static UT_CALL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)^(\w+)\((.*)\)").unwrap());
static UT_BOX: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"start_box=['"]([^'"]*)['"]"#).unwrap());
static NUM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"-?\d+(?:\.\d+)?").unwrap());
static UT_CONTENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"content='((?:[^'\\]|\\.)*)'").unwrap());
static UT_KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"key='([^']*)'").unwrap());
static UT_DIR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"direction='(\w+)'").unwrap());

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(o) => out.push(o),
            None => out.push('\\'),
        }
    }
    out
}

/// Parse `Action: click(start_box='(x,y)')` style replies (pixels).
pub fn parse_ui_tars(text: &str) -> Action {
    let body = UT_ACTION.captures(text).map(|c| c[1].trim().to_string()).unwrap_or_else(|| text.trim().to_string());
    let Some(call) = UT_CALL.captures(&body) else {
        return Action::fail("unparseable UI-TARS reply");
    };
    let (name, args) = (call[1].to_string(), call[2].to_string());
    let nums: Vec<f64> = UT_BOX
        .captures(&args)
        .map(|b| NUM.find_iter(&b[1]).filter_map(|m| m.as_str().parse().ok()).collect())
        .unwrap_or_default();
    let point = match nums.len() {
        0 | 1 => None,
        2 | 3 => Some((nums[0], nums[1])),
        _ => Some(((nums[0] + nums[2]) / 2.0, (nums[1] + nums[3]) / 2.0)),
    };
    let content = UT_CONTENT.captures(&args).map(|c| c[1].to_string());
    let with_point = |k: &str| Action { point, ..Action::of(k) };
    match name.as_str() {
        "click" | "left_single" => with_point("click"),
        "left_double" => with_point("double_click"),
        "right_single" => with_point("right_click"),
        "type" => {
            let s = content.map(|c| unescape(&c)).unwrap_or_default();
            Action { submit: s.ends_with('\n'), text: s.trim_end_matches('\n').to_string(), ..Action::of("type") }
        }
        "hotkey" => {
            let k = UT_KEY.captures(&args).map(|c| c[1].to_string()).unwrap_or_default();
            Action { combo: k.replace(' ', "+"), ..Action::of("key") }
        }
        "scroll" => {
            let dir = UT_DIR.captures(&args).map(|c| c[1].to_string()).unwrap_or_else(|| "down".into());
            Action { amount: if dir == "up" { -3 } else { 3 }, ..with_point("scroll") }
        }
        "finished" => Action { reason: content.unwrap_or_default(), ..Action::of("done") },
        "wait" => Action::of("wait"),
        other => Action::fail(&format!("unsupported UI-TARS action {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_variants() {
        let a = parse_json_action("Sure!\n{\"action\":\"click\",\"element\":12}");
        assert_eq!((a.kind.as_str(), a.element), ("click", Some(12)));
        let a = parse_json_action("```json\n{\"action\":\"type\",\"element\":\"5\",\"text\":\"ahoj\",\"submit\":true}\n```");
        assert_eq!((a.kind.as_str(), a.element, a.text.as_str(), a.submit), ("type", Some(5), "ahoj", true));
        assert_eq!(parse_json_action("{\"action\":\"click\",\"point\":[512, 88]}").point, Some((512.0, 88.0)));
        assert_eq!(parse_json_action("no idea").kind, "fail");
        // trailing junk after the object
        let a = parse_json_action("{\"action\":\"key\",\"combo\":\"ctrl+l\"} and then } more");
        assert_eq!((a.kind.as_str(), a.combo.as_str()), ("key", "ctrl+l"));
    }

    #[test]
    fn ui_tars() {
        let a = parse_ui_tars("Thought: open it\nAction: click(start_box='<|box_start|>(197,525)<|box_end|>')");
        assert_eq!((a.kind.as_str(), a.point), ("click", Some((197.0, 525.0))));
        let a = parse_ui_tars("Action: left_double(start_box='(10,20,30,40)')");
        assert_eq!((a.kind.as_str(), a.point), ("double_click", Some((20.0, 30.0))));
        let a = parse_ui_tars("Action: type(content='ahoj\\n')");
        assert_eq!((a.kind.as_str(), a.text.as_str(), a.submit), ("type", "ahoj", true));
        let a = parse_ui_tars("Action: hotkey(key='ctrl l')");
        assert_eq!((a.kind.as_str(), a.combo.as_str()), ("key", "ctrl+l"));
        assert_eq!(parse_ui_tars("Action: finished(content='ok')").kind, "done");
        assert_eq!(parse_ui_tars("Action: drag(start_box='(1,2)')").kind, "fail");
    }
}
