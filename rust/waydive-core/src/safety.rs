//! Safety policy: what needs a human "yes" before it happens.
//! Nothing is approved automatically; a timeout or a missing dialog means no.
//! Same rules as `src/waydive/safety.py`.

use regex::Regex;
use std::sync::LazyLock;

static TERMINAL_CLASSES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)konsole|yakuake|alacritty|kitty|foot|wezterm|xterm|ghostty|terminator|tilix|gnome-terminal|ptyxis|cool-retro-term|terminal",
    )
    .unwrap()
});
static SENSITIVE_CLASSES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)polkit|kwallet|ksecret|pinentry|ksshaskpass|krunner|keepass|bitwarden|1password|authentication").unwrap()
});
static PASSWORD_WORDS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)password|passphrase|heslo|hesla|\bpin\b|passcode|secret|tajn").unwrap());
static PAYMENT_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)pay(ment)?\b|checkout|zaplat|platb|plati|karta|card number|číslo karty|cvv|cvc|iban|bank|purchase|buy now|koupit|objednat|order now|wallet|peněženk|transfer|převod",
    )
    .unwrap()
});
static DANGEROUS_TEXT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bsudo\b|\brm\s+-[a-z]*[rf]|\bmkfs|\bdd\s+if=|:\(\)\s*\{|\bchmod\s+777|curl[^|]*\|\s*(ba)?sh").unwrap()
});
/// Menu actions that destroy, close or leave something.
static DESTRUCTIVE_ACTIONS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)delete|trash|remove|shred|erase|empty|quit|close|logout|log_out|shutdown|reboot|restart|unmount|format|discard|revert").unwrap()
});
static CARD_DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?:\d[ -]?){13,19}").unwrap());
static SYSTEM_KEYS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)ctrl\+alt\+(del|delete|backspace)|alt\+sysrq").unwrap());

fn luhn_ok(s: &str) -> bool {
    let nums: Vec<u32> = s.chars().filter_map(|c| c.to_digit(10)).collect();
    if !(13..=19).contains(&nums.len()) {
        return false;
    }
    let total: u32 = nums
        .iter()
        .rev()
        .enumerate()
        .map(|(i, &n)| if i % 2 == 1 { let d = n * 2; if d > 9 { d - 9 } else { d } } else { n })
        .sum();
    total % 10 == 0
}

pub fn looks_like_card_number(text: &str) -> bool {
    CARD_DIGITS.find_iter(text).any(|m| luhn_ok(m.as_str()))
}

#[derive(Debug, Clone, Default)]
pub struct ActionContext {
    /// click | type | key | scroll | launch
    pub kind: String,
    /// Human readable, shown in the dialog.
    pub description: String,
    pub window_title: String,
    pub window_class: String,
    pub target_role: String,
    pub target_name: String,
    /// Typed text (never logged).
    pub text: String,
    pub key: String,
}

