use std::env;
use std::process::{Command, exit};

fn main() {
    let zig = format!(
        "{}\\Programs\\zig\\zig-windows-x86_64-0.14.0\\zig.exe",
        env::var("LOCALAPPDATA").unwrap_or_default()
    );
    let args: Vec<_> = env::args_os().skip(1).collect();
    let status = Command::new(&zig)
        .arg("cc")
        .arg("-target")
        .arg("arm-linux-gnueabihf.2.28")
        .args(&args)
        .status()
        .expect("failed to launch zig.exe");
    exit(status.code().unwrap_or(1));
}
