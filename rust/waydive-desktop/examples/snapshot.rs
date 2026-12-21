//! Live check: print the element list of a window, like Python `observe`.
//! Usage: cargo run -p waydive-desktop --example snapshot [-- [--fields] <kwin window id>]
//! `--fields`: also print, for every editable element, its AT-SPI character
//! count and the text read by count and to the end (diagnostics).
//! Turns the accessibility bus on if needed and restores it afterwards.

use std::process::Command;
use waydive_core::geometry::Rect;
use waydive_core::tree::Limits;
use waydive_desktop::atspi_tree::{A11ySwitch, Reader};

fn kdotool(args: &[&str]) -> String {
    let out = Command::new("kdotool").args(args).output().expect("kdotool");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn geometry(wid: &str) -> Rect {
    // "Window {id}\n  Position: x,y\n  Geometry: wxh"
    let g = kdotool(&["getwindowgeometry", wid]);
    let mut pos = (0.0, 0.0);
    let mut size = (0.0, 0.0);
    for line in g.lines() {
        let l = line.trim();
        if let Some(v) = l.strip_prefix("Position:") {
            let p: Vec<f64> = v.trim().split(',').filter_map(|s| s.trim().parse().ok()).collect();
            pos = (p[0], p[1]);
        } else if let Some(v) = l.strip_prefix("Geometry:") {
            let p: Vec<f64> = v.trim().split('x').filter_map(|s| s.trim().parse().ok()).collect();
            size = (p[0], p[1]);
        }
    }
    Rect::new(pos.0, pos.1, size.0, size.1)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let fields = args.iter().any(|a| a == "--fields");
    let wid = args.iter().find(|a| !a.starts_with("--")).cloned().unwrap_or_else(|| kdotool(&["getactivewindow"]));
    let title = kdotool(&["getwindowname", &wid]);
    let class = kdotool(&["getwindowclassname", &wid]);
    let pid: u32 = kdotool(&["getwindowpid", &wid]).parse()?;
    let frame = geometry(&wid);
    let switch = A11ySwitch::enable().await?;
    let t = std::time::Instant::now();
    let result = async {
        let reader = Reader::connect().await?;
        let snap = reader.snapshot(pid, &title, &class, frame, &Limits::default()).await?;
        let mut probes = vec![];
        if fields {
            for n in snap.nodes.iter().filter(|n| n.editable || n.role == "text" || n.role == "entry") {
                probes.push(format!("[{}] {} {:?} states={:?}: {:?}", n.id, n.role, n.name, n.states, reader.text_probe(&n.handle).await));
            }
        }
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>((snap, probes))
    }
    .await;
    let elapsed = t.elapsed();
    switch.restore().await?;
    let (snap, probes) = result?;
    println!("{}", snap.render(None));
    for p in probes {
        println!("field {p}");
    }
    eprintln!("nodes={} time={:?}", snap.nodes.len(), elapsed);
    Ok(())
}
