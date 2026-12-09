use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, UNIX_EPOCH};

pub const SYNC_DEFAULT_PORT: u16 = 7878;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RemoteFileInfo {
    pub name: String,
    pub size_bytes: u64,
    pub rows_est: usize,
    pub modified_secs: u64,
}

pub fn list_local_logs(dir: &Path) -> Vec<RemoteFileInfo> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for ent in rd.flatten() {
            let p = ent.path();
            if !p.is_file() {
                continue;
            }
            let name = ent.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".csv") && !name.ends_with(".xlsx") {
                continue;
            }
            let meta = match fs::metadata(&p) {
                Ok(m) => m,
                Err(_) => continue,
            };
            let modified_secs = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let rows_est = if name.ends_with(".csv") {
                count_csv_lines_fast(&p).saturating_sub(1)
            } else {
                0
            };
            out.push(RemoteFileInfo {
                name,
                size_bytes: meta.len(),
                rows_est,
                modified_secs,
            });
        }
    }
    out.sort_by(|a, b| b.modified_secs.cmp(&a.modified_secs).then(a.name.cmp(&b.name)));
    out
}

fn count_csv_lines_fast(p: &Path) -> usize {
    if let Ok(mut f) = File::open(p) {
        let mut buf = [0u8; 32768];
        let mut lines = 0usize;
        while let Ok(n) = f.read(&mut buf) {
            if n == 0 {
                break;
            }
            lines += buf[..n].iter().filter(|&&b| b == b'\n').count();
        }
        lines
    } else {
        0
    }
}

fn safe_basename(req: &str) -> Option<String> {
    let trimmed = req.trim();
    if trimmed.is_empty() || trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') {
        return None;
    }
    Some(trimmed.to_string())
}

/// Starts a lightweight pure-Rust TCP Sync server in the background on Raspberry Pi (`port 7878`).
pub fn start_sync_server(logs_dir: PathBuf, port: u16) {
    let _ = fs::create_dir_all(&logs_dir);
    thread::spawn(move || {
        let Ok(listener) = TcpListener::bind(("0.0.0.0", port)) else {
            return;
        };
        for stream in listener.incoming().flatten() {
            let dir_c = logs_dir.clone();
            thread::spawn(move || handle_sync_client(stream, &dir_c));
        }
    });
}

fn handle_sync_client(mut stream: TcpStream, logs_dir: &Path) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let mut line = String::new();
    let Ok(cloned) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(cloned);
    if reader.read_line(&mut line).is_err() {
        return;
    }
    let cmd = line.trim();
    if cmd == "LIST" {
        let list = list_local_logs(logs_dir);
        if let Ok(json) = serde_json::to_string(&list) {
            let _ = writeln!(stream, "{}", json);
        }
    } else if let Some(fname) = cmd.strip_prefix("GET ") {
        if let Some(clean) = safe_basename(fname) {
            let p = logs_dir.join(&clean);
            if let Ok(mut f) = File::open(&p) {
                let sz = f.metadata().map(|m| m.len()).unwrap_or(0);
                if writeln!(stream, "OK {}", sz).is_ok() {
                    let _ = std::io::copy(&mut f, &mut stream);
                    let _ = stream.flush();
                }
                return;
            }
        }
        let _ = writeln!(stream, "ERR NOT_FOUND");
    } else if let Some(fname) = cmd.strip_prefix("DEL ") {
        if let Some(clean) = safe_basename(fname) {
            let p = logs_dir.join(&clean);
            if fs::remove_file(&p).is_ok() {
                let _ = writeln!(stream, "OK");
                return;
            }
        }
        let _ = writeln!(stream, "ERR");
    }
}

fn connect_with_timeout(host: &str, port: u16) -> Result<TcpStream, String> {
    let addr = format!("{}:{}", host.trim(), port)
        .to_socket_addrs()
        .map_err(|e| format!("Alamat tidak valid: {}", e))?
        .next()
        .ok_or_else(|| "Host tidak ditemukan".to_string())?;
    let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|e| format!("Gagal konek ke {}:{} ({})", host, port, e))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    Ok(stream)
}

