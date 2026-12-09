 use crate::parser::PlxDataset;
use rust_xlsxwriter::{Color, Format, Workbook};
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

/// Returns `(year, month, day, hour, minute, second)` in local system time.
pub fn local_datetime_parts() -> (u16, u8, u8, u8, u8, u8) {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::SYSTEMTIME;
        use windows_sys::Win32::System::SystemInformation::GetLocalTime;
        let mut st = SYSTEMTIME {
            wYear: 0,
            wMonth: 0,
            wDayOfWeek: 0,
            wDay: 0,
            wHour: 0,
            wMinute: 0,
            wSecond: 0,
            wMilliseconds: 0,
        };
        unsafe { GetLocalTime(&mut st) };
        (
            st.wYear,
            st.wMonth as u8,
            st.wDay as u8,
            st.wHour as u8,
            st.wMinute as u8,
            st.wSecond as u8,
        )
    }
    #[cfg(unix)]
    {
        unsafe {
            let t = libc::time(std::ptr::null_mut());
            let mut tm: libc::tm = std::mem::zeroed();
            libc::localtime_r(&t, &mut tm);
            (
                (tm.tm_year + 1900) as u16,
                (tm.tm_mon + 1) as u8,
                tm.tm_mday as u8,
                tm.tm_hour as u8,
                tm.tm_min as u8,
                tm.tm_sec as u8,
            )
        }
    }
    #[cfg(not(any(windows, unix)))]
    {
        (1970, 1, 1, 0, 0, 0)
    }
}

/// Returns local system date-time formatted cleanly as `YYYY-MM-DD_HH-MM-SS` for human-readable filenames.
pub fn local_timestamp_tag() -> String {
    let (yr, mo, dy, hr, mn, sc) = local_datetime_parts();
    format!("{:04}-{:02}-{:02}_{:02}-{:02}-{:02}", yr, mo, dy, hr, mn, sc)
}

pub struct CsvRecorder {
    writer: Option<BufWriter<File>>,
    pub path: Option<PathBuf>,
    header_written: bool,
    pending_flush: usize,
}

impl Default for CsvRecorder {
    fn default() -> Self {
        Self::new()
    }
}

impl CsvRecorder {
    pub fn new() -> Self {
        Self {
            writer: None,
            path: None,
            header_written: false,
            pending_flush: 0,
        }
    }

    pub fn is_active(&self) -> bool {
        self.writer.is_some()
    }

    pub fn start(&mut self, dir: &Path, session_name: &str, existing_headers: &[String]) -> std::io::Result<PathBuf> {
        fs::create_dir_all(dir)?;
        let p = dir.join(format!("{}.csv", session_name));
        let file = OpenOptions::new().create(true).write(true).truncate(true).open(&p)?;
        self.writer = Some(BufWriter::with_capacity(16384, file));
        self.path = Some(p.clone());
        self.header_written = false;
        self.pending_flush = 0;
        if !existing_headers.is_empty() {
            self.write_headers(existing_headers);
        }
        Ok(p)
    }

    pub fn write_headers(&mut self, headers: &[String]) {
        if self.header_written || headers.is_empty() {
            return;
        }
        if let Some(ref mut w) = self.writer {
            let line = headers.join(",");
            if writeln!(w, "{}", line).is_ok() {
                let _ = w.flush();
                self.header_written = true;
            }
        }
    }

    pub fn write_row(&mut self, headers: &[String], row: &[String]) {
        if self.writer.is_none() {
            return;
        }
        if !self.header_written && !headers.is_empty() {
            self.write_headers(headers);
        }
        if let Some(ref mut w) = self.writer {
            let _ = writeln!(w, "{}", row.join(","));
            self.pending_flush += 1;
            if self.pending_flush >= 10 {
                let _ = w.flush();
                self.pending_flush = 0;
            }
        }
    }

    pub fn stop(&mut self) -> Option<PathBuf> {
        if let Some(ref mut w) = self.writer {
            let _ = w.flush();
        }
        self.writer = None;
        self.header_written = false;
        self.path.take()
    }
}