impl ActionContext {
    pub fn new(kind: &str, description: &str) -> Self {
        Self { kind: kind.into(), description: description.into(), ..Default::default() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub needs_confirmation: bool,
    pub reasons: Vec<&'static str>,
}

/// Waydive's own confirmation dialogs (and the voice window's terminal
/// dialog) are answered by the human only: no tool may act in them.
pub fn is_confirmation_dialog(window_class: &str, window_title: &str) -> bool {
    window_class.eq_ignore_ascii_case("zenity") || window_title == "Confirm action"
        || window_title.starts_with("Waydive: confirm")
        || window_title.starts_with("Waydive: potvrď")
}

pub fn assess(ctx: &ActionContext) -> Verdict {
    let mut r = Vec::new();
    let window = format!("{} {}", ctx.window_class, ctx.window_title);
    if TERMINAL_CLASSES.is_match(&ctx.window_class) || ctx.target_role == "terminal" {
        r.push("action in a terminal");
    }
    if SENSITIVE_CLASSES.is_match(&window) {
        r.push("authentication, secrets or command launcher window");
    }
    if ctx.target_role == "password text" || PASSWORD_WORDS.is_match(&ctx.target_name) {
        r.push("password field");
    }
    if PAYMENT_WORDS.is_match(&window) || PAYMENT_WORDS.is_match(&ctx.target_name) {
        r.push("looks like payment or banking");
    }
    if !ctx.text.is_empty() {
        if looks_like_card_number(&ctx.text) {
            r.push("text looks like a card number");
        }
        if DANGEROUS_TEXT.is_match(&ctx.text) {
            r.push("text contains a dangerous command");
        }
    }
    if !ctx.key.is_empty() && SYSTEM_KEYS.is_match(&ctx.key) {
        r.push("system key combination");
    }
    if ctx.kind == "app_action" && DESTRUCTIVE_ACTIONS.is_match(&ctx.target_name) {
        r.push("menu action that deletes, closes or discards");
    }
    if ctx.kind == "launch" && TERMINAL_CLASSES.is_match(&ctx.description) {
        r.push("launching a terminal");
    }
    Verdict { needs_confirmation: !r.is_empty(), reasons: r }
}

/// zenity command for the confirmation dialog: default button "Deny",
/// timeout means deny (exit code 5), only exit code 0 is a yes.
pub fn zenity_command(ctx: &ActionContext, verdict: &Verdict, timeout_s: u32) -> Vec<String> {
    let title = if ctx.window_title.is_empty() { "?" } else { &ctx.window_title };
    let text = format!(
        "waydive wants to:\n\n{}\n\nWindow: {}\nWhy you are asked: {}",
        ctx.description,
        title,
        verdict.reasons.join(", ")
    );
    vec![
        "zenity".into(),
        "--question".into(),
        "--title=Confirm action".into(),
        format!("--text={text}"),
        "--ok-label=Allow once".into(),
        "--cancel-label=Deny".into(),
        "--default-cancel".into(),
        format!("--timeout={timeout_s}"),
        "--no-markup".into(),
        "--width=420".into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(kind: &str, f: impl FnOnce(&mut ActionContext)) -> ActionContext {
        let mut c = ActionContext::new(kind, "d");
        f(&mut c);
        c
    }

    #[test]
    fn rules() {
        assert!(assess(&ctx("type", |c| { c.window_class = "org.kde.konsole".into(); c.text = "ls".into() })).needs_confirmation);
        assert!(assess(&ctx("type", |c| { c.target_role = "password text".into(); c.text = "x".into() })).needs_confirmation);
        assert!(assess(&ctx("click", |c| c.window_title = "Checkout - Shop".into())).needs_confirmation);
        assert!(assess(&ctx("type", |c| c.text = "4111 1111 1111 1111".into())).needs_confirmation);
        assert!(assess(&ctx("type", |c| c.text = "sudo rm -rf /".into())).needs_confirmation);
        assert!(assess(&ctx("key", |c| c.key = "ctrl+alt+delete".into())).needs_confirmation);
        assert!(assess(&ctx("app_action", |c| c.target_name = "move_to_trash".into())).needs_confirmation);
        assert!(assess(&ctx("app_action", |c| c.target_name = "file_quit".into())).needs_confirmation);
        assert!(!assess(&ctx("app_action", |c| c.target_name = "create_dir".into())).needs_confirmation);
        assert!(!assess(&ctx("click", |c| {
            c.window_class = "org.kde.dolphin".into();
            c.window_title = "web — Dolphin".into();
            c.target_name = "projekty".into();
        }))
        .needs_confirmation);
        assert!(!assess(&ctx("type", |c| { c.window_class = "org.kde.kate".into(); c.text = "Ahoj z KDE".into() })).needs_confirmation);
        // Czech payment words with diacritics
        assert!(assess(&ctx("click", |c| c.target_name = "Číslo karty".into())).needs_confirmation);
    }

    #[test]
    fn sensitive_windows_always_confirm() {
        for cls in ["org.kde.polkit-kde-authentication-agent-1", "org.kde.krunner", "pinentry-qt"] {
            assert!(assess(&ctx("type", |c| { c.window_class = cls.into(); c.text = "abc".into() })).needs_confirmation);
        }
    }

    #[test]
    fn card_number_luhn() {
        assert!(looks_like_card_number("4111-1111-1111-1111"));
        assert!(!looks_like_card_number("1234 5678 9012 3456"));
    }

    #[test]
    fn zenity_defaults_to_deny() {
        let c = ctx("type", |c| c.window_class = "konsole".into());
        let cmd = zenity_command(&c, &assess(&c), 60);
        assert!(cmd.contains(&"--default-cancel".to_string()));
        assert!(cmd.contains(&"--timeout=60".to_string()));
    }

    #[test]
    fn confirmation_dialogs_are_recognised() {
        assert!(is_confirmation_dialog("zenity", "x"));
        assert!(is_confirmation_dialog("", "Confirm action"));
        assert!(is_confirmation_dialog("", "Waydive: potvrď příkaz"));
        assert!(is_confirmation_dialog("", "Waydive: confirm command"));
        assert!(!is_confirmation_dialog("org.kde.dolphin", "Stažené"));
    }
}