pub fn fetch_remote_list(host: &str, port: u16) -> Result<Vec<RemoteFileInfo>, String> {
    let mut stream = connect_with_timeout(host, port)?;
    writeln!(stream, "LIST").map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader.read_line(&mut resp).map_err(|e| e.to_string())?;
    serde_json::from_str::<Vec<RemoteFileInfo>>(resp.trim())
        .map_err(|e| format!("Respon server tidak valid: {}", e))
}

pub fn download_remote_file(
    host: &str,
    port: u16,
    filename: &str,
    dest_dir: &Path,
) -> Result<PathBuf, String> {
    let clean = safe_basename(filename).ok_or_else(|| "Nama file tidak valid".to_string())?;
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let mut stream = connect_with_timeout(host, port)?;
    writeln!(stream, "GET {}", clean).map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;

    let mut reader = BufReader::new(stream);
    let mut hdr = String::new();
    reader.read_line(&mut hdr).map_err(|e| e.to_string())?;
    let sz_str = hdr
        .trim()
        .strip_prefix("OK ")
        .ok_or_else(|| format!("Server menolak file: {}", hdr.trim()))?;
    let expected_sz: u64 = sz_str.parse().map_err(|_| "Ukuran file tidak valid".to_string())?;

    let out_path = dest_dir.join(&clean);
    let mut out_file = File::create(&out_path).map_err(|e| e.to_string())?;
    let mut limited = reader.take(expected_sz);
    let copied = std::io::copy(&mut limited, &mut out_file).map_err(|e| e.to_string())?;
    if copied != expected_sz {
        return Err(format!("Transfer terputus ({}/{} bytes)", copied, expected_sz));
    }
    Ok(out_path)
}

pub fn delete_remote_file(host: &str, port: u16, filename: &str) -> Result<(), String> {
    let clean = safe_basename(filename).ok_or_else(|| "Nama file tidak valid".to_string())?;
    let mut stream = connect_with_timeout(host, port)?;
    writeln!(stream, "DEL {}", clean).map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    reader.read_line(&mut resp).map_err(|e| e.to_string())?;
    if resp.trim() == "OK" {
        Ok(())
    } else {
        Err(resp.trim().to_string())
    }
}

/// Optional SCP fallback if `serial_logger_pi` isn't currently running on the Raspberry Pi.
pub fn scp_pull_all(user_at_host: &str, remote_dir: &str, dest_dir: &Path) -> Result<usize, String> {
    fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let src = format!("{}:{}/*.csv", user_at_host.trim(), remote_dir.trim_end_matches('/'));
    let out = Command::new("scp")
        .args([
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=5",
            &src,
            dest_dir.to_string_lossy().as_ref(),
        ])
        .output()
        .map_err(|e| format!("Gagal menjalankan scp: {}", e))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("SCP gagal: {}", err.trim()));
    }
    let cnt = list_local_logs(dest_dir).len();
    Ok(cnt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tcp_sync_roundtrip() {
        let srv_dir = std::env::temp_dir().join("plx_sync_srv_test");
        let cli_dir = std::env::temp_dir().join("plx_sync_cli_test");
        let _ = fs::remove_dir_all(&srv_dir);
        let _ = fs::remove_dir_all(&cli_dir);
        fs::create_dir_all(&srv_dir).unwrap();
        fs::write(srv_dir.join("test_log.csv"), "LABEL,A,B\nDATA,1,2\n").unwrap();

        start_sync_server(srv_dir.clone(), 17878);
        thread::sleep(Duration::from_millis(80));

        let files = fetch_remote_list("127.0.0.1", 17878).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "test_log.csv");

        let dl = download_remote_file("127.0.0.1", 17878, "test_log.csv", &cli_dir).unwrap();
        assert!(dl.exists());
        assert!(fs::read_to_string(&dl).unwrap().contains("DATA,1,2"));

        let _ = fs::remove_dir_all(&srv_dir);
        let _ = fs::remove_dir_all(&cli_dir);
    }
}
