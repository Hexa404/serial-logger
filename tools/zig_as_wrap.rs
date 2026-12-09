pouse std::env;
use std::path::PathBuf;
use std::process::{exit, Command};

fn find_zig() -> PathBuf {
    if let Some(la) = env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(la).join("Programs\\zig\\zig-windows-x86_64-0.14.0\\zig.exe");
        if p.exists() {
            return p;
        }
    }
    PathBuf::from("zig")
}

fn main() {
    let raw: Vec<String> = env::args().skip(1).collect();
    let mut args = vec![
        "cc".to_string(),
        "-target".to_string(),
        "x86_64-windows-gnu".to_string(),
        "-c".to_string(),
        "-x".to_string(),
        "assembler".to_string(),
    ];
    for a in raw {
        if a == "--64" {
            continue;
        }
        args.push(a);
    }
    let zig = find_zig();
    let st = Command::new(&zig).args(&args).status();
    match st {
        Ok(s) => exit(s.code().unwrap_or(1)),
        Err(e) => {
            eprintln!("zig_as_wrap failed to launch {:?}: {}", zig, e);
            exit(1);
        }
    }
}
