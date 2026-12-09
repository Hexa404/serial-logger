#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui::{self, Color32, FontId, Pos2, Rounding, Stroke, Vec2};
use plx_core::parser::{IngestOutcome, PlxDataset};
use plx_core::serial::{list_ports, PortInfo, SerialHandle};
use plx_core::storage::{export_to_xlsx, load_csv_into_dataset, local_timestamp_tag, CsvRecorder};
use plx_core::sync::{
    delete_remote_file, download_remote_file, fetch_remote_list, list_local_logs, scp_pull_all,
    RemoteFileInfo, SYNC_DEFAULT_PORT,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const PALETTE: [Color32; 12] = [
    Color32::from_rgb(56, 189, 248),
    Color32::from_rgb(74, 222, 128),
    Color32::from_rgb(250, 204, 21),
    Color32::from_rgb(248, 113, 113),
    Color32::from_rgb(192, 132, 252),
    Color32::from_rgb(251, 146, 60),
    Color32::from_rgb(45, 212, 191),
    Color32::from_rgb(244, 114, 182),
    Color32::from_rgb(163, 230, 53),
    Color32::from_rgb(96, 165, 250),
    Color32::from_rgb(253, 186, 116),
    Color32::from_rgb(226, 232, 240),
];

#[derive(Clone, Serialize, Deserialize)]
struct AppConfig {
    port: String,
    baud: u32,
    reset_on_connect: bool,
    raspi_ip: String,
    raspi_port: u16,
    raspi_ssh: String,
    raspi_dir: String,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            port: "COM3".into(),
            baud: 9600,
            reset_on_connect: true,
            raspi_ip: "retropie.local".into(),
            raspi_port: SYNC_DEFAULT_PORT,
            raspi_ssh: "pi@retropie.local".into(),
            raspi_dir: "/home/pi/serial_logs".into(),
        }
    }
}

