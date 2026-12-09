use crate::storage::local_datetime_parts;
use serde::{Deserialize, Serialize};
use std::time::Instant;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ColStat {
    pub count: usize,
    pub min: f64,
    pub max: f64,
    pub sum: f64,
}

impl ColStat {
    pub fn push(&mut self, v: f64) {
        if !v.is_finite() {
            return;
        }
        if self.count == 0 {
            self.min = v;
            self.max = v;
        } else {
            if v < self.min {
                self.min = v;
            }
            if v > self.max {
                self.max = v;
            }
        }
        self.sum += v;
        self.count += 1;
    }

    pub fn avg(&self) -> f64 {
        if self.count == 0 {
            0.0
        } else {
            self.sum / self.count as f64
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlxEvent {
    ClearSheet,
    ClearData,
    ResetTimer,
    PauseLogging,
    ResumeLogging,
    Labels(Vec<String>),
    DataRow { raw: Vec<String>, nums: Vec<Option<f64>> },
    CellSet { sheet: String, cell: String, value: String },
    SaveWorkbook(Option<String>),
    Message(String),
    Directive(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IngestOutcome {
    None,
    ClearedAll,
    ClearedData,
    LabelsUpdated,
    RowLogged(usize),
    PausedSkip,
    SaveRequested(Option<String>),
    StatusUpdate(String),
}

pub struct PlxDataset {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub num_rows: Vec<Vec<Option<f64>>>,
    pub stats: Vec<ColStat>,
    pub last_msg: String,
    pub logging_paused: bool,
    pub custom_cells: Vec<(String, String, String)>,
    timer_origin: Instant,
}

impl Default for PlxDataset {
    fn default() -> Self {
        Self::new()
    }
}

impl PlxDataset {
    pub fn new() -> Self {
        Self {
            headers: Vec::new(),
            rows: Vec::new(),
            num_rows: Vec::new(),
            stats: Vec::new(),
            last_msg: String::new(),
            logging_paused: false,
            custom_cells: Vec::new(),
            timer_origin: Instant::now(),
        }
    }

    pub fn clear(&mut self) {
        self.rows.clear();
        self.num_rows.clear();
        for st in &mut self.stats {
            *st = ColStat::default();
        }
    }

    pub fn clear_all(&mut self) {
        self.clear();
        self.headers.clear();
        self.stats.clear();
        self.custom_cells.clear();
        self.logging_paused = false;
        self.timer_origin = Instant::now();
    }

    pub fn reset_timer(&mut self) {
        self.timer_origin = Instant::now();
    }

    pub fn elapsed_secs(&self) -> f64 {
        self.timer_origin.elapsed().as_secs_f64()
    }

    pub fn set_headers(&mut self, hdrs: Vec<String>) {
        self.headers = hdrs;
        self.stats = vec![ColStat::default(); self.headers.len()];
    }

    pub fn push_row(&mut self, raw: Vec<String>, nums: Vec<Option<f64>>) {
        if self.headers.is_empty() {
            let synth: Vec<String> = (0..raw.len()).map(|i| format!("COL_{}", i + 1)).collect();
            self.set_headers(synth);
        }
        if nums.len() > self.stats.len() {
            self.stats.resize_with(nums.len(), ColStat::default);
            while self.headers.len() < nums.len() {
                self.headers.push(format!("COL_{}", self.headers.len() + 1));
            }
        }
        for (i, nopt) in nums.iter().enumerate() {
            if let Some(v) = nopt {
                self.stats[i].push(*v);
            }
        }
        self.rows.push(raw);
        self.num_rows.push(nums);
    }

    pub fn set_custom_cell(&mut self, sheet: String, cell: String, value: String) {
        if let Some(existing) = self
            .custom_cells
            .iter_mut()
            .find(|(s, c, _)| s.eq_ignore_ascii_case(&sheet) && c.eq_ignore_ascii_case(&cell))
        {
            existing.2 = value;
        } else {
            self.custom_cells.push((sheet, cell, value));
        }
    }

    /// Stateful PLX-DAQ v1 + v2 line processor.
    /// Resolves `DATE`, `TIME`, `TIMER`, `AUTOSCROLL_xx`, `CLEARSHEET`, `CLEARDATA`,
    /// `RESETTIMER`, `PAUSELOGGING`, `RESUMELOGGING`, `CELL,SET`, `SAVEWORKBOOK`, etc.
    pub fn ingest_line(&mut self, line: &str) -> IngestOutcome {
        let Some(ev) = parse_plx_line_with_elapsed(line, Some(self.elapsed_secs()), self.headers.is_empty()) else {
            return IngestOutcome::None;
        };
        match ev {
            PlxEvent::ClearSheet => {
                self.clear_all();
                IngestOutcome::ClearedAll
            }
            PlxEvent::ClearData => {
                self.clear();
                self.timer_origin = Instant::now();
                self.logging_paused = false;
                IngestOutcome::ClearedData
            }
            PlxEvent::ResetTimer => {
                self.reset_timer();
                IngestOutcome::StatusUpdate("RESETTIMER".into())
            }
            PlxEvent::PauseLogging => {
                self.logging_paused = true;
                IngestOutcome::StatusUpdate("PAUSELOGGING".into())
            }
            PlxEvent::ResumeLogging => {
                self.logging_paused = false;
                IngestOutcome::StatusUpdate("RESUMELOGGING".into())
            }
            PlxEvent::Labels(cols) => {
                self.set_headers(cols);
                IngestOutcome::LabelsUpdated
            }
            PlxEvent::DataRow { mut raw, mut nums } => {
                if self.logging_paused {
                    return IngestOutcome::PausedSkip;
                }
                // Trim single trailing empty column if sketch printed trailing comma beyond known header count
                if !self.headers.is_empty()
                    && raw.len() == self.headers.len() + 1
                    && raw.last().map(|s| s.is_empty()).unwrap_or(false)
                {
                    raw.pop();
                    nums.pop();
                }
                self.push_row(raw, nums);
                IngestOutcome::RowLogged(self.rows.len() - 1)
            }
            PlxEvent::CellSet { sheet, cell, value } => {
                self.set_custom_cell(sheet, cell, value);
                IngestOutcome::StatusUpdate("CELL,SET".into())
            }
            PlxEvent::SaveWorkbook(name_opt) => IngestOutcome::SaveRequested(name_opt),
            PlxEvent::Message(m) => {
                self.last_msg = m.clone();
                IngestOutcome::StatusUpdate(m)
            }
            PlxEvent::Directive(d) => IngestOutcome::StatusUpdate(d),
        }
    }
}

/// Quote-aware field splitter handling `,` (standard PLX-DAQ) or `;` / `\t` fallback if no comma exists.
pub fn split_plx_fields(input: &str) -> Vec<String> {
    let delim = if input.contains(',') {
        ','
    } else if input.contains('\t') {
        '\t'
    } else if input.contains(';') {
        ';'
    } else {
        ','
    };

    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '"' {
            if in_quotes && chars.peek() == Some(&'"') {
                cur.push('"');
                chars.next();
            } else {
                in_quotes = !in_quotes;
            }
        } else if ch == delim && !in_quotes {
            out.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(ch);
        }
    }
    out.push(cur.trim().to_string());
    out
}

#[inline]
pub fn parse_plx_number(cell: &str) -> Option<f64> {
    let t = cell.trim();
    if t.is_empty() {
        return None;
    }
    t.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn is_autoscroll_token(tok: &str) -> bool {
    let u = tok.trim().to_ascii_uppercase();
    u == "AUTOSCROLL" || u.starts_with("AUTOSCROLL_")
}

fn expand_plx_tokens(mut raw: Vec<String>, elapsed_secs: Option<f64>) -> (Vec<String>, Vec<Option<f64>>) {
    while raw.last().map(|s| is_autoscroll_token(s)).unwrap_or(false) {
        raw.pop();
    }
    let (yr, mo, dy, hr, mn, sc) = local_datetime_parts();
    for field in &mut raw {
        let up = field.to_ascii_uppercase();
        if up == "DATE" {
            *field = format!("{:04}-{:02}-{:02}", yr, mo, dy);
        } else if up == "TIME" {
            *field = format!("{:02}:{:02}:{:02}", hr, mn, sc);
        } else if up == "TIMER" {
            if let Some(el) = elapsed_secs {
                *field = format!("{:.3}", el);
            } else {
                *field = "0.000".into();
            }
        }
    }
    let nums: Vec<Option<f64>> = raw.iter().map(|c| parse_plx_number(c)).collect();
    (raw, nums)
}

fn strip_ci_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&s[prefix.len()..])
    } else {
        None
    }
}

pub fn parse_plx_line(line: &str) -> Option<PlxEvent> {
    parse_plx_line_with_elapsed(line, None, false)
}

pub fn parse_plx_line_with_elapsed(
    line: &str,
    elapsed_secs: Option<f64>,
    allow_plain_header: bool,
) -> Option<PlxEvent> {
    let s = line.trim();
    if s.is_empty() {
        return None;
    }
    let upper = s.to_ascii_uppercase();

    if upper == "CLEARSHEET" {
        return Some(PlxEvent::ClearSheet);
    }
    if upper == "CLEARDATA" {
        return Some(PlxEvent::ClearData);
    }
    if upper == "RESETTIMER" {
        return Some(PlxEvent::ResetTimer);
    }
    if upper == "PAUSELOGGING" {
        return Some(PlxEvent::PauseLogging);
    }
    if upper == "RESUMELOGGING" {
        return Some(PlxEvent::ResumeLogging);
    }
    if upper == "SAVEWORKBOOK" {
        return Some(PlxEvent::SaveWorkbook(None));
    }
    if let Some(rest) = strip_ci_prefix(s, "SAVEWORKBOOKAS,") {
        let name = rest.trim().to_string();
        return Some(PlxEvent::SaveWorkbook(if name.is_empty() { None } else { Some(name) }));
    }
    if upper == "BEEP" || upper == "DONE" || upper == "FORCEEXCELQUIT" || upper == "ROW,GET" {
        return Some(PlxEvent::Directive(upper));
    }
    if upper.starts_with("CUSTOMBOX")
        || upper.starts_with("CLEARRANGE,")
        || upper.starts_with("DOWNLOAD,")
        || upper.starts_with("GETRANDOM,")
        || upper.starts_with("USER")
        || upper.starts_with("CMD_")
    {
        return Some(PlxEvent::Directive(s.to_string()));
    }

    if let Some(rest) = strip_ci_prefix(s, "LABEL,") {
        let cols: Vec<String> = split_plx_fields(rest);
        if !cols.is_empty() {
            return Some(PlxEvent::Labels(cols));
        }
    }

    if let Some(rest) = strip_ci_prefix(s, "DATA,") {
        let parts = split_plx_fields(rest);
        let (raw, nums) = expand_plx_tokens(parts, elapsed_secs);
        return Some(PlxEvent::DataRow { raw, nums });
    }

    if let Some(rest) = strip_ci_prefix(s, "MSG,") {
        return Some(PlxEvent::Message(rest.trim().to_string()));
    }

    if let Some(rest) = strip_ci_prefix(s, "CELL,") {
        let parts = split_plx_fields(rest);
        if parts.first().map(|p| p.eq_ignore_ascii_case("SET")).unwrap_or(false) {
            // CELL,SET,ONSHEET,SheetName,Col,Row,Val  OR  CELL,SET,B2,Value
            if parts.get(1).map(|p| p.eq_ignore_ascii_case("ONSHEET")).unwrap_or(false) && parts.len() >= 6 {
                let sheet = parts[2].clone();
                let cell = format!("{}{}", parts[3], parts[4]);
                let value = parts[5..].join(",");
                return Some(PlxEvent::CellSet { sheet, cell, value });
            } else if parts.len() >= 3 {
                let cell = parts[1].clone();
                let value = parts[2..].join(",");
                return Some(PlxEvent::CellSet {
                    sheet: "Active".into(),
                    cell,
                    value,
                });
            }
        }
        return Some(PlxEvent::Directive(s.to_string()));
    }

    if upper.starts_with("ROW,") {
        return Some(PlxEvent::Directive(s.to_string()));
    }

    // Fallback for plain CSV / TSV / semicolon sensor streams without `DATA,` or `LABEL,` prefix
    if s.contains(',') || s.contains('\t') || s.contains(';') {
        let parts = split_plx_fields(s);
        let numeric_hits = parts.iter().filter(|c| parse_plx_number(c).is_some()).count();
        if numeric_hits >= 1 {
            let (raw, nums) = expand_plx_tokens(parts, elapsed_secs);
            return Some(PlxEvent::DataRow { raw, nums });
        }
        if allow_plain_header && parts.len() >= 2 && parts.iter().all(|p| !p.is_empty()) {
            return Some(PlxEvent::Labels(parts));
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_plx_daq_real_capture_format() {
        assert!(matches!(parse_plx_line("CLEARSHEET\r"), Some(PlxEvent::ClearSheet)));
        let hdr = parse_plx_line("LABEL,TANGGAL,WAKTU,S1,S2,S3,S4,S5,S6,S7,S8,Flow1,Flow2,Flow3,Flow4").unwrap();
        let mut ds = PlxDataset::new();
        if let PlxEvent::Labels(cols) = hdr {
            assert_eq!(cols.len(), 14);
            assert_eq!(cols[0], "TANGGAL");
            assert_eq!(cols[13], "Flow4");
            ds.set_headers(cols);
        } else {
            panic!("expected Labels");
        }

        let row = parse_plx_line("DATA,2025-04-17,0.50,0.157,0.000,0.172,0.000,0.113,0.000,0.113,0.000,0.00,0.00,0.00,0.00").unwrap();
        if let PlxEvent::DataRow { raw, nums } = row {
            assert_eq!(raw.len(), 14);
            assert_eq!(nums[0], None); // ISO date preserved as string
            assert!((nums[1].unwrap() - 0.50).abs() < 1e-6);
            assert!((nums[2].unwrap() - 0.157).abs() < 1e-6);
            ds.push_row(raw, nums);
        } else {
            panic!("expected DataRow");
        }
        assert_eq!(ds.rows.len(), 1);
        assert_eq!(ds.stats[2].count, 1);
    }

    #[test]
    fn test_plx_daq_v1_v2_full_protocol_compatibility() {
        let mut ds = PlxDataset::new();
        assert_eq!(ds.ingest_line("CLEARDATA"), IngestOutcome::ClearedData);
        assert_eq!(
            ds.ingest_line("LABEL,Date,Time,Timer,Temp,Volt"),
            IngestOutcome::LabelsUpdated
        );
        // RESETTIMER must NOT erase LABEL headers!
        assert_eq!(
            ds.ingest_line("RESETTIMER"),
            IngestOutcome::StatusUpdate("RESETTIMER".into())
        );
        assert_eq!(ds.headers.len(), 5);

        // Reserved tokens DATE, TIME, TIMER + negative float + AUTOSCROLL_20 stripped
        assert_eq!(
            ds.ingest_line("DATA,DATE,TIME,TIMER,-12.50,3.31e0,AUTOSCROLL_20"),
            IngestOutcome::RowLogged(0)
        );
        assert_eq!(ds.rows[0].len(), 5);
        assert_eq!(ds.rows[0][0].len(), 10); // YYYY-MM-DD
        assert_eq!(ds.rows[0][1].len(), 8);  // HH:MM:SS
        assert!(ds.num_rows[0][2].is_some()); // TIMER resolved as float seconds
        assert!((ds.num_rows[0][3].unwrap() + 12.50).abs() < 1e-6);
        assert!((ds.num_rows[0][4].unwrap() - 3.31).abs() < 1e-6);

        // CLEARDATA keeps headers but clears rows
        assert_eq!(ds.ingest_line("CLEARDATA"), IngestOutcome::ClearedData);
        assert_eq!(ds.headers.len(), 5);
        assert_eq!(ds.rows.len(), 0);

        // Control directives must NOT leak into rows via CSV fallback
        ds.ingest_line("CELL,SET,B2,Status: OK");
        ds.ingest_line("CELL,SET,ONSHEET,Summary,E,4,99");
        ds.ingest_line("ROW,SET,241");
        ds.ingest_line("ROW,SET,LATEST");
        ds.ingest_line("CELL,GET,E4");
        ds.ingest_line("CUSTOMBOX1,SET,0");
        ds.ingest_line("BEEP");
        assert_eq!(ds.rows.len(), 0);
        assert_eq!(ds.custom_cells.len(), 2);

        // PAUSELOGGING / RESUMELOGGING
        ds.ingest_line("PAUSELOGGING");
        assert_eq!(
            ds.ingest_line("DATA,DATE,TIME,TIMER,25.0,5.0"),
            IngestOutcome::PausedSkip
        );
        assert_eq!(ds.rows.len(), 0);
        ds.ingest_line("RESUMELOGGING");
        assert_eq!(
            ds.ingest_line("DATA,DATE,TIME,TIMER,25.0,5.0"),
            IngestOutcome::RowLogged(0)
        );
        assert_eq!(ds.rows.len(), 1);

        // Plain CSV stream (no LABEL/DATA keywords)
        let mut csv_ds = PlxDataset::new();
        assert_eq!(csv_ds.ingest_line("Temp;Hum;Press"), IngestOutcome::LabelsUpdated);
        assert_eq!(csv_ds.ingest_line("-4.5;62.1;1013.25"), IngestOutcome::RowLogged(0));
        assert_eq!(csv_ds.headers, vec!["Temp", "Hum", "Press"]);
        assert!((csv_ds.num_rows[0][0].unwrap() + 4.5).abs() < 1e-6);
    }
}
