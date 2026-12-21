//! Diagnostics: print an app's AT-SPI toplevels plus the menus the event
//! watch saw, repeatedly. Usage: menuwatch <pid> [every_ms] [until_s]
//! Read-only; does not switch the accessibility bus (run it while it is on).

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("this example uses AT-SPI and runs on Linux (KDE) only");
}

#[cfg(target_os = "linux")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let pid: u32 = a.first().ok_or("pid")?.parse()?;
    let every: u64 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(1000);
    let until: u64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(5);
    let reader = waydive_desktop::atspi_tree::Reader::connect().await?;
    let t = std::time::Instant::now();
    while t.elapsed().as_secs() < until {
        tokio::time::sleep(std::time::Duration::from_millis(every)).await;
        println!("--- {:.1}s", t.elapsed().as_secs_f64());
        for l in reader.describe_toplevels(pid).await? {
            println!("{l}");
        }
    }
    Ok(())
}