fn data_root_dir() -> PathBuf {
    let base = std::env::var_os("USERPROFILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("Documents").join("SerialLogger")
}

fn load_cfg() -> AppConfig {
    let p = data_root_dir().join("config.json");
    if let Ok(raw) = fs::read_to_string(&p) {
        if let Ok(c) = serde_json::from_str::<AppConfig>(&raw) {
            return c;
        }
    }
    AppConfig::default()
}

fn save_cfg(cfg: &AppConfig) {
    let dir = data_root_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(raw) = serde_json::to_string_pretty(cfg) {
        let _ = fs::write(dir.join("config.json"), raw);
    }
}

fn now_stamp() -> String {
    local_timestamp_tag()
}

#[derive(Clone)]
enum SerialCmd {
    PulseReset,
    Stop,
}

struct SharedData {
    dataset: PlxDataset,
    connected: bool,
    recording: bool,
    active_csv: Option<PathBuf>,
    hz: f32,
    status: String,
    last_error: String,
    started_at: Option<Instant>,
}

impl Default for SharedData {
    fn default() -> Self {
        Self {
            dataset: PlxDataset::new(),
            connected: false,
            recording: false,
            active_csv: None,
            hz: 0.0,
            status: "Siap (Pilih COM & Connect)".into(),
            last_error: String::new(),
            started_at: None,
        }
    }
}

struct SyncState {
    busy: bool,
    remote_files: Vec<RemoteFileInfo>,
    status: String,
    downloaded_to_open: Option<PathBuf>,
    auto_export_xlsx: bool,
}

impl Default for SyncState {
    fn default() -> Self {
        Self {
            busy: false,
            remote_files: Vec::new(),
            status: "Tekan 'Cek File di Raspi' untuk memuat sesi rekaman.".into(),
            downloaded_to_open: None,
            auto_export_xlsx: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MainTab {
    Monitor,
    Table,
    RaspiSync,
    Files,
}

struct SerialLoggerPc {
    cfg: AppConfig,
    ports: Vec<PortInfo>,
    shared: Arc<Mutex<SharedData>>,
    serial_tx: Option<Sender<SerialCmd>>,
    serial_join: Option<thread::JoinHandle<()>>,
    sync_state: Arc<Mutex<SyncState>>,
    tab: MainTab,
    visible_cols: Vec<bool>,
    plot_window: usize,
    auto_scroll_table: bool,
    local_files: Vec<RemoteFileInfo>,
    banner_msg: String,
    banner_is_err: bool,
    source_label: String,
}

impl SerialLoggerPc {
    fn new(_cc: &eframe::CreationContext<'_>) -> Self {
        let mut cfg = load_cfg();
        let ports = list_ports();
        if !ports.iter().any(|p| p.name == cfg.port) {
            if let Some(first) = ports.first() {
                cfg.port = first.name.clone();
            }
        }
        let local_files = list_local_logs(&data_root_dir().join("recordings"));
        Self {
            cfg,
            ports,
            shared: Arc::new(Mutex::new(SharedData::default())),
            serial_tx: None,
            serial_join: None,
            sync_state: Arc::new(Mutex::new(SyncState::default())),
            tab: MainTab::Monitor,
            visible_cols: Vec::new(),
            plot_window: 300,
            auto_scroll_table: true,
            local_files,
            banner_msg: String::new(),
            banner_is_err: false,
            source_label: "Live Serial".into(),
        }
    }

    fn refresh_ports(&mut self) {
        self.ports = list_ports();
        if !self.ports.iter().any(|p| p.name == self.cfg.port) {
            if let Some(first) = self.ports.first() {
                self.cfg.port = first.name.clone();
            }
        }
    }

    fn refresh_local_files(&mut self) {
        let mut files = list_local_logs(&data_root_dir().join("recordings"));
        files.extend(list_local_logs(&data_root_dir().join("from_raspi")));
        files.extend(list_local_logs(&data_root_dir().join("exports")));
        files.sort_by(|a, b| b.modified_secs.cmp(&a.modified_secs).then(a.name.cmp(&b.name)));
        self.local_files = files;
    }

    fn connect_and_record(&mut self) {
        self.disconnect();
        save_cfg(&self.cfg);
        let port_name = self.cfg.port.clone();
        let baud = self.cfg.baud;
        let reset_dtr = self.cfg.reset_on_connect;

        {
            let mut sh = self.shared.lock().unwrap();
            sh.dataset.clear();
            sh.dataset.headers.clear();
            sh.dataset.stats.clear();
            sh.last_error.clear();
            sh.status = format!("Membuka {} @ {} bps...", port_name, baud);
            sh.started_at = Some(Instant::now());
        }
        self.source_label = format!("Live {} @ {}", port_name, baud);

        let (tx, rx) = mpsc::channel();
        self.serial_tx = Some(tx);
        let shared_c = Arc::clone(&self.shared);
        let rec_dir = data_root_dir().join("recordings");
        let sess_name = format!("serial_{}", now_stamp());

        let jh = thread::spawn(move || {
            let mut handle = match SerialHandle::open(&port_name, baud, reset_dtr) {
                Ok(h) => h,
                Err(e) => {
                    let mut sh = shared_c.lock().unwrap();
                    sh.connected = false;
                    sh.recording = false;
                    sh.last_error = format!("Gagal buka {}: {}", port_name, e);
                    sh.status = "Error Port".into();
                    return;
                }
            };

            let mut recorder = CsvRecorder::new();
            let csv_path_opt = recorder.start(&rec_dir, &sess_name, &[]).ok();
            {
                let mut sh = shared_c.lock().unwrap();
                sh.connected = true;
                sh.recording = csv_path_opt.is_some();
                sh.active_csv = csv_path_opt;
                sh.status = if reset_dtr {
                    "Tersambung (Reset DTR terkirim, menunggu LABEL...)".into()
                } else {
                    "Tersambung & Merekam".into()
                };
            }

            let mut raw_buf = Vec::<u8>::with_capacity(2048);
            let mut chunk = [0u8; 512];
            let mut hz_cnt = 0usize;
            let mut hz_win = Instant::now();

            loop {
                while let Ok(cmd) = rx.try_recv() {
                    match cmd {
                        SerialCmd::Stop => {
                            recorder.stop();
                            let mut sh = shared_c.lock().unwrap();
                            sh.connected = false;
                            sh.recording = false;
                            sh.hz = 0.0;
                            sh.status = "Terputus (Sesi disimpan)".into();
                            return;
                        }
                        SerialCmd::PulseReset => {
                            handle.pulse_reset();
                            let mut sh = shared_c.lock().unwrap();
                            sh.status = "Arduino di-reset (DTR)...".into();
                        }
                    }
                }

                match handle.read_chunk(&mut chunk) {
                    Ok(n) if n > 0 => {
                        raw_buf.extend_from_slice(&chunk[..n]);
                        while let Some(pos) = raw_buf.iter().position(|&b| b == b'\n') {
                            let line_bytes: Vec<u8> = raw_buf.drain(..=pos).collect();
                            let line = String::from_utf8_lossy(&line_bytes);
                            if !line.trim().is_empty() {
                                let mut sh = shared_c.lock().unwrap();
                                match sh.dataset.ingest_line(&line) {
                                    IngestOutcome::ClearedAll => {
                                        sh.status = "CLEARSHEET diterima".into();
                                    }
                                    IngestOutcome::ClearedData => {
                                        sh.status = "CLEARDATA diterima".into();
                                    }
                                    IngestOutcome::LabelsUpdated => {
                                        let hdrs = sh.dataset.headers.clone();
                                        recorder.write_headers(&hdrs);
                                        sh.status = format!("Merekam ({} kolom)", hdrs.len());
                                    }
                                    IngestOutcome::RowLogged(idx) => {
                                        if let Some(row) = sh.dataset.rows.get(idx) {
                                            recorder.write_row(&sh.dataset.headers, row);
                                        }
                                        hz_cnt += 1;
                                    }
                                    IngestOutcome::PausedSkip => {
                                        sh.status = "PAUSELOGGING aktif".into();
                                    }
                                    IngestOutcome::SaveRequested(name_opt) => {
                                        let stamp = local_timestamp_tag();
                                        let fname = match name_opt {
                                            Some(raw_n) => {
                                                let clean = raw_n
                                                    .trim()
                                                    .trim_end_matches(".xlsm")
                                                    .trim_end_matches(".xlsx")
                                                    .replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
                                                format!("{}_{}.xlsx", clean, stamp)
                                            }
                                            None => format!("serial_auto_{}.xlsx", stamp),
                                        };
                                        let out_p = data_root_dir().join("exports").join(fname);
                                        if let Ok(n) = export_to_xlsx(&sh.dataset, &out_p) {
                                            sh.status = format!("SAVEWORKBOOK OK ({} baris)", n);
                                        }
                                    }
                                    IngestOutcome::StatusUpdate(m) => {
                                        sh.status = m;
                                    }
                                    IngestOutcome::None => {}
                                }
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(e) => {
                        recorder.stop();
                        let mut sh = shared_c.lock().unwrap();
                        sh.connected = false;
                        sh.recording = false;
                        sh.last_error = format!("Koneksi serial putus: {}", e);
                        sh.status = "Putus".into();
                        return;
                    }
                }

                if hz_win.elapsed() >= Duration::from_secs(1) {
                    let hz = hz_cnt as f32 / hz_win.elapsed().as_secs_f32().max(0.1);
                    hz_cnt = 0;
                    hz_win = Instant::now();
                    let mut sh = shared_c.lock().unwrap();
                    sh.hz = hz;
                }
            }
        });
        self.serial_join = Some(jh);
    }

    fn disconnect(&mut self) {
        if let Some(tx) = self.serial_tx.take() {
            let _ = tx.send(SerialCmd::Stop);
        }
        if let Some(jh) = self.serial_join.take() {
            let _ = jh.join();
        }
        self.refresh_local_files();
    }

    fn ensure_visible_cols(&mut self, ds: &PlxDataset) {
        if self.visible_cols.len() != ds.headers.len() {
            self.visible_cols = ds
                .headers
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let up = h.to_ascii_uppercase();
                    if up.contains("TANGGAL") || up.contains("WAKTU") || up.contains("DATE") || up.contains("TIME") {
                        false
                    } else {
                        i < 10
                    }
                })
                .collect();
        }
    }

    fn load_csv_path(&mut self, path: &Path) {
        self.disconnect();
        match load_csv_into_dataset(path) {
            Ok(ds) => {
                let n = ds.rows.len();
                let mut sh = self.shared.lock().unwrap();
                sh.dataset = ds;
                sh.status = format!("Dimuat dari file ({} baris)", n);
                sh.last_error.clear();
                self.visible_cols.clear();
                self.source_label = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.banner_msg = format!("File dimuat: {} ({} baris)", self.source_label, n);
                self.banner_is_err = false;
                self.tab = MainTab::Monitor;
            }
            Err(e) => {
                self.banner_msg = format!("Gagal muat CSV: {}", e);
                self.banner_is_err = true;
            }
        }
    }

    fn export_current_xlsx(&mut self) {
        self.export_xlsx_with_stem(None);
    }

    fn export_xlsx_with_stem(&mut self, source_stem: Option<&str>) {
        let stamp = now_stamp();
        let out_name = match source_stem {
            Some(st) if !st.is_empty() => format!("{}_export_{}.xlsx", st, stamp),
            _ => format!("serial_export_{}.xlsx", stamp),
        };
        let out_path = data_root_dir().join("exports").join(out_name);
        let res = {
            let sh = self.shared.lock().unwrap();
            export_to_xlsx(&sh.dataset, &out_path)
        };
        match res {
            Ok(n) => {
                self.banner_msg = format!("Berhasil ekspor {} baris ke {}", n, out_path.display());
                self.banner_is_err = false;
                self.refresh_local_files();
            }
            Err(e) => {
                self.banner_msg = format!("Ekspor gagal: {}", e);
                self.banner_is_err = true;
            }
        }
    }

    fn spawn_fetch_raspi_list(&self) {
        let ip = self.cfg.raspi_ip.clone();
        let port = self.cfg.raspi_port;
        let ss = Arc::clone(&self.sync_state);
        {
            let mut g = ss.lock().unwrap();
            if g.busy {
                return;
            }
            g.busy = true;
            g.status = format!("Menghubungi Raspi {}:{}...", ip, port);
        }
        thread::spawn(move || {
            let res = fetch_remote_list(&ip, port);
            let mut g = ss.lock().unwrap();
            g.busy = false;
            match res {
                Ok(files) => {
                    g.status = format!("Ditemukan {} file di Raspi ({}:{}).", files.len(), ip, port);
                    g.remote_files = files;
                }
                Err(e) => {
                    g.status = format!("Gagal: {} (Pastikan Serial Logger dibuka di Raspi, atau pakai SCP)", e);
                }
            }
        });
    }

    fn spawn_download_raspi(&self, fname: String, also_export: bool) {
        let ip = self.cfg.raspi_ip.clone();
        let port = self.cfg.raspi_port;
        let dest = data_root_dir().join("from_raspi");
        let ss = Arc::clone(&self.sync_state);
        {
            let mut g = ss.lock().unwrap();
            if g.busy {
                return;
            }
            g.busy = true;
            g.status = format!("Mengunduh {} dari Raspi...", fname);
            g.auto_export_xlsx = also_export;
        }
        thread::spawn(move || {
            let res = download_remote_file(&ip, port, &fname, &dest);
            let mut g = ss.lock().unwrap();
            g.busy = false;
            match res {
                Ok(p) => {
                    g.status = format!("Tersimpan: {}", p.display());
                    if p.extension().and_then(|s| s.to_str()) == Some("csv") {
                        g.downloaded_to_open = Some(p);
                    }
                }
                Err(e) => {
                    g.status = format!("Unduh gagal: {}", e);
                    g.auto_export_xlsx = false;
                }
            }
        });
    }

    fn spawn_scp_pull_all(&self) {
        let host = self.cfg.raspi_ssh.clone();
        let rdir = self.cfg.raspi_dir.clone();
        let dest = data_root_dir().join("from_raspi");
        let ss = Arc::clone(&self.sync_state);
        {
            let mut g = ss.lock().unwrap();
            if g.busy {
                return;
            }
            g.busy = true;
            g.status = format!("Menarik semua .csv via SCP dari {}...", host);
        }
        thread::spawn(move || {
            let res = scp_pull_all(&host, &rdir, &dest);
            let mut g = ss.lock().unwrap();
            g.busy = false;
            match res {
                Ok(n) => g.status = format!("SCP selesai! {} file di {}", n, dest.display()),
                Err(e) => g.status = e,
            }
        });
    }
}

impl eframe::App for SerialLoggerPc {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(80));

        // Process pending downloaded CSV from Raspi sync thread
        let pending_dl = {
            let mut ss = self.sync_state.lock().unwrap();
            let p = ss.downloaded_to_open.take();
            let auto_exp = ss.auto_export_xlsx;
            ss.auto_export_xlsx = false;
            (p, auto_exp)
        };
        if let (Some(p), auto_exp) = pending_dl {
            self.load_csv_path(&p);
            if auto_exp {
                self.export_current_xlsx();
            }
        }

        let is_connected = self.shared.lock().unwrap().connected;

        // Top Toolbar
        egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label("Port:");
                egui::ComboBox::from_id_salt("port_cb")
                    .selected_text(&self.cfg.port)
                    .width(86.0)
                    .show_ui(ui, |ui| {
                        for p in &self.ports {
                            ui.selectable_value(&mut self.cfg.port, p.name.clone(), &p.name);
                        }
                    });
                if ui.button("Refresh").clicked() {
                    self.refresh_ports();
                }

                ui.label("Baud:");
                egui::ComboBox::from_id_salt("baud_cb")
                    .selected_text(self.cfg.baud.to_string())
                    .width(74.0)
                    .show_ui(ui, |ui| {
                        for b in [9600u32, 19200, 38400, 57600, 115200] {
                            ui.selectable_value(&mut self.cfg.baud, b, b.to_string());
                        }
                    });

                ui.checkbox(&mut self.cfg.reset_on_connect, "Reset DTR");

                if !is_connected {
                    if ui
                        .add(egui::Button::new("Connect & Rekam").fill(Color32::from_rgb(20, 83, 45)))
                        .clicked()
                    {
                        self.connect_and_record();
                    }
                } else {
                    if ui
                        .add(egui::Button::new("Stop Rekam").fill(Color32::from_rgb(127, 29, 29)))
                        .clicked()
                    {
                        self.disconnect();
                    }
                    if ui.button("Reset Arduino").clicked() {
                        if let Some(ref tx) = self.serial_tx {
                            let _ = tx.send(SerialCmd::PulseReset);
                        }
                    }
                }

                if ui
                    .add(egui::Button::new("Export Excel (.xlsx)").fill(Color32::from_rgb(24, 52, 118)))
                    .clicked()
                {
                    self.export_current_xlsx();
                }
                if ui.button("Clear").clicked() {
                    let mut sh = self.shared.lock().unwrap();
                    sh.dataset.clear();
                    self.banner_msg = "Tampilan data dibersihkan.".into();
                    self.banner_is_err = false;
                }
            });

            ui.separator();
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, MainTab::Monitor, "Grafik & Live Monitor");
                ui.selectable_value(&mut self.tab, MainTab::Table, "Tabel Data (100k+ OK)");
                ui.selectable_value(&mut self.tab, MainTab::RaspiSync, "Ambil Data dari Raspi (Sync)");
                if ui.selectable_value(&mut self.tab, MainTab::Files, "Arsip File Lokal").clicked() {
                    self.refresh_local_files();
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(format!("Sumber: {}", self.source_label));
                });
            });
            ui.add_space(2.0);
        });

        // Bottom Status Bar
        egui::TopBottomPanel::bottom("status_bar").show(ctx, |ui| {
            let sh = self.shared.lock().unwrap();
            ui.horizontal(|ui| {
                let col = if sh.connected {
                    Color32::from_rgb(74, 222, 128)
                } else {
                    Color32::from_rgb(250, 204, 21)
                };
                ui.colored_label(col, format!("Status: {}", sh.status));
                ui.separator();
                ui.label(format!("Baris: {}", sh.dataset.rows.len()));
                ui.separator();
                ui.label(format!("Rate: {:.1} Hz", sh.hz));
                if let Some(ref p) = sh.active_csv {
                    ui.separator();
                    ui.label(format!("Auto-CSV: {}", p.file_name().unwrap_or_default().to_string_lossy()));
                }
                if !sh.last_error.is_empty() {
                    ui.separator();
                    ui.colored_label(Color32::from_rgb(248, 113, 113), &sh.last_error);
                }
            });
        });

        egui::CentralPanel::default().show(ctx, |ui| {
            if !self.banner_msg.is_empty() {
                let bcol = if self.banner_is_err {
                    Color32::from_rgb(127, 29, 29)
                } else {
                    Color32::from_rgb(20, 83, 45)
                };
                egui::Frame::none()
                    .fill(bcol)
                    .inner_margin(6.0)
                    .rounding(Rounding::same(4.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.colored_label(Color32::WHITE, &self.banner_msg);
                            if ui.button("Tutup").clicked() {
                                self.banner_msg.clear();
                            }
                        });
                    });
                ui.add_space(4.0);
            }

            match self.tab {
                MainTab::Monitor => {
                    let ds_snap = {
                        let sh = self.shared.lock().unwrap();
                        // Clone lightweight slices needed for render
                        let headers = sh.dataset.headers.clone();
                        let stats = sh.dataset.stats.clone();
                        let total = sh.dataset.rows.len();
                        let take_n = if self.plot_window == 0 {
                            total
                        } else {
                            self.plot_window.min(total)
                        };
                        let start = total.saturating_sub(take_n);
                        let num_slice = sh.dataset.num_rows[start..].to_vec();
                        let last_raw = sh.dataset.rows.last().cloned();
                        (headers, stats, total, num_slice, last_raw)
                    };
                    let (headers, stats, total_rows, num_slice, last_raw) = ds_snap;
                    if !headers.is_empty() {
                        if self.visible_cols.len() != headers.len() {
                            let mut tmp = PlxDataset::new();
                            tmp.headers = headers.clone();
                            self.ensure_visible_cols(&tmp);
                        }
                    }

                    ui.horizontal(|ui| {
                        ui.label(format!("Total Sampel: {}", total_rows));
                        ui.separator();
                        ui.label("Rentang Grafik:");
                        egui::ComboBox::from_id_salt("win_cb")
                            .selected_text(if self.plot_window == 0 {
                                "Semua".into()
                            } else {
                                format!("{} titik terakhir", self.plot_window)
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut self.plot_window, 200, "200 titik terakhir");
                                ui.selectable_value(&mut self.plot_window, 500, "500 titik terakhir");
                                ui.selectable_value(&mut self.plot_window, 2000, "2000 titik terakhir");
                                ui.selectable_value(&mut self.plot_window, 0, "Semua (Decimated)");
                            });
                        let has_s_cols = headers.iter().any(|h| {
                            let u = h.to_ascii_uppercase();
                            u.starts_with('S') && u[1..].chars().all(|c| c.is_ascii_digit())
                        });
                        let has_flow = headers.iter().any(|h| h.to_ascii_uppercase().contains("FLOW"));
                        if has_s_cols && ui.button("Pilih S1-S8").clicked() {
                            for (i, h) in headers.iter().enumerate() {
                                let u = h.to_ascii_uppercase();
                                self.visible_cols[i] = u.starts_with('S') && u[1..].chars().all(|c| c.is_ascii_digit());
                            }
                        }
                        if has_flow && ui.button("Pilih Flow").clicked() {
                            for (i, h) in headers.iter().enumerate() {
                                self.visible_cols[i] = h.to_ascii_uppercase().contains("FLOW");
                            }
                        }
                        if ui.button("Semua Numerik").clicked() {
                            for (i, h) in headers.iter().enumerate() {
                                let u = h.to_ascii_uppercase();
                                let is_dt = matches!(u.as_str(), "TANGGAL" | "DATE" | "TIME" | "WAKTU");
                                self.visible_cols[i] = !is_dt;
                            }
                        }
                        if ui.button("Kosongkan").clicked() {
                            for v in &mut self.visible_cols {
                                *v = false;
                            }
                        }
                    });

                    // Channel toggle strip
                    ui.horizontal_wrapped(|ui| {
                        for (i, h) in headers.iter().enumerate() {
                            let u = h.to_ascii_uppercase();
                            if u.contains("TANGGAL") || u.contains("WAKTU") {
                                continue;
                            }
                            if let Some(vis) = self.visible_cols.get_mut(i) {
                                let col = PALETTE[i % PALETTE.len()];
                                ui.checkbox(vis, egui::RichText::new(h).color(col));
                            }
                        }
                    });

                    // Custom 60 FPS decimated multi-channel chart
                    let chart_h = (ui.available_height() - 125.0).max(160.0);
                    let (rect, _resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), chart_h), egui::Sense::hover());
                    let painter = ui.painter_at(rect);
                    painter.rect_filled(rect, Rounding::same(4.0), Color32::from_rgb(15, 23, 42));
                    painter.rect_stroke(rect, Rounding::same(4.0), Stroke::new(1.0_f32, Color32::from_rgb(51, 65, 85)));

                    let mut y_min = f64::INFINITY;
                    let mut y_max = f64::NEG_INFINITY;
                    for row in &num_slice {
                        for (ci, vis) in self.visible_cols.iter().enumerate() {
                            if *vis {
                                if let Some(Some(v)) = row.get(ci) {
                                    if *v < y_min { y_min = *v; }
                                    if *v > y_max { y_max = *v; }
                                }
                            }
                        }
                    }
                    if !y_min.is_finite() || !y_max.is_finite() {
                        y_min = 0.0;
                        y_max = 1.0;
                    } else if (y_max - y_min).abs() < 1e-6 {
                        y_min -= 0.5;
                        y_max += 0.5;
                    } else {
                        let pad = (y_max - y_min) * 0.08;
                        y_min -= pad;
                        y_max += pad;
                    }

                    let plot_r = rect.shrink2(Vec2::new(54.0, 14.0));
                    for g in 0..=4 {
                        let frac = g as f32 / 4.0;
                        let gy = plot_r.bottom() - frac * plot_r.height();
                        painter.line_segment(
                            [Pos2::new(plot_r.left(), gy), Pos2::new(plot_r.right(), gy)],
                            Stroke::new(1.0_f32, Color32::from_rgb(30, 41, 59)),
                        );
                        let val = y_min + frac as f64 * (y_max - y_min);
                        painter.text(
                            Pos2::new(rect.left() + 6.0, gy - 6.0),
                            egui::Align2::LEFT_TOP,
                            format!("{:.3}", val),
                            FontId::monospace(10.0),
                            Color32::from_rgb(148, 163, 184),
                        );
                    }

                    if num_slice.len() >= 2 {
                        let n = num_slice.len();
                        let step = (n / 1200).max(1);
                        for (ci, &vis) in self.visible_cols.iter().enumerate() {
                            if !vis {
                                continue;
                            }
                            let col = PALETTE[ci % PALETTE.len()];
                            let mut pts = Vec::with_capacity((n / step) + 2);
                            for idx in (0..n).step_by(step) {
                                if let Some(Some(v)) = num_slice[idx].get(ci) {
                                    let fx = idx as f32 / (n - 1) as f32;
                                    let fy = ((*v - y_min) / (y_max - y_min)) as f32;
                                    let px = plot_r.left() + fx * plot_r.width();
                                    let py = plot_r.bottom() - fy * plot_r.height();
                                    pts.push(Pos2::new(px, py));
                                }
                            }
                            if pts.len() >= 2 {
                                painter.add(egui::Shape::line(pts, Stroke::new(1.6_f32, col)));
                            }
                        }
                    } else {
                        painter.text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "Menunggu stream data PLX-DAQ (atau muat file rekaman)...",
                            FontId::proportional(14.0),
                            Color32::from_rgb(148, 163, 184),
                        );
                    }

                    ui.add_space(6.0);
                    // Live channel cards
                    egui::ScrollArea::horizontal().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (i, h) in headers.iter().enumerate() {
                                let col = PALETTE[i % PALETTE.len()];
                                let cur_s = last_raw
                                    .as_ref()
                                    .and_then(|r| r.get(i))
                                    .cloned()
                                    .unwrap_or_else(|| "--".into());
                                egui::Frame::none()
                                    .fill(Color32::from_rgb(20, 26, 36))
                                    .stroke(Stroke::new(1.0_f32, Color32::from_rgb(51, 65, 85)))
                                    .rounding(Rounding::same(4.0))
                                    .inner_margin(6.0)
                                    .show(ui, |ui| {
                                        ui.set_min_width(82.0);
                                        ui.colored_label(col, h);
                                        ui.heading(&cur_s);
                                        if let Some(st) = stats.get(i) {
                                            if st.count > 0 {
                                                ui.label(
                                                    egui::RichText::new(format!("max:{:.2} avg:{:.2}", st.max, st.avg()))
                                                        .size(10.0)
                                                        .color(Color32::from_rgb(148, 163, 184)),
                                                );
                                            }
                                        }
                                    });
                            }
                        });
                    });
                }

                MainTab::Table => {
                    let (headers, total) = {
                        let sh = self.shared.lock().unwrap();
                        (sh.dataset.headers.clone(), sh.dataset.rows.len())
                    };
                    ui.horizontal(|ui| {
                        ui.label(format!("Total Baris Tersimpan: {}", total));
                        ui.checkbox(&mut self.auto_scroll_table, "Auto-scroll ke baris terbaru");
                    });
                    ui.separator();

                    let row_h = 18.0;
                    let mut sa = egui::ScrollArea::both().auto_shrink([false, false]);
                    if self.auto_scroll_table {
                        sa = sa.stick_to_bottom(true);
                    }
                    sa.show_rows(ui, row_h, total + 1, |ui, range| {
                        let sh = self.shared.lock().unwrap();
                        for r_idx in range {
                            if r_idx == 0 {
                                ui.horizontal(|ui| {
                                    ui.add_sized([55.0, row_h], egui::Label::new(egui::RichText::new("#").strong()));
                                    for h in &headers {
                                        ui.add_sized([74.0, row_h], egui::Label::new(egui::RichText::new(h).strong()));
                                    }
                                });
                            } else if let Some(row) = sh.dataset.rows.get(r_idx - 1) {
                                ui.horizontal(|ui| {
                                    ui.add_sized([55.0, row_h], egui::Label::new(format!("{}", r_idx)));
                                    for cell in row {
                                        ui.add_sized([74.0, row_h], egui::Label::new(cell));
                                    }
                                });
                            }
                        }
                    });
                }

                MainTab::RaspiSync => {
                    ui.heading("Sinkronisasi Hasil Data dari Raspberry Pi Handheld");
                    ui.label("Ambil file rekaman langsung dari Raspi ke Laptop via jaringan Wi-Fi (atau fallback SCP), lalu olah & export ke Excel.");
                    ui.add_space(6.0);

                    ui.horizontal(|ui| {
                        ui.label("IP Raspi:");
                        ui.add(egui::TextEdit::singleline(&mut self.cfg.raspi_ip).desired_width(120.0));
                        ui.label("Port Sync:");
                        let mut p_str = self.cfg.raspi_port.to_string();
                        if ui.add(egui::TextEdit::singleline(&mut p_str).desired_width(55.0)).changed() {
                            if let Ok(p) = p_str.parse::<u16>() {
                                self.cfg.raspi_port = p;
                            }
                        }
                        if ui.button("1. Cek File di Raspi (TCP)").clicked() {
                            save_cfg(&self.cfg);
                            self.spawn_fetch_raspi_list();
                        }
                        if ui.button("Cadangan: Tarik Semua via SCP").clicked() {
                            save_cfg(&self.cfg);
                            self.spawn_scp_pull_all();
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label("SSH Host:");
                        ui.add(egui::TextEdit::singleline(&mut self.cfg.raspi_ssh).desired_width(140.0));
                        ui.label("Folder Raspi:");
                        ui.add(egui::TextEdit::singleline(&mut self.cfg.raspi_dir).desired_width(180.0));
                    });

                    ui.separator();
                    let (busy, status_txt, rfiles) = {
                        let g = self.sync_state.lock().unwrap();
                        (g.busy, g.status.clone(), g.remote_files.clone())
                    };
                    ui.horizontal(|ui| {
                        if busy {
                            ui.spinner();
                        }
                        ui.label(status_txt);
                    });
                    ui.add_space(4.0);

                    let mut act_dl: Option<(String, bool)> = None;
                    let mut act_del: Option<String> = None;
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for rf in &rfiles {
                            ui.horizontal(|ui| {
                                ui.add_sized([220.0, 22.0], egui::Label::new(&rf.name));
                                ui.add_sized([90.0, 22.0], egui::Label::new(format!("~{} baris", rf.rows_est)));
                                ui.add_sized([80.0, 22.0], egui::Label::new(format!("{:.1} KB", rf.size_bytes as f64 / 1024.0)));
                                if ui.button("Download & Buka").clicked() {
                                    act_dl = Some((rf.name.clone(), false));
                                }
                                if ui.button("Download + Export .xlsx").clicked() {
                                    act_dl = Some((rf.name.clone(), true));
                                }
                                if ui.button("Hapus di Raspi").clicked() {
                                    act_del = Some(rf.name.clone());
                                }
                            });
                            ui.separator();
                        }
                    });
                    if let Some((fnm, exp)) = act_dl {
                        self.spawn_download_raspi(fnm, exp);
                    }
                    if let Some(fnm) = act_del {
                        let _ = delete_remote_file(&self.cfg.raspi_ip, self.cfg.raspi_port, &fnm);
                        self.spawn_fetch_raspi_list();
                    }
                }

                MainTab::Files => {
                    ui.horizontal(|ui| {
                        ui.heading("Arsip File Rekaman & Hasil Export (.csv / .xlsx)");
                        if ui.button("Refresh Daftar").clicked() {
                            self.refresh_local_files();
                        }
                        if ui.button("Buka Folder di Explorer").clicked() {
                            let _ = fs::create_dir_all(data_root_dir());
                            let _ = std::process::Command::new("explorer").arg(data_root_dir()).spawn();
                        }
                    });
                    ui.label(format!("Lokasi Penyimpanan: {}", data_root_dir().display()));
                    ui.separator();

                    let mut load_cand: Option<PathBuf> = None;
                    let mut export_cand: Option<PathBuf> = None;
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        for lf in self.local_files.clone() {
                            let full_p = ["recordings", "from_raspi", "exports"]
                                .iter()
                                .map(|sub| data_root_dir().join(sub).join(&lf.name))
                                .find(|p| p.exists());
                            ui.horizontal(|ui| {
                                ui.add_sized([360.0, 22.0], egui::Label::new(&lf.name));
                                ui.add_sized([90.0, 22.0], egui::Label::new(format!("{:.1} KB", lf.size_bytes as f64 / 1024.0)));
                                if lf.name.ends_with(".csv") {
                                    if let Some(ref p) = full_p {
                                        if ui.button("Buka Grafik/Tabel").clicked() {
                                            load_cand = Some(p.clone());
                                        }
                                        if ui.button("Convert -> .xlsx").clicked() {
                                            export_cand = Some(p.clone());
                                        }
                                    }
                                }
                            });
                            ui.separator();
                        }
                    });
                    if let Some(p) = load_cand {
                        self.load_csv_path(&p);
                    }
                    if let Some(p) = export_cand {
                        self.load_csv_path(&p);
                        let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned());
                        self.export_xlsx_with_stem(stem.as_deref());
                    }
                }
            }
        });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.disconnect();
        save_cfg(&self.cfg);
    }
}

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--check-ports") {
        for p in list_ports() {
            println!("{}", p.name);
        }
        return Ok(());
    }
    if let Some(pos) = args.iter().position(|a| a == "--test-com3") {
        let out_xlsx = args
            .get(pos + 1)
            .map(PathBuf::from)
            .unwrap_or_else(|| data_root_dir().join("exports").join("com3_live_test.xlsx"));
        if let Some(parent) = out_xlsx.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let mut sh = SerialHandle::open("COM3", 9600, true).expect("open COM3");
        let mut ds = PlxDataset::new();
        let mut rec = CsvRecorder::new();
        let rec_dir = out_xlsx.parent().unwrap_or_else(|| Path::new("."));
        let _ = rec.start(rec_dir, "com3_live_test", &[]);
        let t0 = Instant::now();
        let mut buf = [0u8; 512];
        let mut acc = String::new();
        while t0.elapsed() < Duration::from_secs(4) {
            if let Ok(n) = sh.read_chunk(&mut buf) {
                if n > 0 {
                    acc.push_str(&String::from_utf8_lossy(&buf[..n]));
                    while let Some(nl) = acc.find('\n') {
                        let line = acc[..nl].trim_end_matches('\r').to_string();
                        acc.drain(..=nl);
                        match ds.ingest_line(&line) {
                            IngestOutcome::LabelsUpdated => rec.write_headers(&ds.headers),
                            IngestOutcome::RowLogged(idx) => {
                                if let Some(row) = ds.rows.get(idx) {
                                    rec.write_row(&ds.headers, row);
                                }
                            }
                            _ => {}
                        }
                    }
                } else {
                    thread::sleep(Duration::from_millis(10));
                }
            }
        }
        let _ = rec.stop();
        let exported = export_to_xlsx(&ds, &out_xlsx).expect("export xlsx");
        println!(
            "COM3_LIVE_TEST OK: headers={:?}, rows_exported={}",
            ds.headers, exported
        );
        return Ok(());
    }
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([1120.0, 700.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Serial Logger (PLX-DAQ -> Excel .xlsx + Raspi Sync)",
        opts,
        Box::new(|cc| Ok(Box::new(SerialLoggerPc::new(cc)))),
    )
}
