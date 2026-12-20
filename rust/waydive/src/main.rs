//! `waydive mcp` – MCP server for Claude Code (stdio).
//! Later: `waydive run "task"` (local model), `waydive bench`.

mod mcp;

use waydive_core::audit::FileAudit;
use waydive_core::controller::Controller;
use waydive_desktop::linux::{default_confirmer, LinuxPlatform};

const USAGE: &str = "usage: waydive mcp\n\nenv: WAYDIVE_DRY_RUN=1 (see the desktop, change nothing)";

fn mcp_server() -> std::io::Result<()> {
    let dry = std::env::var("WAYDIVE_DRY_RUN").is_ok_and(|v| v == "1");
    let mut tools = mcp::Tools::new(Box::new(move || {
        let audit = FileAudit::open(FileAudit::default_dir()).map_err(|e| e.to_string())?;
        let platform = LinuxPlatform::new().map_err(|e| e.to_string())?;
        Ok(Controller::new(platform, default_confirmer(), Box::new(audit), dry))
    }));
    waydive_desktop::atspi_tree::restore_on_sigterm();
    let stdin = std::io::stdin();
    mcp::serve(&mut tools, stdin.lock(), std::io::stdout())
    // dropping `tools` drops the platform, which restores the a11y switch
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("mcp") => mcp_server(),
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
