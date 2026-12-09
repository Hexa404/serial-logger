use std::env;
use std::path::PathBuf;
use std::process::{exit, Command};

fn find_gnu_dlltool() -> PathBuf {
    if let Some(up) = env::var_os("USERPROFILE") {
        let p = PathBuf::from(up).join(
            ".rustup\\toolchains\\stable-x86_64-pc-windows-gnu\\lib\\rustlib\\x86_64-pc-windows-gnu\\bin\\self-contained\\dlltool.exe",
        );
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("dlltool.exe")
}

fn main() {
    let exe_dir = env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."));
    let as_wrap = exe_dir.join("zig_as_wrap.exe");

    let mut args: Vec<String> = env::args().skip(1).collect();
    if !args.iter().any(|a| a == "-S") {
        args.push("-S".to_string());
        args.push(as_wrap.to_string_lossy().into_owned());
    }

    let dt = find_gnu_dlltool();
    let st = Command::new(&dt).args(&args).status();
    match st {
        Ok(s) => exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("zig_dlltool_wrap failed to launch {:?}: {}", dt, e);
            exit(1);
        }
    }
}
