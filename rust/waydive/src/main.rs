//! `waydive mcp` (MCP server for Claude Code), `waydive run` (local model),
//! `waydive bench`, `waydive apps` (installed apps and user folders).

// Parts used only by the Linux-only benchmark.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod agent;
#[cfg(target_os = "linux")]
mod bench;
mod mcp;
mod vlm;

use waydive_core::audit::FileAudit;
use waydive_core::controller::Controller;
use waydive_desktop::desktop::{self, default_confirmer, new_platform};

const USAGE: &str = "\
usage:
  waydive mcp                      MCP server for Claude Code (stdio)
  waydive apps [query]             installed apps and user folders (touches nothing)
  waydive bench check|synthetic|tasks|grounding   benchmark (desktop only with --live; Linux)
  waydive run [options] \"task\"     let the local model do one task
      --model M        (default qwen3-vl:4b-instruct-q4_K_M)
      --base-url URL   (default http://127.0.0.1:11434/v1, only this machine)
      --profile P      qwen-vl | ui-tars
      --mode M         tree (accessibility list, default) | vision (screenshot)
      --max-steps N    (default 8)
      --dry-run        decide, but change nothing on the desktop

env: WAYDIVE_DRY_RUN=1 for the MCP server";

struct RunArgs {
    task: String,
    model: String,
    base_url: String,
    profile: String,
    mode: String,
    max_steps: u32,
    dry_run: bool,
}

fn parse_run(args: &[String]) -> Result<RunArgs, String> {
    let mut r = RunArgs {
        task: String::new(),
        model: "qwen3-vl:4b-instruct-q4_K_M".into(),
        base_url: "http://127.0.0.1:11434/v1".into(),
        profile: "qwen-vl".into(),
        mode: "tree".into(),
        max_steps: 8,
        dry_run: false,
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| it.next().cloned().ok_or_else(|| format!("{name} needs a value"));
        match a.as_str() {
            "--model" => r.model = val("--model")?,
            "--base-url" => r.base_url = val("--base-url")?,
            "--profile" => r.profile = val("--profile")?,
            "--mode" => r.mode = val("--mode")?,
            "--max-steps" => r.max_steps = val("--max-steps")?.parse().map_err(|_| "--max-steps needs a number")?,
            "--dry-run" => r.dry_run = true,
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s if r.task.is_empty() => r.task = s.into(),
            s => return Err(format!("unexpected argument {s:?} (quote the task)")),
        }
    }
    if r.task.is_empty() {
        return Err("missing task".into());
    }
    Ok(r)
}

fn run_cmd(args: &[String]) -> Result<i32, String> {
    let a = parse_run(args)?;
    let mode = vlm::Mode::parse(&a.mode)?;
    let mut model = vlm::LocalVlm::new(&a.model, &a.base_url, vlm::Profile::parse(&a.profile)?, mode)?;
    let audit = FileAudit::open(FileAudit::default_dir()).map_err(|e| e.to_string())?;
    let platform = new_platform()?;
    desktop::restore_on_exit();
    let desk = Controller::new(platform, default_confirmer(), Box::new(audit), a.dry_run);
    let res = agent::run_task(&desk, &mut model, &a.task, mode, a.max_steps, std::time::Duration::from_millis(400));
    drop(desk); // restores the accessibility switch
    for s in &res.steps {
        println!("{}. {}  ({:.2} s model)  {}", s.index, s.action, s.decide_s, s.detail);
    }
    if res.finished {
        println!("hotovo (model říká, že úkol splnil)");
        return Ok(0);
    }
    eprintln!("nedokončeno: {}", if res.error.is_empty() { "došly kroky" } else { &res.error });
    Ok(1)
}

fn mcp_server() -> std::io::Result<()> {
    let dry = std::env::var("WAYDIVE_DRY_RUN").is_ok_and(|v| v == "1");
    let mut tools = mcp::Tools::new(Box::new(move || {
        let audit = FileAudit::open(FileAudit::default_dir()).map_err(|e| e.to_string())?;
        let platform = new_platform()?;
        Ok(Controller::new(platform, default_confirmer(), Box::new(audit), dry))
    }));
    tools.env = mcp::Env {
        home: desktop::home(),
        folders: desktop::user_dirs(),
        apps: Box::new(desktop::installed_apps),
    };
    desktop::restore_on_exit();
    let stdin = std::io::stdin();
    mcp::serve(&mut tools, stdin.lock(), std::io::stdout())
    // dropping `tools` drops the platform, which restores the a11y switch
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("mcp") => mcp_server(),
        Some("apps") => {
            let q = args.get(1).cloned().unwrap_or_default();
            for a in desktop::installed_apps().iter().filter(|a| a.matches(&q)) {
                println!("{}", a.line());
            }
            for (k, v) in desktop::user_dirs() {
                println!("folder {}: {v}", k.to_lowercase());
            }
            Ok(())
        }
        #[cfg(not(target_os = "linux"))]
        Some("bench") => {
            eprintln!("waydive bench: the benchmark tasks use KDE apps (Dolphin, Kate, System Settings) and run on Linux only");
            std::process::exit(2);
        }
        #[cfg(target_os = "linux")]
        Some("bench") => match bench::main(&args[1..], || {
            let audit = FileAudit::open(FileAudit::default_dir()).map_err(|e| e.to_string())?;
            let platform = new_platform()?;
            desktop::restore_on_exit();
            Ok(Controller::new(platform, default_confirmer(), Box::new(audit), false))
        }) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("waydive bench: {e}\n\n{}", bench::USAGE);
                std::process::exit(2);
            }
        },
        Some("run") => match run_cmd(&args[1..]) {
            Ok(code) => std::process::exit(code),
            Err(e) => {
                eprintln!("waydive run: {e}\n\n{USAGE}");
                std::process::exit(2);
            }
        },
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = r {
        eprintln!("waydive: {e}");
        std::process::exit(1);
    }
}
