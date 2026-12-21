use std::process::Command;
use waydive_desktop::atspi_tree::{A11ySwitch, Reader};

fn kdotool(args: &[&str]) -> String {
    let out = Command::new("kdotool").args(args).output().expect("kdotool");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let wid = kdotool(&["getactivewindow"]);
    println!("active window: {:?} class {:?}", kdotool(&["getwindowname", &wid]), kdotool(&["getwindowclassname", &wid]));
    let pid: u32 = kdotool(&["getwindowpid", &wid]).parse()?;
    let switch = A11ySwitch::enable().await?;
    let lines = async { Reader::connect().await?.describe_toplevels(pid).await }.await;
    switch.restore().await?;
    for l in lines? {
        println!("{l}");
    }
    Ok(())
}
