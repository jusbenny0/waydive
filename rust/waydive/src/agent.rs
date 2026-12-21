//! Observe -> decide -> act loop for a standalone decider (local model).
//! Port of `agent.py`.

use crate::vlm::{Decider, Mode, Observation};
use std::time::{Duration, Instant};
use waydive_core::action::Action;
use waydive_core::controller::{Capture, Controller, Error, Platform};
use waydive_core::geometry::image_point_to_global;

#[derive(Debug, Clone)]
pub struct Step {
    pub index: u32,
    pub action: String,
    pub observe_s: f64,
    pub decide_s: f64,
    pub act_s: f64,
    pub detail: String,
}

#[derive(Debug, Clone, Default)]
pub struct RunResult {
    #[allow(dead_code)] // kept for callers that log results
    pub task: String,
    /// The decider said "done".
    pub finished: bool,
    pub steps: Vec<Step>,
    pub error: String,
}

/// Python `str(float)` for the values that occur here (12.5, 40.0).
fn pyf(x: f64) -> String {
    if x.fract() == 0.0 && x.abs() < 1e15 { format!("{x:.1}") } else { format!("{x}") }
}

pub fn describe(a: &Action) -> String {
    match a.kind.as_str() {
        "click" | "double_click" | "right_click" => match (a.element, a.point) {
            (Some(e), _) => format!("{} [{e}]", a.kind),
            (None, Some((x, y))) => format!("{} ({}, {})", a.kind, pyf(x), pyf(y)),
            _ => format!("{} None", a.kind),
        },
        "type" => format!("type {} chars{}", a.text.chars().count(), if a.submit { " + Enter" } else { "" }),
        "key" => format!("key {}", a.combo),
        "launch" => format!("launch {}", a.text),
        k => format!("{k} {}", a.reason).trim().to_string(),
    }
}

/// Run one decided action. Image points are mapped through the capture.
pub fn execute<P: Platform>(desk: &Controller<P>, a: &Action, obs: &Observation) -> Result<String, Error> {
    let g = match (a.point, &obs.capture) {
        (Some((x, y)), Some(c)) => image_point_to_global(x, y, c.size, c.area),
        _ => None,
    };
    Ok(match a.kind.as_str() {
        "click" | "double_click" | "right_click" => {
            let button = if a.kind == "right_click" { "right" } else { "left" };
            desk.click(a.element, g, button, if a.kind == "double_click" { 2 } else { 1 })?.detail
        }
        "type" => {
            if a.element.is_none() {
                if let Some(p) = g {
                    desk.click(None, Some(p), "left", 1)?;
                }
            }
            desk.type_text(&a.text, a.element, a.submit, "auto")?.detail
        }
        "key" => desk.key(&a.combo)?.detail,
        "scroll" => desk.scroll(if a.amount == 0 { 3 } else { a.amount }, a.element, g)?.detail,
        "launch" => desk.launch(&a.text)?.detail,
        "wait" => {
            std::thread::sleep(Duration::from_secs(1));
            "waited 1 s".into()
        }
        k => return Err(Error::Invalid(format!("cannot execute {k:?}"))),
    })
}

/// Resize a full-size capture for the model: profile target size, else max side.
pub fn fit_capture(cap: Capture, target: Option<(u32, u32)>, max_side: u32) -> Result<Capture, String> {
    let (png, size, _) = waydive_desktop::screenshot::resize_png(&cap.png, target, if target.is_some() { None } else { Some(max_side) })?;
    Ok(Capture { png, size, ..cap })
}