pub fn export_to_xlsx(ds: &PlxDataset, out_path: &Path) -> Result<usize, String> {
    if ds.rows.is_empty() && ds.headers.is_empty() {
        return Err("Data kosong, tidak ada yang diekspor".into());
    }
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }

    let mut wb = Workbook::new();
    let ws = wb.add_worksheet();
    ws.set_name("Data").map_err(|e| e.to_string())?;
    ws.set_freeze_panes(1, 0).map_err(|e| e.to_string())?;

    let hdr_fmt = Format::new()
        .set_bold()
        .set_background_color(Color::RGB(0x183476))
        .set_font_color(Color::White);

    let mut col_widths = vec![10.0_f64; ds.headers.len()];
    for (c, h) in ds.headers.iter().enumerate() {
        ws.write_string_with_format(0, c as u16, h, &hdr_fmt)
            .map_err(|e| e.to_string())?;
        col_widths[c] = col_widths[c].max(h.len() as f64 + 3.0);
    }

    for (r_idx, row) in ds.rows.iter().enumerate() {
        let excel_row = (r_idx + 1) as u32;
        let num_opt = ds.num_rows.get(r_idx);
        for (c, cell) in row.iter().enumerate() {
            let val_num = num_opt.and_then(|nr| nr.get(c).copied().flatten());
            if let Some(v) = val_num {
                ws.write_number(excel_row, c as u16, v)
                    .map_err(|e| e.to_string())?;
            } else {
                ws.write_string(excel_row, c as u16, cell)
                    .map_err(|e| e.to_string())?;
            }
            if r_idx < 50 && c < col_widths.len() {
                col_widths[c] = col_widths[c].max(cell.len() as f64 + 2.5);
            }
        }
    }

    for (c, &w) in col_widths.iter().enumerate() {
        ws.set_column_width(c as u16, w.min(28.0))
            .map_err(|e| e.to_string())?;
    }

    // Sheet 2: Statistik Summary
    let sum_ws = wb.add_worksheet();
    sum_ws.set_name("Summary").map_err(|e| e.to_string())?;
    for (c, h) in ["Kolom", "Jumlah Sampel", "Minimum", "Maksimum", "Rata-rata"].iter().enumerate() {
        sum_ws
            .write_string_with_format(0, c as u16, *h, &hdr_fmt)
            .map_err(|e| e.to_string())?;
    }
    for (i, h) in ds.headers.iter().enumerate() {
        let r = (i + 1) as u32;
        sum_ws.write_string(r, 0, h).map_err(|e| e.to_string())?;
        if let Some(st) = ds.stats.get(i) {
            sum_ws.write_number(r, 1, st.count as f64).map_err(|e| e.to_string())?;
            if st.count > 0 {
                sum_ws.write_number(r, 2, st.min).map_err(|e| e.to_string())?;
                sum_ws.write_number(r, 3, st.max).map_err(|e| e.to_string())?;
                sum_ws.write_number(r, 4, st.avg()).map_err(|e| e.to_string())?;
            }
        }
    }
    sum_ws.set_column_width(0, 16.0).map_err(|e| e.to_string())?;
    sum_ws.set_column_width(1, 15.0).map_err(|e| e.to_string())?;
    sum_ws.set_column_width(2, 14.0).map_err(|e| e.to_string())?;
    sum_ws.set_column_width(3, 14.0).map_err(|e| e.to_string())?;
    sum_ws.set_column_width(4, 14.0).map_err(|e| e.to_string())?;

    if !ds.custom_cells.is_empty() || !ds.last_msg.is_empty() {
        let cell_ws = wb.add_worksheet();
        cell_ws.set_name("PLX_Cells").map_err(|e| e.to_string())?;
        for (c, h) in ["Sheet", "Cell", "Value"].iter().enumerate() {
            cell_ws
                .write_string_with_format(0, c as u16, *h, &hdr_fmt)
                .map_err(|e| e.to_string())?;
        }
        let mut r = 1u32;
        for (sh, cell, val) in &ds.custom_cells {
            cell_ws.write_string(r, 0, sh).map_err(|e| e.to_string())?;
            cell_ws.write_string(r, 1, cell).map_err(|e| e.to_string())?;
            if let Ok(num) = val.trim().parse::<f64>() {
                if num.is_finite() {
                    cell_ws.write_number(r, 2, num).map_err(|e| e.to_string())?;
                } else {
                    cell_ws.write_string(r, 2, val).map_err(|e| e.to_string())?;
                }
            } else {
                cell_ws.write_string(r, 2, val).map_err(|e| e.to_string())?;
            }
            r += 1;
        }
        if !ds.last_msg.is_empty() {
            cell_ws.write_string(r, 0, "Active").map_err(|e| e.to_string())?;
            cell_ws.write_string(r, 1, "LAST_MSG").map_err(|e| e.to_string())?;
            cell_ws.write_string(r, 2, &ds.last_msg).map_err(|e| e.to_string())?;
        }
        cell_ws.set_column_width(0, 18.0).map_err(|e| e.to_string())?;
        cell_ws.set_column_width(1, 14.0).map_err(|e| e.to_string())?;
        cell_ws.set_column_width(2, 32.0).map_err(|e| e.to_string())?;
    }

    wb.save(out_path).map_err(|e| e.to_string())?;
    Ok(ds.rows.len())
}

