#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, Vec2};
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

const CREATE_NO_WINDOW: u32 = 0x08000000;
static APP_BYTES: &[u8] = include_bytes!("../../../dist/serial_logger_pc.exe");

#[derive(PartialEq, Eq)]
enum Page {
    Ready,
    Done,
    Error(String),
}

struct SetupWizard {
    install_dir: String,
    desktop_shortcut: bool,
    start_menu_shortcut: bool,
    launch_after: bool,
    page: Page,
    installed_exe: PathBuf,
}

impl Default for SetupWizard {
    fn default() -> Self {
        let base = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\SerialLogger"));
        Self {
            install_dir: base.join("SerialLogger").to_string_lossy().into_owned(),
            desktop_shortcut: true,
            start_menu_shortcut: true,
            launch_after: true,
            page: Page::Ready,
            installed_exe: PathBuf::new(),
        }
    }
}

fn run_hidden_ps(script: &str) -> Result<(), String> {
    let out = Command::new("powershell")
        .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

fn ps_sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

impl SetupWizard {
    fn perform_install(&mut self) {
        let dir = PathBuf::from(self.install_dir.trim());
        if let Err(e) = fs::create_dir_all(&dir) {
            self.page = Page::Error(format!("Failed to create folder: {}", e));
            return;
        }
        let exe_path = dir.join("serial_logger_pc.exe");
        if let Err(e) = fs::write(&exe_path, APP_BYTES) {
            self.page = Page::Error(format!("Failed to write executable (close Serial Logger if open): {}", e));
            return;
        }

        let dir_s = dir.to_string_lossy().into_owned();
        let exe_s = exe_path.to_string_lossy().into_owned();
        let uninst_path = dir.join("uninstall.bat");
        let uninst_bat = format!(
            "@echo off\r\n\
             del /q \"%APPDATA%\\Microsoft\\Windows\\Start Menu\\Programs\\Serial Logger.lnk\" 2>nul\r\n\
             del /q \"%USERPROFILE%\\Desktop\\Serial Logger.lnk\" 2>nul\r\n\
             reg delete \"HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\SerialLogger\" /f >nul 2>&1\r\n\
             del /q \"{}\" 2>nul\r\n\
             echo Serial Logger uninstalled (your data in Documents\\SerialLogger was preserved).\r\n\
             pause\r\n",
            exe_s
        );
        let _ = fs::write(&uninst_path, uninst_bat);
        let uninst_s = uninst_path.to_string_lossy().into_owned();

        let mut ps = String::new();
        ps.push_str("$ws = New-Object -ComObject WScript.Shell\n");
        if self.start_menu_shortcut {
            ps.push_str(&format!(
                "$s1 = $ws.CreateShortcut((Join-Path $env:APPDATA 'Microsoft\\Windows\\Start Menu\\Programs\\Serial Logger.lnk'))\n\
                 $s1.TargetPath = {}\n$s1.WorkingDirectory = {}\n$s1.Description = 'Serial Logger (PLX-DAQ Replacement)'\n$s1.Save()\n",
                ps_sq(&exe_s), ps_sq(&dir_s)
            ));
        }
        if self.desktop_shortcut {
            ps.push_str(&format!(
                "$d = [Environment]::GetFolderPath('Desktop')\n\
                 $s2 = $ws.CreateShortcut((Join-Path $d 'Serial Logger.lnk'))\n\
                 $s2.TargetPath = {}\n$s2.WorkingDirectory = {}\n$s2.Description = 'Serial Logger (PLX-DAQ Replacement)'\n$s2.Save()\n",
                ps_sq(&exe_s), ps_sq(&dir_s)
            ));
        }
        ps.push_str(&format!(
            "$rk = 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\SerialLogger'\n\
             New-Item -Path $rk -Force | Out-Null\n\
             Set-ItemProperty -Path $rk -Name 'DisplayName' -Value 'Serial Logger'\n\
             Set-ItemProperty -Path $rk -Name 'DisplayVersion' -Value '0.1.0'\n\
             Set-ItemProperty -Path $rk -Name 'Publisher' -Value 'Hexa404'\n\
             Set-ItemProperty -Path $rk -Name 'InstallLocation' -Value {}\n\
             Set-ItemProperty -Path $rk -Name 'UninstallString' -Value {}\n\
             Set-ItemProperty -Path $rk -Name 'NoModify' -Type DWord -Value 1\n\
             Set-ItemProperty -Path $rk -Name 'NoRepair' -Type DWord -Value 1\n",
            ps_sq(&dir_s), ps_sq(&format!("\"{}\"", uninst_s))
        ));

        if let Err(e) = run_hidden_ps(&ps) {
            self.page = Page::Error(format!("Shortcut/registry setup error: {}", e));
            return;
        }
        self.installed_exe = exe_path;
        self.page = Page::Done;
    }
}

impl eframe::App for SetupWizard {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.heading("Serial Logger — Setup Wizard (Windows)");
            ui.label("Standalone PLX-DAQ Replacement & Excel (.xlsx) Data Logger");
            ui.separator();
            ui.add_space(6.0);

            match &self.page {
                Page::Ready => {
                    ui.label("No Python, Java, Rust, or external runtime required.");
                    ui.label("Existing system files & tools will not be modified.");
                    ui.add_space(8.0);
                    ui.label("Install Folder:");
                    ui.add(egui::TextEdit::singleline(&mut self.install_dir).desired_width(440.0));
                    ui.add_space(8.0);
                    ui.checkbox(&mut self.start_menu_shortcut, "Create Start Menu Shortcut");
                    ui.checkbox(&mut self.desktop_shortcut, "Create Desktop Shortcut");
                    ui.add_space(16.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add_sized([130.0, 32.0], egui::Button::new("Install").fill(Color32::from_rgb(20, 83, 45)))
                            .clicked()
                        {
                            self.perform_install();
                        }
                        if ui.add_sized([90.0, 32.0], egui::Button::new("Cancel")).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                }
                Page::Done => {
                    ui.colored_label(Color32::from_rgb(74, 222, 128), "Installation complete!");
                    ui.add_space(6.0);
                    ui.label(format!("Installed to: {}", self.installed_exe.display()));
                    ui.label("Logs & Excel exports save to Documents\\SerialLogger.");
                    ui.add_space(10.0);
                    ui.checkbox(&mut self.launch_after, "Launch Serial Logger now");
                    ui.add_space(16.0);
                    if ui
                        .add_sized([130.0, 32.0], egui::Button::new("Finish").fill(Color32::from_rgb(24, 52, 118)))
                        .clicked()
                    {
                        if self.launch_after {
                            let _ = Command::new(&self.installed_exe).spawn();
                        }
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                Page::Error(msg) => {
                    let m = msg.clone();
                    ui.colored_label(Color32::from_rgb(248, 113, 113), "Installation failed:");
                    ui.label(m);
                    ui.add_space(12.0);
                    if ui.button("Back").clicked() {
                        self.page = Page::Ready;
                    }
                }
            }
        });
    }
}

fn main() -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(Vec2::new(480.0, 290.0))
            .with_resizable(false),
        ..Default::default()
    };
    eframe::run_native(
        "Serial Logger Setup",
        opts,
        Box::new(|_cc| Ok(Box::new(SetupWizard::default()))),
    )
}
