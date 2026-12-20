//! Live check: move the pointer to a few points with the closed loop
//! (uinput moves, position from `kdotool getmouselocation`). No clicks.
//! Usage: cargo run -p waydive-desktop --example pointer [-- x,y x,y ...]

use std::process::Command;
use std::time::{Duration, Instant};
use waydive_core::pointer::{move_to, LoopConfig};
use waydive_desktop::uinput::{Uinput, UinputPointer};

fn mouse() -> Result<(i64, i64), String> {
    let out = Command::new("kdotool").arg("getmouselocation").output().map_err(|e| e.to_string())?;
    let s = String::from_utf8_lossy(&out.stdout);
    let get = |k: &str| -> Result<i64, String> {
        s.split_whitespace()
            .find_map(|t| t.strip_prefix(k))
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| format!("bad kdotool output: {s}"))
    };
    Ok((get("x:")?, get("y:")?))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let targets: Vec<(i64, i64)> = std::env::args()
        .skip(1)
        .filter_map(|a| a.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))))
        .collect();
    let mut dev = Uinput::create()?;
    std::thread::sleep(Duration::from_millis(300)); // let the compositor pick up the device
    let mut io = UinputPointer { dev: &mut dev, position: mouse, settle: Duration::from_millis(12) };
    for (tx, ty) in targets {
        let t = Instant::now();
        let r = move_to(&mut io, tx, ty, &LoopConfig::default());
        println!("target ({tx},{ty}) -> {r:?} in {:?}", t.elapsed());
    }
    Ok(())
}