pub fn load_csv_into_dataset(path: &Path) -> Result<PlxDataset, String> {
    let f = File::open(path).map_err(|e| e.to_string())?;
    let reader = BufReader::new(f);
    let mut ds = PlxDataset::new();
    for (idx, line_res) in reader.lines().enumerate() {
        let line = line_res.map_err(|e| e.to_string())?;
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let u = t.to_ascii_uppercase();
        if idx == 0
            && !u.starts_with("DATA,")
            && !u.starts_with("CLEARSHEET")
            && !u.starts_with("CLEARDATA")
            && !u.starts_with("LABEL,")
            && !u.starts_with("MSG,")
            && !u.starts_with("CELL,")
            && !u.starts_with("ROW,")
        {
            ds.set_headers(crate::parser::split_plx_fields(t));
            continue;
        }
        ds.ingest_line(t);
    }
    Ok(ds)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_plx_line;
    use crate::parser::PlxEvent;

    #[test]
    fn test_export_25000_rows_xlsx_fast() {
        let mut ds = PlxDataset::new();
        if let Some(PlxEvent::Labels(cols)) =
            parse_plx_line("LABEL,TANGGAL,WAKTU,S1,S2,S3,S4,S5,S6,S7,S8,Flow1,Flow2,Flow3,Flow4")
        {
            ds.set_headers(cols);
        }
        for i in 0..25_000 {
            let t = i as f64 * 0.1;
            let raw = vec![
                "2025-04-17".into(),
                format!("{:.2}", t),
                format!("{:.3}", (i % 100) as f64 * 0.015),
                "0.000".into(),
                "0.172".into(),
                "0.000".into(),
                "0.113".into(),
                "0.000".into(),
                "0.128".into(),
                "0.000".into(),
                "1.25".into(),
                "0.00".into(),
                "0.50".into(),
                "0.00".into(),
            ];
            let nums: Vec<Option<f64>> = raw
                .iter()
                .enumerate()
                .map(|(c, v)| if c == 0 { None } else { v.parse().ok() })
                .collect();
            ds.push_row(raw, nums);
        }

        let tmp = std::env::temp_dir().join("serial_logger_25k_test.xlsx");
        let n = export_to_xlsx(&ds, &tmp).expect("export xlsx 25k");
        assert_eq!(n, 25_000);
        let meta = fs::metadata(&tmp).unwrap();
        assert!(meta.len() > 100_000, "xlsx too small: {}", meta.len());
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn test_local_timestamp_tag_readable() {
        let tag = local_timestamp_tag();
        assert_eq!(tag.len(), 19, "unexpected format: {}", tag);
        let b = tag.as_bytes();
        assert_eq!(b[4], b'-');
        assert_eq!(b[7], b'-');
        assert_eq!(b[10], b'_');
        assert_eq!(b[13], b'-');
        assert_eq!(b[16], b'-');
        assert!(tag[0..4].parse::<u32>().unwrap() >= 2024);
    }
}