pub fn run_task<P: Platform>(desk: &Controller<P>, decider: &mut dyn Decider, task: &str, mode: Mode, max_steps: u32, settle: Duration) -> RunResult {
    let mut res = RunResult { task: task.into(), ..Default::default() };
    let mut history: Vec<String> = Vec::new();
    let mut prev_raw: Option<String> = None;
    for i in 1..=max_steps {
        let t = Instant::now();
        let obs = match mode {
            Mode::Tree => desk.observe(400).map(|s| Observation { task: task.into(), snapshot: Some(s), capture: None }),
            Mode::Vision => desk.screenshot(None).and_then(|c| {
                let target = decider.image_target(c.raw_size);
                fit_capture(c, target, 1280).map_err(Error::Platform)
            }).map(|c| Observation { task: task.into(), snapshot: None, capture: Some(c) }),
        };
        let obs = match obs {
            Ok(o) => o,
            Err(e) => {
                res.error = format!("observe failed: {e}");
                return res;
            }
        };
        let observe_s = t.elapsed().as_secs_f64();
        let dec = match decider.decide(&obs, &history) {
            Ok(d) => d,
            Err(e) => {
                res.error = format!("model failed: {e}");
                return res;
            }
        };
        let a = &dec.action;
        if a.kind == "done" || a.kind == "fail" {
            res.steps.push(Step { index: i, action: a.kind.clone(), observe_s, decide_s: dec.seconds, act_s: 0.0, detail: a.reason.clone() });
            res.finished = a.kind == "done";
            if a.kind == "fail" {
                res.error = if a.reason.is_empty() { "decider gave up".into() } else { a.reason.clone() };
            }
            return res;
        }
        let t = Instant::now();
        let detail = match execute(desk, a, &obs) {
            Ok(d) => d,
            Err(Error::Denied(e)) => format!("denied: {e}"),
            Err(e) => format!("error: {e}"), // keep going; the model sees it in history
        };
        let act_s = t.elapsed().as_secs_f64();
        // Live 21. 12.: a 4B model clicked the same label 7 times. Say so.
        let repeated = prev_raw.as_deref() == Some(detail.as_str());
        prev_raw = Some(detail.clone());
        let detail = if repeated { format!("{detail} [same result as the previous step: if the screen did not change, do something else]") } else { detail };
        history.push(format!("{} -> {detail}", describe(a)));
        res.steps.push(Step { index: i, action: describe(a), observe_s, decide_s: dec.seconds, act_s, detail });
        std::thread::sleep(settle); // let the UI settle
    }
    res.error = "max steps reached".into();
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vlm::Decision;
    use std::sync::{Arc, Mutex};
    use waydive_core::audit::MemoryAudit;
    use waydive_core::testing::{node, Answer, Fake};

    /// Plays back fixed actions and records what it was shown.
    struct Script(Vec<Action>, Vec<String>);
    impl Decider for Script {
        fn name(&self) -> String {
            "script".into()
        }
        fn decide(&mut self, obs: &Observation, history: &[String]) -> Result<Decision, String> {
            self.1.push(format!("{} | {}", obs.snapshot.as_ref().map_or(0, |s| s.nodes.len()), history.join(" ; ")));
            Ok(Decision { action: self.0.remove(0), seconds: 0.01, input_tokens: None, output_tokens: None })
        }
    }

    fn act(kind: &str) -> Action {
        Action { kind: kind.into(), ..Default::default() }
    }

    #[test]
    fn loop_runs_until_done_and_keeps_history() {
        let fake = Fake::new("org.kde.dolphin", vec![node(1, "push button", "Create Folder", (10.0, 10.0, 80.0, 30.0), &[])]);
        let desk = Controller::new(fake.clone(), Box::new(Answer(false, Arc::new(Mutex::new(0)))), Box::new(MemoryAudit::default()), false);
        let mut s = Script(vec![
            Action { element: Some(1), ..act("click") },
            Action { combo: "ctrl+l".into(), ..act("key") },
            Action { element: Some(9), ..act("click") },
            Action { reason: "folder open".into(), ..act("done") },
        ], vec![]);
        let r = run_task(&desk, &mut s, "make a folder", Mode::Tree, 8, Duration::ZERO);
        assert!(r.finished, "{r:?}");
        assert_eq!(r.steps.len(), 4);
        assert_eq!(r.steps[0].action, "click [1]");
        assert!(r.steps[2].detail.starts_with("error: no element [9]"), "{}", r.steps[2].detail);
        assert_eq!(fake.calls(), ["action 1", "key ctrl+l"]);
        assert!(s.1[2].contains("key ctrl+l -> press ctrl+l"), "{:?}", s.1);
    }

    #[test]
    fn repeated_action_is_flagged() {
        let fake = Fake::new("org.kde.dolphin", vec![node(1, "label", "projekty (Folder)", (10.0, 10.0, 80.0, 30.0), &[])]);
        let desk = Controller::new(fake.clone(), Box::new(Answer(false, Arc::new(Mutex::new(0)))), Box::new(MemoryAudit::default()), false);
        let click = Action { element: Some(1), ..act("click") };
        let mut s = Script(vec![click.clone(), click.clone(), click.clone(), act("done")], vec![]);
        let r = run_task(&desk, &mut s, "open projekty", Mode::Tree, 5, Duration::ZERO);
        assert!(!r.steps[0].detail.contains("same result"));
        assert!(r.steps[1].detail.contains("same result as the previous step"), "{}", r.steps[1].detail);
        assert!(r.steps[2].detail.contains("same result as the previous step"), "third repeat: {}", r.steps[2].detail);
        assert!(s.1[2].contains("do something else"), "{:?}", s.1);
    }

    #[test]
    fn denial_is_reported_and_steps_run_out() {
        let fake = Fake::new("org.kde.konsole", vec![]);
        let desk = Controller::new(fake.clone(), Box::new(Answer(false, Arc::new(Mutex::new(0)))), Box::new(MemoryAudit::default()), false);
        let mut s = Script(vec![Action { text: "rm -rf ~".into(), submit: true, ..act("type") }, act("wait")], vec![]);
        let r = run_task(&desk, &mut s, "x", Mode::Tree, 2, Duration::ZERO);
        assert!(!r.finished && r.error == "max steps reached");
        assert!(r.steps[0].detail.starts_with("denied: denied by user"), "{}", r.steps[0].detail);
        assert_eq!(r.steps[0].action, "type 8 chars + Enter");
        assert!(fake.calls().is_empty());
    }

    #[test]
    fn describe_matches_python() {
        assert_eq!(describe(&Action { point: Some((12.5, 40.0)), ..act("double_click") }), "double_click (12.5, 40.0)");
        assert_eq!(describe(&Action { reason: "nothing to do".into(), ..act("fail") }), "fail nothing to do");
        assert_eq!(describe(&act("wait")), "wait");
    }
}
