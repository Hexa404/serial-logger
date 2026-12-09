use fontdue::{Font, FontSettings};
use image::{ImageBuffer, Rgba};
use plx_core::parser::{parse_plx_line, IngestOutcome, PlxDataset, PlxEvent};
use plx_core::serial::{list_ports, SerialHandle};
use plx_core::storage::{export_to_xlsx, load_csv_into_dataset, local_timestamp_tag, CsvRecorder};
use plx_core::sync::{list_local_logs, start_sync_server, RemoteFileInfo, SYNC_DEFAULT_PORT};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

const W: usize = 512;
const H: usize = 288;

static FONT_REG_BYTES: &[u8] = include_bytes!("../../../assets/fonts/DejaVuSansMono.ttf");
static FONT_BOLD_BYTES: &[u8] = include_bytes!("../../../assets/fonts/DejaVuSansMono-Bold.ttf");

// BGRA colors
const BG: [u8; 4] = [24, 18, 15, 255];         // #0F1218
const PANEL: [u8; 4] = [38, 28, 22, 255];      // #161C26
const CARD: [u8; 4] = [50, 36, 28, 255];       // #1C2432
const BORDER: [u8; 4] = [78, 56, 44, 255];     // #2C384E
const FG: [u8; 4] = [245, 236, 228, 255];      // #E4ECF5
const MUTED: [u8; 4] = [168, 146, 128, 255];   // #8092A8
const ACCENT: [u8; 4] = [248, 189, 56, 255];   // #38BDF8
const GREEN: [u8; 4] = [128, 222, 74, 255];    // #4ADE80
const YELLOW: [u8; 4] = [21, 204, 250, 255];   // #FACC15
const RED: [u8; 4] = [113, 113, 248, 255];     // #F87171
const PURPLE: [u8; 4] = [252, 132, 192, 255];  // #C084FC
const ORANGE: [u8; 4] = [60, 146, 251, 255];   // #FB923C
const TEAL: [u8; 4] = [191, 212, 45, 255];     // #2DD4BF
const PINK: [u8; 4] = [182, 114, 244, 255];    // #F472B6

const CH_COLORS: [[u8; 4]; 8] = [ACCENT, GREEN, YELLOW, RED, PURPLE, ORANGE, TEAL, PINK];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Live = 0,
    Chart = 1,
    Files = 2,
    Menu = 3,
}

impl Tab {
    fn next(self) -> Self {
        match self {
            Tab::Live => Tab::Chart,
            Tab::Chart => Tab::Files,
            Tab::Files => Tab::Menu,
            Tab::Menu => Tab::Live,
        }
    }
    fn prev(self) -> Self {
        match self {
            Tab::Live => Tab::Menu,
            Tab::Chart => Tab::Live,
            Tab::Files => Tab::Chart,
            Tab::Menu => Tab::Files,
        }
    }
}

struct GlyphCache {
    reg: Font,
    bold: Font,
    cache: HashMap<(bool, u16, char), (fontdue::Metrics, Vec<u8>)>,
}

impl GlyphCache {
    fn new() -> Self {
        let reg = Font::from_bytes(FONT_REG_BYTES, FontSettings::default()).expect("font reg");
        let bold = Font::from_bytes(FONT_BOLD_BYTES, FontSettings::default()).expect("font bold");
        Self {
            reg,
            bold,
            cache: HashMap::with_capacity(512),
        }
    }

    fn get(&mut self, bold: bool, size: u16, ch: char) -> &(fontdue::Metrics, Vec<u8>) {
        self.cache.entry((bold, size, ch)).or_insert_with(|| {
            let f = if bold { &self.bold } else { &self.reg };
            f.rasterize(ch, size as f32)
        })
    }
}

struct Canvas {
    buf: Vec<u8>,
}

impl Canvas {
    fn new() -> Self {
        Self {
            buf: vec![0u8; W * H * 4],
        }
    }

    fn clear(&mut self, c: [u8; 4]) {
        for px in self.buf.chunks_exact_mut(4) {
            px.copy_from_slice(&c);
        }
    }

    #[inline]
    fn set_px(&mut self, x: i32, y: i32, c: [u8; 4]) {
        if x < 0 || y < 0 || x >= W as i32 || y >= H as i32 {
            return;
        }
        let idx = (y as usize * W + x as usize) * 4;
        self.buf[idx..idx + 4].copy_from_slice(&c);
    }

    #[inline]
    fn blend_px(&mut self, x: i32, y: i32, c: [u8; 4], alpha: u8) {
        if alpha == 0 || x < 0 || y < 0 || x >= W as i32 || y >= H as i32 {
            return;
        }
        let idx = (y as usize * W + x as usize) * 4;
        if alpha == 255 {
            self.buf[idx..idx + 4].copy_from_slice(&c);
            return;
        }
        let a = alpha as u16;
        let inv = 255 - a;
        self.buf[idx] = ((c[0] as u16 * a + self.buf[idx] as u16 * inv) / 255) as u8;
        self.buf[idx + 1] = ((c[1] as u16 * a + self.buf[idx + 1] as u16 * inv) / 255) as u8;
        self.buf[idx + 2] = ((c[2] as u16 * a + self.buf[idx + 2] as u16 * inv) / 255) as u8;
        self.buf[idx + 3] = 255;
    }

    fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: [u8; 4]) {
        let x0 = x.max(0);
        let y0 = y.max(0);
        let x1 = (x + w).min(W as i32);
        let y1 = (y + h).min(H as i32);
        for py in y0..y1 {
            let row_off = py as usize * W * 4;
            for px in x0..x1 {
                let idx = row_off + px as usize * 4;
                self.buf[idx..idx + 4].copy_from_slice(&c);
            }
        }
    }

    fn draw_rect(&mut self, x: i32, y: i32, w: i32, h: i32, c: [u8; 4]) {
        if w <= 0 || h <= 0 {
            return;
        }
        self.fill_rect(x, y, w, 1, c);
        self.fill_rect(x, y + h - 1, w, 1, c);
        self.fill_rect(x, y, 1, h, c);
        self.fill_rect(x + w - 1, y, 1, h, c);
    }

    fn draw_line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, c: [u8; 4]) {
        let mut x = x0;
        let mut y = y0;
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            self.set_px(x, y, c);
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    fn draw_text(
        &mut self,
        gc: &mut GlyphCache,
        x: i32,
        y: i32,
        size: u16,
        bold: bool,
        c: [u8; 4],
        text: &str,
    ) {
        let baseline = y + size as i32;
        let mut cx = x;
        for ch in text.chars() {
            let (metrics, bitmap) = gc.get(bold, size, ch);
            let gx = cx + metrics.xmin;
            let gy = baseline - metrics.height as i32 - metrics.ymin;
            for row in 0..metrics.height {
                for col in 0..metrics.width {
                    let cov = bitmap[row * metrics.width + col];
                    if cov > 16 {
                        self.blend_px(gx + col as i32, gy + row as i32, c, cov);
                    }
                }
            }
            cx += metrics.advance_width.round() as i32;
            if cx >= W as i32 {
                break;
            }
        }
    }

    fn export_png(&self, path: &Path) -> Result<(), String> {
        let mut rgba = vec![0u8; W * H * 4];
        for (i, px) in self.buf.chunks_exact(4).enumerate() {
            let off = i * 4;
            rgba[off] = px[2];     // R
            rgba[off + 1] = px[1]; // G
            rgba[off + 2] = px[0]; // B
            rgba[off + 3] = 255;
        }
        let img: ImageBuffer<Rgba<u8>, Vec<u8>> =
            ImageBuffer::from_raw(W as u32, H as u32, rgba).ok_or("buffer error")?;
        img.save(path).map_err(|e| format!("PNG save error: {}", e))
    }
}

enum SerialMsg {
    Line(String),
    Status(String),
    Disconnected,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
enum Btn {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    L1,
    R1,
    Start,
    Select,
    Menu,
}

#[cfg(unix)]
mod hw {
    use super::Btn;
    use std::ffi::{c_void, CString};
    use std::fs::{File, OpenOptions};
    use std::io::{Read, Write};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;
    use std::path::Path;
    use std::ptr;

    #[repr(C)]
    struct VcRect {
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    }

    #[repr(C)]
    struct DispmanxAlpha {
        flags: u32,
        opacity: u32,
        mask: u32,
    }

    #[repr(C)]
    struct DispmanxModeInfo {
        width: i32,
        height: i32,
        transform: i32,
        input_format: i32,
        display_num: u32,
    }

    struct DispmanxOut {
        lib: *mut c_void,
        display: u32,
        resource: u32,
        element: u32,
        fn_res_write: unsafe extern "C" fn(u32, i32, i32, *const c_void, *const VcRect) -> i32,
        fn_res_del: unsafe extern "C" fn(u32) -> i32,
        fn_upd_start: unsafe extern "C" fn(i32) -> u32,
        fn_elem_mod: unsafe extern "C" fn(u32, u32, *const VcRect) -> i32,
        fn_elem_rem: unsafe extern "C" fn(u32, u32) -> i32,
        fn_upd_sync: unsafe extern "C" fn(u32) -> i32,
        fn_disp_close: unsafe extern "C" fn(u32) -> i32,
    }

    impl DispmanxOut {
        unsafe fn sym<T: Copy>(lib: *mut c_void, name: &[u8]) -> Option<T> {
            let p = libc::dlsym(lib, name.as_ptr() as *const libc::c_char);
            if p.is_null() {
                None
            } else {
                Some(std::mem::transmute_copy(&p))
            }
        }

        fn open() -> Option<Self> {
            unsafe {
                let lib_path = CString::new("/opt/vc/lib/libbcm_host.so").ok()?;
                let mut lib = libc::dlopen(lib_path.as_ptr(), libc::RTLD_LAZY);
                if lib.is_null() {
                    let fallback = CString::new("libbcm_host.so").ok()?;
                    lib = libc::dlopen(fallback.as_ptr(), libc::RTLD_LAZY);
                }
                if lib.is_null() {
                    return None;
                }
                let fn_init: unsafe extern "C" fn() = Self::sym(lib, b"bcm_host_init\0")?;
                let fn_disp_open: unsafe extern "C" fn(u32) -> u32 = Self::sym(lib, b"vc_dispmanx_display_open\0")?;
                let fn_disp_info: unsafe extern "C" fn(u32, *mut DispmanxModeInfo) -> i32 = Self::sym(lib, b"vc_dispmanx_display_get_info\0")?;
                let fn_res_create: unsafe extern "C" fn(i32, u32, u32, *mut u32) -> u32 = Self::sym(lib, b"vc_dispmanx_resource_create\0")?;
                let fn_res_write: unsafe extern "C" fn(u32, i32, i32, *const c_void, *const VcRect) -> i32 = Self::sym(lib, b"vc_dispmanx_resource_write_data\0")?;
                let fn_res_del: unsafe extern "C" fn(u32) -> i32 = Self::sym(lib, b"vc_dispmanx_resource_delete\0")?;
                let fn_upd_start: unsafe extern "C" fn(i32) -> u32 = Self::sym(lib, b"vc_dispmanx_update_start\0")?;
                let fn_elem_add: unsafe extern "C" fn(
                    u32, u32, i32, *const VcRect, u32, *const VcRect, u32, *const DispmanxAlpha, *const c_void, i32
                ) -> u32 = Self::sym(lib, b"vc_dispmanx_element_add\0")?;
                let fn_elem_mod: unsafe extern "C" fn(u32, u32, *const VcRect) -> i32 = Self::sym(lib, b"vc_dispmanx_element_modified\0")?;
                let fn_elem_rem: unsafe extern "C" fn(u32, u32) -> i32 = Self::sym(lib, b"vc_dispmanx_element_remove\0")?;
                let fn_upd_sync: unsafe extern "C" fn(u32) -> i32 = Self::sym(lib, b"vc_dispmanx_update_submit_sync\0")?;
                let fn_disp_close: unsafe extern "C" fn(u32) -> i32 = Self::sym(lib, b"vc_dispmanx_display_close\0")?;

                fn_init();
                let display = fn_disp_open(0);
                if display == 0 {
                    libc::dlclose(lib);
                    return None;
                }
                let mut info = DispmanxModeInfo {
                    width: 720,
                    height: 576,
                    transform: 0,
                    input_format: 0,
                    display_num: 0,
                };
                if fn_disp_info(display, &mut info) != 0 || info.width <= 0 || info.height <= 0 {
                    info.width = 720;
                    info.height = 576;
                }
                let mut native_h = 0u32;
                let resource = fn_res_create(44, super::W as u32, super::H as u32, &mut native_h);
                if resource == 0 {
                    fn_disp_close(display);
                    libc::dlclose(lib);
                    return None;
                }
                let dst_rect = {
                    let p = std::env::var_os("HOME")
                        .map(std::path::PathBuf::from)
                        .unwrap_or_else(|| std::path::PathBuf::from("/home/pi"))
                        .join(".config/hexadeck/display.json");
                    if let Ok(raw) = std::fs::read_to_string(&p) {
                        let pick_i32 = |k: &str| -> Option<i32> {
                            let pat = format!("\"{}\"", k);
                            let idx = raw.find(&pat)?;
                            let after = raw[idx + pat.len()..].split(':').nth(1)?;
                            let tok: String = after.trim().chars().take_while(|c| *c == '-' || c.is_ascii_digit()).collect();
                            tok.parse().ok()
                        };
                        if raw.contains("\"full_pal\"") {
                            VcRect { x: -32, y: -18, width: 720, height: 576 }
                        } else if raw.contains("\"custom\"") {
                            VcRect {
                                x: pick_i32("offset_x").unwrap_or(0),
                                y: pick_i32("offset_y").unwrap_or(0),
                                width: pick_i32("width").filter(|&v| v > 0).unwrap_or(info.width),
                                height: pick_i32("height").filter(|&v| v > 0).unwrap_or(info.height),
                            }
                        } else {
                            VcRect { x: 0, y: 0, width: info.width, height: info.height }
                        }
                    } else {
                        VcRect { x: 0, y: 0, width: info.width, height: info.height }
                    }
                };
                let src_rect = VcRect { x: 0, y: 0, width: (super::W as i32) << 16, height: (super::H as i32) << 16 };
                let alpha = DispmanxAlpha { flags: 1, opacity: 255, mask: 0 };
                let upd = fn_upd_start(0);
                let element = fn_elem_add(upd, display, 10, &dst_rect, resource, &src_rect, 0, &alpha, ptr::null(), 0);
                fn_upd_sync(upd);
                if element == 0 {
                    fn_res_del(resource);
                    fn_disp_close(display);
                    libc::dlclose(lib);
                    return None;
                }
                Some(Self {
                    lib,
                    display,
                    resource,
                    element,
                    fn_res_write,
                    fn_res_del,
                    fn_upd_start,
                    fn_elem_mod,
                    fn_elem_rem,
                    fn_upd_sync,
                    fn_disp_close,
                })
            }
        }

        fn present(&mut self, bgra: &[u8]) {
            let rect = VcRect { x: 0, y: 0, width: super::W as i32, height: super::H as i32 };
            unsafe {
                (self.fn_res_write)(self.resource, 44, (super::W * 4) as i32, bgra.as_ptr() as *const c_void, &rect);
                let upd = (self.fn_upd_start)(0);
                (self.fn_elem_mod)(upd, self.element, &rect);
                (self.fn_upd_sync)(upd);
            }
        }
    }

    impl Drop for DispmanxOut {
        fn drop(&mut self) {
            unsafe {
                let upd = (self.fn_upd_start)(0);
                (self.fn_elem_rem)(upd, self.element);
                (self.fn_upd_sync)(upd);
                (self.fn_res_del)(self.resource);
                (self.fn_disp_close)(self.display);
                libc::dlclose(self.lib);
            }
        }
    }

    pub enum Framebuffer {
        Dispmanx(DispmanxOut),
        Fb0 {
            file: File,
            is_16bpp: bool,
            stride: usize,
            w: usize,
            h: usize,
            scratch16: Vec<u8>,
        },
    }

    impl Framebuffer {
        pub fn open() -> Option<Self> {
            if let Some(dx) = DispmanxOut::open() {
                return Some(Framebuffer::Dispmanx(dx));
            }
            let file = OpenOptions::new().read(true).write(true).open("/dev/fb0").ok()?;
            let vinfo = std::fs::read_to_string("/sys/class/graphics/fb0/virtual_size").ok();
            let bpp = std::fs::read_to_string("/sys/class/graphics/fb0/bits_per_pixel")
                .ok()
                .and_then(|s| s.trim().parse::<usize>().ok())
                .unwrap_or(32);
            let stride = std::fs::read_to_string("/sys/class/graphics/fb0/stride")
                .ok()
                .and_then(|s| s.trim().parse::<usize>().ok())
                .unwrap_or(512 * (bpp / 8));
            let (w, h) = vinfo
                .and_then(|s| {
                    let mut p = s.trim().split(',');
                    Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?))
                })
                .unwrap_or((512, 288));
            Some(Framebuffer::Fb0 {
                file,
                is_16bpp: bpp == 16,
                stride,
                w,
                h,
                scratch16: vec![0u8; w * h * 2],
            })
        }

        pub fn present(&mut self, bgra: &[u8]) {
            use std::io::{Seek, SeekFrom};
            match self {
                Framebuffer::Dispmanx(dx) => dx.present(bgra),
                Framebuffer::Fb0 {
                    file,
                    is_16bpp,
                    stride,
                    w,
                    h,
                    scratch16,
                } => {
                    if file.seek(SeekFrom::Start(0)).is_err() {
                        return;
                    }
                    if !*is_16bpp && *stride == *w * 4 && *w == super::W && *h == super::H {
                        let _ = file.write_all(bgra);
                    } else if *is_16bpp {
                        let copy_w = (*w).min(super::W);
                        let copy_h = (*h).min(super::H);
                        scratch16.resize(*stride * *h, 0);
                        for y in 0..copy_h {
                            for x in 0..copy_w {
                                let s = (y * super::W + x) * 4;
                                let b = (bgra[s] >> 3) as u16;
                                let g = (bgra[s + 1] >> 2) as u16;
                                let r = (bgra[s + 2] >> 3) as u16;
                                let rgb565 = (r << 11) | (g << 5) | b;
                                let d = y * *stride + x * 2;
                                scratch16[d..d + 2].copy_from_slice(&rgb565.to_le_bytes());
                            }
                        }
                        let _ = file.write_all(scratch16);
                    } else {
                        let copy_w = (*w).min(super::W);
                        let copy_h = (*h).min(super::H);
                        let mut line_buf = vec![0u8; *stride];
                        for y in 0..copy_h {
                            let s = y * super::W * 4;
                            line_buf[..copy_w * 4].copy_from_slice(&bgra[s..s + copy_w * 4]);
                            let _ = file.write_all(&line_buf);
                        }
                    }
                }
            }
        }
    }

    const EVIOCGRAB: libc::c_ulong = 0x40044590;

    pub struct EvdevReader {
        files: Vec<File>,
        select_down: bool,
        start_down: bool,
    }

    impl EvdevReader {
        pub fn open_all() -> Self {
            let mut files = Vec::new();
            for idx in 0..16 {
                let p = format!("/dev/input/event{}", idx);
                if Path::new(&p).exists() {
                    if let Ok(f) = OpenOptions::new()
                        .read(true)
                        .custom_flags(libc::O_NONBLOCK)
                        .open(&p)
                    {
                        unsafe {
                            libc::ioctl(f.as_raw_fd(), EVIOCGRAB, 1 as libc::c_int);
                        }
                        files.push(f);
                    }
                }
            }
            Self {
                files,
                select_down: false,
                start_down: false,
            }
        }

        pub fn poll(&mut self) -> (Vec<Btn>, bool) {
            let mut btns = Vec::new();
            let mut buf = [0u8; 16 * 16]; // 16-byte input_event on 32-bit ARMv7!
            for f in &mut self.files {
                while let Ok(n) = f.read(&mut buf) {
                    if n < 16 {
                        break;
                    }
                    for ev in buf[..n].chunks_exact(16) {
                        let ev_type = u16::from_le_bytes([ev[8], ev[9]]);
                        let code = u16::from_le_bytes([ev[10], ev[11]]);
                        let val = i32::from_le_bytes([ev[12], ev[13], ev[14], ev[15]]);
                        if ev_type != 1 {
                            continue;
                        }
                        if code == 54 {
                            self.select_down = val > 0;
                        } else if code == 28 {
                            self.start_down = val > 0;
                        }
                        if val == 1 || val == 2 {
                            let b = match code {
                                103 => Some(Btn::Up),
                                108 => Some(Btn::Down),
                                105 => Some(Btn::Left),
                                106 => Some(Btn::Right),
                                44 if val == 1 => Some(Btn::A),
                                45 if val == 1 => Some(Btn::B),
                                30 if val == 1 => Some(Btn::X),
                                31 if val == 1 => Some(Btn::Y),
                                16 if val == 1 => Some(Btn::L1),
                                17 if val == 1 => Some(Btn::R1),
                                28 if val == 1 => Some(Btn::Start),
                                54 if val == 1 => Some(Btn::Select),
                                1 | 56 if val == 1 => Some(Btn::Menu),
                                _ => None,
                            };
                            if let Some(btn) = b {
                                btns.push(btn);
                            }
                        }
                    }
                }
            }
            let exit_combo = self.select_down && self.start_down;
            (btns, exit_combo)
        }
    }

    impl Drop for EvdevReader {
        fn drop(&mut self) {
            for f in &self.files {
                unsafe {
                    libc::ioctl(f.as_raw_fd(), EVIOCGRAB, 0 as libc::c_int);
                }
            }
            unsafe {
                libc::tcflush(0, libc::TCIFLUSH);
            }
        }
    }

    pub fn local_ip_hint() -> String {
        if let Ok(out) = std::process::Command::new("hostname").arg("-I").output() {
            let s = String::from_utf8_lossy(&out.stdout);
            if let Some(ip) = s.split_whitespace().next() {
                return ip.to_string();
            }
        }
        "0.0.0.0".into()
    }
}

#[cfg(not(unix))]
mod hw {
    use super::Btn;
    pub struct Framebuffer;
    impl Framebuffer {
        pub fn open() -> Option<Self> {
            None
        }
        pub fn present(&mut self, _bgra: &[u8]) {}
    }
    pub struct EvdevReader;
    impl EvdevReader {
        pub fn open_all() -> Self {
            Self
        }
        pub fn poll(&mut self) -> (Vec<Btn>, bool) {
            (Vec::new(), false)
        }
    }
    pub fn local_ip_hint() -> String {
        "192.168.19.19".into()
    }
}

const BAUD_CHOICES: [u32; 5] = [9600, 19200, 38400, 57600, 115200];
const ZOOM_WINDOWS: [usize; 4] = [100, 300, 1000, 0];

struct PiApp {
    tab: Tab,
    dataset: PlxDataset,
    recorder: CsvRecorder,
    logs_dir: PathBuf,
    ports: Vec<String>,
    port_idx: usize,
    baud_idx: usize,
    reset_on_connect: bool,
    connected: bool,
    status: String,
    ip_hint: String,
    rx_serial: Option<Receiver<SerialMsg>>,
    stop_flag: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    rx_samples_hz: f64,
    last_hz_rows: usize,
    last_hz_tick: Instant,

    // UI cursors
    live_scroll: usize,
    chart_selected: usize,
    chart_visible: Vec<bool>,
    chart_zoom_idx: usize,
    files: Vec<RemoteFileInfo>,
    file_sel: usize,
    menu_sel: usize,
    should_exit: bool,
}

impl PiApp {
    fn new(logs_dir: PathBuf) -> Self {
        let mut ports: Vec<String> = list_ports().into_iter().map(|p| p.name).collect();
        if ports.is_empty() {
            #[cfg(unix)]
            ports.push("/dev/ttyUSB0".into());
            #[cfg(not(unix))]
            ports.push("COM3".into());
        }
        let files = list_local_logs(&logs_dir);
        Self {
            tab: Tab::Live,
            dataset: PlxDataset::new(),
            recorder: CsvRecorder::new(),
            logs_dir,
            ports,
            port_idx: 0,
            baud_idx: 0,
            reset_on_connect: true,
            connected: false,
            status: "Siap. Tekan [A] Connect/Rec atau [L1/R1] Ganti Tab".into(),
            ip_hint: hw::local_ip_hint(),
            rx_serial: None,
            stop_flag: None,
            rx_samples_hz: 0.0,
            last_hz_rows: 0,
            last_hz_tick: Instant::now(),
            live_scroll: 0,
            chart_selected: 0,
            chart_visible: Vec::new(),
            chart_zoom_idx: 1,
            files,
            file_sel: 0,
            menu_sel: 0,
            should_exit: false,
        }
    }

    fn current_port(&self) -> &str {
        self.ports.get(self.port_idx).map(|s| s.as_str()).unwrap_or("/dev/ttyUSB0")
    }

    fn current_baud(&self) -> u32 {
        BAUD_CHOICES[self.baud_idx]
    }

    fn refresh_ports(&mut self) {
        let mut list: Vec<String> = list_ports().into_iter().map(|p| p.name).collect();
        if list.is_empty() {
            list.push("/dev/ttyUSB0".into());
        }
        self.ports = list;
        if self.port_idx >= self.ports.len() {
            self.port_idx = 0;
        }
    }

    fn refresh_files(&mut self) {
        self.files = list_local_logs(&self.logs_dir);
        if self.file_sel >= self.files.len() {
            self.file_sel = self.files.len().saturating_sub(1);
        }
    }

    fn toggle_connect(&mut self) {
        if self.connected {
            self.disconnect();
        } else {
            self.connect(self.reset_on_connect);
        }
    }

    fn connect(&mut self, pulse_dtr: bool) {
        self.disconnect();
        let port = self.current_port().to_string();
        let baud = self.current_baud();
        let (tx, rx): (Sender<SerialMsg>, Receiver<SerialMsg>) = mpsc::channel();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop2 = stop.clone();

        thread::spawn(move || {
            match SerialHandle::open(&port, baud, pulse_dtr) {
                Ok(mut sh) => {
                    let _ = tx.send(SerialMsg::Status(format!("Terhubung {} @ {}", port, baud)));
                    let mut buf = [0u8; 1024];
                    let mut acc = String::new();
                    while !stop2.load(std::sync::atomic::Ordering::Relaxed) {
                        match sh.read_chunk(&mut buf) {
                            Ok(n) if n > 0 => {
                                let chunk = String::from_utf8_lossy(&buf[..n]);
                                acc.push_str(&chunk);
                                while let Some(pos) = acc.find('\n') {
                                    let line = acc[..pos].trim_end_matches('\r').to_string();
                                    acc.drain(..=pos);
                                    if !line.is_empty() {
                                        let _ = tx.send(SerialMsg::Line(line));
                                    }
                                }
                            }
                            Ok(_) => thread::sleep(Duration::from_millis(5)),
                            Err(_) => {
                                let _ = tx.send(SerialMsg::Status("Koneksi serial terputus".into()));
                                break;
                            }
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(SerialMsg::Status(format!("Gagal buka {}: {}", port, e)));
                }
            }
            let _ = tx.send(SerialMsg::Disconnected);
        });

        self.rx_serial = Some(rx);
        self.stop_flag = Some(stop);
        self.connected = true;
    }

    fn disconnect(&mut self) {
        if let Some(s) = self.stop_flag.take() {
            s.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        self.rx_serial = None;
        self.connected = false;
        self.stop_recording();
    }

    fn toggle_recording(&mut self) {
        if self.recorder.is_active() {
            self.stop_recording();
        } else {
            let name = format!("pi_{}", local_timestamp_tag());
            match self.recorder.start(&self.logs_dir, &name, &self.dataset.headers) {
                Ok(p) => {
                    self.status = format!("Merekam -> {}", p.file_name().unwrap_or_default().to_string_lossy());
                }
                Err(e) => self.status = format!("Gagal rekam CSV: {}", e),
            }
        }
    }

    fn stop_recording(&mut self) {
        if let Some(p) = self.recorder.stop() {
            self.status = format!("Tersimpan {}", p.file_name().unwrap_or_default().to_string_lossy());
            self.refresh_files();
        }
    }

    fn sync_chart_cols(&mut self) {
        let num_cols = self.numeric_col_indices();
        if self.chart_visible.len() != num_cols.len() {
            let has_non_timer = num_cols.iter().any(|&c_idx| {
                self.dataset
                    .headers
                    .get(c_idx)
                    .map(|h| !h.eq_ignore_ascii_case("TIMER"))
                    .unwrap_or(false)
            });
            let mut picked = 0usize;
            self.chart_visible = num_cols
                .iter()
                .map(|&c_idx| {
                    let is_timer = has_non_timer
                        && self
                            .dataset
                            .headers
                            .get(c_idx)
                            .map(|h| h.eq_ignore_ascii_case("TIMER"))
                            .unwrap_or(false);
                    if !is_timer && picked < 4 {
                        picked += 1;
                        true
                    } else {
                        false
                    }
                })
                .collect();
        }
        if self.chart_selected >= num_cols.len() {
            self.chart_selected = num_cols.len().saturating_sub(1);
        }
    }

    fn numeric_col_indices(&self) -> Vec<usize> {
        let mut cols = Vec::new();
        for (i, h) in self.dataset.headers.iter().enumerate() {
            let up = h.to_ascii_uppercase();
            if matches!(up.as_str(), "TANGGAL" | "DATE" | "TIME" | "WAKTU") {
                continue;
            }
            if self.dataset.stats.get(i).map(|s| s.count).unwrap_or(0) > 0
                || self.dataset.rows.is_empty()
            {
                cols.push(i);
            }
        }
        cols
    }

    fn poll_serial(&mut self) {
        let mut lines = Vec::new();
        let mut disc = false;
        let mut st_msg = None;
        if let Some(ref rx) = self.rx_serial {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    SerialMsg::Line(l) => lines.push(l),
                    SerialMsg::Status(s) => st_msg = Some(s),
                    SerialMsg::Disconnected => disc = true,
                }
            }
        }
        if let Some(s) = st_msg {
            self.status = s;
        }
        if disc {
            self.connected = false;
            self.rx_serial = None;
        }
        for line in lines {
            match self.dataset.ingest_line(&line) {
                IngestOutcome::ClearedAll => {
                    self.chart_visible.clear();
                    self.status = "CLEARSHEET diterima".into();
                }
                IngestOutcome::ClearedData => {
                    self.status = "CLEARDATA diterima".into();
                }
                IngestOutcome::LabelsUpdated => {
                    self.sync_chart_cols();
                    if self.recorder.is_active() {
                        self.recorder.write_headers(&self.dataset.headers);
                    }
                }
                IngestOutcome::RowLogged(idx) => {
                    if self.recorder.is_active() {
                        if let Some(row) = self.dataset.rows.get(idx) {
                            self.recorder.write_row(&self.dataset.headers, row);
                        }
                    }
                }
                IngestOutcome::PausedSkip => {
                    self.status = "PAUSELOGGING aktif".into();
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
                        None => format!("pi_auto_{}.xlsx", stamp),
                    };
                    let out = self.logs_dir.join(fname);
                    if let Ok(n) = export_to_xlsx(&self.dataset, &out) {
                        self.status = format!("SAVEWORKBOOK OK ({} baris)", n);
                        self.refresh_files();
                    }
                }
                IngestOutcome::StatusUpdate(m) => {
                    self.status = m;
                }
                IngestOutcome::None => {}
            }
        }
        let elapsed = self.last_hz_tick.elapsed().as_secs_f64();
        if elapsed >= 1.0 {
            let diff = self.dataset.rows.len().saturating_sub(self.last_hz_rows);
            self.rx_samples_hz = diff as f64 / elapsed;
            self.last_hz_rows = self.dataset.rows.len();
            self.last_hz_tick = Instant::now();
        }
    }

    fn handle_btn(&mut self, b: Btn) {
        match b {
            Btn::L1 => {
                self.tab = self.tab.prev();
                if self.tab == Tab::Files {
                    self.refresh_files();
                }
            }
            Btn::R1 => {
                self.tab = self.tab.next();
                if self.tab == Tab::Files {
                    self.refresh_files();
                }
            }
            Btn::Start => {
                if !self.connected {
                    self.connect(self.reset_on_connect);
                }
                self.toggle_recording();
            }
            Btn::Menu => {
                self.tab = Tab::Menu;
            }
            _ => match self.tab {
                Tab::Live => self.handle_live_btn(b),
                Tab::Chart => self.handle_chart_btn(b),
                Tab::Files => self.handle_files_btn(b),
                Tab::Menu => self.handle_menu_btn(b),
            },
        }
    }

    fn handle_live_btn(&mut self, b: Btn) {
        match b {
            Btn::A => {
                if !self.connected {
                    self.connect(self.reset_on_connect);
                } else {
                    self.toggle_recording();
                }
            }
            Btn::X => self.connect(true), // DTR Reset Arduino
            Btn::Y => {
                self.dataset.clear();
                self.status = "Buffer dibersihkan".into();
            }
            Btn::B => self.disconnect(),
            Btn::Up => self.live_scroll = self.live_scroll.saturating_sub(1),
            Btn::Down => self.live_scroll += 1,
            _ => {}
        }
    }

    fn handle_chart_btn(&mut self, b: Btn) {
        self.sync_chart_cols();
        let n = self.chart_visible.len();
        match b {
            Btn::Up if n > 0 => {
                self.chart_selected = (self.chart_selected + n - 1) % n;
            }
            Btn::Down if n > 0 => {
                self.chart_selected = (self.chart_selected + 1) % n;
            }
            Btn::A if n > 0 => {
                self.chart_visible[self.chart_selected] = !self.chart_visible[self.chart_selected];
            }
            Btn::Left => {
                self.chart_zoom_idx = (self.chart_zoom_idx + ZOOM_WINDOWS.len() - 1) % ZOOM_WINDOWS.len();
            }
            Btn::Right => {
                self.chart_zoom_idx = (self.chart_zoom_idx + 1) % ZOOM_WINDOWS.len();
            }
            Btn::X => {
                for v in &mut self.chart_visible {
                    *v = true;
                }
            }
            Btn::Y => {
                for (i, v) in self.chart_visible.iter_mut().enumerate() {
                    *v = i == self.chart_selected;
                }
            }
            _ => {}
        }
    }

    fn handle_files_btn(&mut self, b: Btn) {
        match b {
            Btn::Up if !self.files.is_empty() => {
                self.file_sel = self.file_sel.saturating_sub(1);
            }
            Btn::Down if !self.files.is_empty() => {
                self.file_sel = (self.file_sel + 1).min(self.files.len() - 1);
            }
            Btn::Y => self.refresh_files(),
            Btn::A => {
                if let Some(f) = self.files.get(self.file_sel).cloned() {
                    if f.name.ends_with(".csv") {
                        let csv_p = self.logs_dir.join(&f.name);
                        let stem = csv_p
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "pi".into());
                        let xlsx_p = self
                            .logs_dir
                            .join(format!("{}_export_{}.xlsx", stem, local_timestamp_tag()));
                        match load_csv_into_dataset(&csv_p) {
                            Ok(ds) => match export_to_xlsx(&ds, &xlsx_p) {
                                Ok(rows) => {
                                    self.status = format!("XLSX OK: {} ({} baris)", xlsx_p.file_name().unwrap_or_default().to_string_lossy(), rows);
                                    self.refresh_files();
                                }
                                Err(e) => self.status = e,
                            },
                            Err(e) => self.status = e,
                        }
                    }
                }
            }
            Btn::X => {
                if let Some(f) = self.files.get(self.file_sel).cloned() {
                    if f.name.ends_with(".csv") {
                        let csv_p = self.logs_dir.join(&f.name);
                        if let Ok(ds) = load_csv_into_dataset(&csv_p) {
                            self.dataset = ds;
                            self.sync_chart_cols();
                            self.status = format!("Loaded {} ({} baris)", f.name, self.dataset.rows.len());
                            self.tab = Tab::Chart;
                        }
                    }
                }
            }
            _ => {}
        }
    }

    fn handle_menu_btn(&mut self, b: Btn) {
        const MENU_ITEMS: usize = 6;
        match b {
            Btn::Up => self.menu_sel = (self.menu_sel + MENU_ITEMS - 1) % MENU_ITEMS,
            Btn::Down => self.menu_sel = (self.menu_sel + 1) % MENU_ITEMS,
            Btn::Left | Btn::Right | Btn::A => {
                let fwd = b != Btn::Left;
                match self.menu_sel {
                    0 => {
                        self.refresh_ports();
                        if !self.ports.is_empty() {
                            self.port_idx = if fwd {
                                (self.port_idx + 1) % self.ports.len()
                            } else {
                                (self.port_idx + self.ports.len() - 1) % self.ports.len()
                            };
                        }
                    }
                    1 => {
                        self.baud_idx = if fwd {
                            (self.baud_idx + 1) % BAUD_CHOICES.len()
                        } else {
                            (self.baud_idx + BAUD_CHOICES.len() - 1) % BAUD_CHOICES.len()
                        };
                    }
                    2 => {
                        self.reset_on_connect = !self.reset_on_connect;
                    }
                    3 => {
                        if b == Btn::A {
                            let out = self
                                .logs_dir
                                .join(format!("pi_export_{}.xlsx", local_timestamp_tag()));
                            match export_to_xlsx(&self.dataset, &out) {
                                Ok(n) => {
                                    self.status = format!("Export OK ({} baris)", n);
                                    self.refresh_files();
                                }
                                Err(e) => self.status = e,
                            }
                        }
                    }
                    4 => {
                        if b == Btn::A {
                            self.toggle_connect();
                        }
                    }
                    5 => {
                        if b == Btn::A {
                            self.should_exit = true;
                        }
                    }
                    _ => {}
                }
            }
            Btn::B => self.tab = Tab::Live,
            _ => {}
        }
    }

    fn render(&mut self, cv: &mut Canvas, gc: &mut GlyphCache) {
        cv.clear(BG);

        // Top Bar (y: 0..24)
        cv.fill_rect(0, 0, W as i32, 24, PANEL);
        cv.fill_rect(0, 23, W as i32, 1, BORDER);

        let tabs = [("LIVE", Tab::Live), ("CHART", Tab::Chart), ("FILES", Tab::Files), ("MENU", Tab::Menu)];
        let mut tx = 6;
        for (label, t) in tabs {
            let active = self.tab == t;
            let bw = 54;
            if active {
                cv.fill_rect(tx, 3, bw, 18, ACCENT);
                cv.draw_text(gc, tx + 6, 5, 11, true, BG, label);
            } else {
                cv.fill_rect(tx, 3, bw, 18, CARD);
                cv.draw_rect(tx, 3, bw, 18, BORDER);
                cv.draw_text(gc, tx + 6, 5, 11, false, MUTED, label);
            }
            tx += bw + 4;
        }

        // Connection / Record badges on top-right
        let rec_txt = if self.recorder.is_active() { "REC" } else if self.connected { "ON" } else { "IDLE" };
        let rec_col = if self.recorder.is_active() { RED } else if self.connected { GREEN } else { MUTED };
        cv.fill_rect(246, 5, 6, 14, rec_col);
        cv.draw_text(gc, 256, 5, 11, true, rec_col, rec_txt);

        let info_str = format!(
            "{} | {} rows | {:.1}Hz",
            self.current_port().rsplit('/').next().unwrap_or(self.current_port()),
            self.dataset.rows.len(),
            self.rx_samples_hz
        );
        cv.draw_text(gc, 300, 6, 10, false, FG, &info_str);

        // Main Body (y: 26..266)
        match self.tab {
            Tab::Live => self.render_live(cv, gc),
            Tab::Chart => self.render_chart(cv, gc),
            Tab::Files => self.render_files(cv, gc),
            Tab::Menu => self.render_menu(cv, gc),
        }

        // Footer (y: 268..288)
        cv.fill_rect(0, 268, W as i32, 20, PANEL);
        cv.fill_rect(0, 268, W as i32, 1, BORDER);
        let hint = match self.tab {
            Tab::Live => "[A]Rec/Conn [X]ResetDTR [Y]Clear [B]Stop [L1/R1]Tab [SEL+STR]Exit",
            Tab::Chart => "[UP/DN]Ch [A]Toggle [L/R]Zoom [X]All [Y]Solo [L1/R1]Tab",
            Tab::Files => "[UP/DN]Sel [A]Export XLSX [X]Preview [Y]Refresh [L1/R1]Tab",
            Tab::Menu => "[UP/DN]Nav [L/R/A]Ubah/Pilih [B]Kembali [L1/R1]Tab",
        };
        cv.draw_text(gc, 6, 271, 9, false, MUTED, hint);
    }

    fn render_live(&self, cv: &mut Canvas, gc: &mut GlyphCache) {
        // Sub-status bar
        cv.fill_rect(6, 28, W as i32 - 12, 18, CARD);
        cv.draw_rect(6, 28, W as i32 - 12, 18, BORDER);
        let ts_latest = if let Some(last) = self.dataset.rows.last() {
            let c0 = last.first().map(|s| s.as_str()).unwrap_or("");
            let c1 = last.get(1).map(|s| s.as_str()).unwrap_or("");
            format!("{} {} | {}", c0, c1, self.status)
        } else {
            self.status.clone()
        };
        cv.draw_text(gc, 12, 31, 10, false, ACCENT, &ts_latest);

        if self.dataset.headers.is_empty() {
            cv.draw_text(gc, 18, 86, 13, true, FG, "Menunggu header PLX-DAQ...");
            cv.draw_text(gc, 18, 110, 10, false, MUTED, "Pastikan Arduino terhubung USB & tekan [A] atau [X] Reset DTR");
            cv.draw_text(gc, 18, 130, 10, false, TEAL, &format!("TCP Sync Server aktif di {}:{}", self.ip_hint, SYNC_DEFAULT_PORT));
            return;
        }

        // Sensor Grid: show all non-date/time columns dynamically (or all if total <= 4)
        let card_cols: Vec<usize> = self
            .dataset
            .headers
            .iter()
            .enumerate()
            .filter(|(_, h)| {
                let u = h.to_ascii_uppercase();
                self.dataset.headers.len() <= 4
                    || !matches!(u.as_str(), "TANGGAL" | "DATE" | "TIME" | "WAKTU")
            })
            .map(|(i, _)| i)
            .collect();
        let cards_per_page = 12;
        let max_scroll = card_cols.len().saturating_sub(cards_per_page);
        let offset = self.live_scroll.min(max_scroll);

        let cols = 3;
        let rows = 4;
        let cw = 162;
        let ch = 50;
        for slot in 0..(cols * rows) {
            let Some(&col_idx) = card_cols.get(offset + slot) else {
                break;
            };
            let gx = 6 + (slot % cols) as i32 * (cw + 7);
            let gy = 52 + (slot / cols) as i32 * (ch + 4);
            let color = CH_COLORS[(offset + slot) % CH_COLORS.len()];

            cv.fill_rect(gx, gy, cw, ch, CARD);
            cv.draw_rect(gx, gy, cw, ch, BORDER);
            cv.fill_rect(gx, gy, 3, ch, color);

            let hdr = &self.dataset.headers[col_idx];
            let val = self
                .dataset
                .rows
                .last()
                .and_then(|r| r.get(col_idx))
                .map(|s| s.as_str())
                .unwrap_or("-");

            cv.draw_text(gc, gx + 8, gy + 4, 10, true, MUTED, hdr);
            cv.draw_text(gc, gx + 8, gy + 18, 14, true, FG, val);

            if let Some(st) = self.dataset.stats.get(col_idx) {
                if st.count > 0 {
                    let mm = format!("{:.2}..{:.2}", st.min, st.max);
                    cv.draw_text(gc, gx + 8, gy + 36, 9, false, color, &mm);
                }
            }
        }
    }

    fn render_chart(&mut self, cv: &mut Canvas, gc: &mut GlyphCache) {
        self.sync_chart_cols();
        let num_cols = self.numeric_col_indices();

        // Left legend list (x: 6..126)
        cv.fill_rect(6, 28, 120, 236, PANEL);
        cv.draw_rect(6, 28, 120, 236, BORDER);
        let zoom_val = ZOOM_WINDOWS[self.chart_zoom_idx];
        let zoom_lbl = if zoom_val == 0 {
            "ALL".to_string()
        } else {
            format!("{}pt", zoom_val)
        };
        cv.draw_text(gc, 12, 32, 10, true, ACCENT, &format!("CHANNEL [{}]", zoom_lbl));

        let visible_rows = 12;
        let scroll_off = self.chart_selected.saturating_sub(visible_rows - 1);
        for slot in 0..visible_rows {
            let idx = scroll_off + slot;
            if idx >= num_cols.len() {
                break;
            }
            let c_idx = num_cols[idx];
            let ry = 48 + slot as i32 * 17;
            let sel = idx == self.chart_selected;
            let on = self.chart_visible.get(idx).copied().unwrap_or(false);
            if sel {
                cv.fill_rect(8, ry - 1, 116, 16, CARD);
                cv.draw_rect(8, ry - 1, 116, 16, ACCENT);
            }
            let color = CH_COLORS[idx % CH_COLORS.len()];
            if on {
                cv.fill_rect(12, ry + 3, 8, 8, color);
            } else {
                cv.draw_rect(12, ry + 3, 8, 8, MUTED);
            }
            let name = self.dataset.headers.get(c_idx).map(|s| s.as_str()).unwrap_or("?");
            let short = if name.len() > 8 { &name[..8] } else { name };
            let txt_col = if on { FG } else { MUTED };
            cv.draw_text(gc, 24, ry + 1, 10, sel, txt_col, short);
        }

        // Right Plot box (x: 132..506, y: 28..264)
        let px = 132;
        let py = 28;
        let pw = 374;
        let ph = 236;
        cv.fill_rect(px, py, pw, ph, PANEL);
        cv.draw_rect(px, py, pw, ph, BORDER);

        for g in 1..4 {
            let gy = py + (ph * g) / 4;
            cv.fill_rect(px + 1, gy, pw - 2, 1, [38, 28, 22, 255]);
        }

        let total = self.dataset.num_rows.len();
        if total < 2 {
            cv.draw_text(gc, px + 80, py + 108, 11, false, MUTED, "Belum ada cukup data grafik...");
            return;
        }
        let start = if zoom_val == 0 || total <= zoom_val {
            0
        } else {
            total - zoom_val
        };

        let mut ymin = f64::INFINITY;
        let mut ymax = f64::NEG_INFINITY;
        for (i, &c_idx) in num_cols.iter().enumerate() {
            if !self.chart_visible.get(i).copied().unwrap_or(false) {
                continue;
            }
            for r in &self.dataset.num_rows[start..] {
                if let Some(Some(v)) = r.get(c_idx) {
                    if *v < ymin {
                        ymin = *v;
                    }
                    if *v > ymax {
                        ymax = *v;
                    }
                }
            }
        }
        if !ymin.is_finite() || !ymax.is_finite() {
            cv.draw_text(gc, px + 70, py + 108, 11, false, MUTED, "Pilih minimal 1 channel [A]");
            return;
        }
        if (ymax - ymin).abs() < 1e-6 {
            ymin -= 1.0;
            ymax += 1.0;
        } else {
            let pad = (ymax - ymin) * 0.08;
            ymin -= pad;
            ymax += pad;
        }

        let span_y = ymax - ymin;
        let view_len = total - start;
        let plot_x0 = px + 6;
        let plot_w = pw - 12;
        let plot_y0 = py + 14;
        let plot_h = ph - 22;

        for (i, &c_idx) in num_cols.iter().enumerate() {
            if !self.chart_visible.get(i).copied().unwrap_or(false) {
                continue;
            }
            let color = CH_COLORS[i % CH_COLORS.len()];
            let step = (view_len / plot_w as usize).max(1);
            let mut prev: Option<(i32, i32)> = None;
            let mut idx = start;
            while idx < total {
                if let Some(Some(v)) = self.dataset.num_rows[idx].get(c_idx) {
                    let tx = plot_x0 + (((idx - start) as f64 / (view_len - 1).max(1) as f64) * plot_w as f64) as i32;
                    let norm = (*v - ymin) / span_y;
                    let ty = plot_y0 + plot_h - (norm * plot_h as f64) as i32;
                    if let Some((lx, ly)) = prev {
                        cv.draw_line(lx, ly, tx, ty, color);
                    }
                    prev = Some((tx, ty));
                }
                idx += step;
            }
            if let Some(Some(v)) = self.dataset.num_rows[total - 1].get(c_idx) {
                let norm = (*v - ymin) / span_y;
                let ty = plot_y0 + plot_h - (norm * plot_h as f64) as i32;
                if let Some((lx, ly)) = prev {
                    cv.draw_line(lx, ly, plot_x0 + plot_w, ty, color);
                }
            }
        }

        cv.draw_text(gc, px + 8, py + 3, 9, false, MUTED, &format!("MAX {:.3}", ymax));
        cv.draw_text(gc, px + 8, py + ph - 12, 9, false, MUTED, &format!("MIN {:.3}", ymin));
        cv.draw_text(gc, px + pw - 95, py + 3, 9, true, ACCENT, &format!("N={}", view_len));
    }

    fn render_files(&self, cv: &mut Canvas, gc: &mut GlyphCache) {
        cv.fill_rect(6, 28, W as i32 - 12, 24, CARD);
        cv.draw_rect(6, 28, W as i32 - 12, 24, BORDER);
        let header_sync = format!("TCP SYNC: {}:{} | {}", self.ip_hint, SYNC_DEFAULT_PORT, self.logs_dir.display());
        let header_trim: String = header_sync.chars().take(66).collect();
        cv.draw_text(gc, 12, 34, 10, true, TEAL, &header_trim);

        cv.fill_rect(6, 56, W as i32 - 12, 208, PANEL);
        cv.draw_rect(6, 56, W as i32 - 12, 208, BORDER);

        if self.files.is_empty() {
            cv.draw_text(gc, 20, 110, 11, false, MUTED, "Belum ada file log CSV/XLSX.");
            cv.draw_text(gc, 20, 132, 10, false, MUTED, &self.status);
            return;
        }

        let max_vis = 9;
        let off = self.file_sel.saturating_sub(max_vis - 1);
        for slot in 0..max_vis {
            let idx = off + slot;
            if idx >= self.files.len() {
                break;
            }
            let f = &self.files[idx];
            let ry = 62 + slot as i32 * 22;
            let sel = idx == self.file_sel;
            if sel {
                cv.fill_rect(10, ry, W as i32 - 20, 20, CARD);
                cv.draw_rect(10, ry, W as i32 - 20, 20, ACCENT);
            }
            let color = if f.name.ends_with(".xlsx") { GREEN } else { FG };
            cv.draw_text(gc, 16, ry + 4, 10, sel, color, &f.name);
            let meta = if f.name.ends_with(".xlsx") {
                format!("{:.1} KB | Excel", f.size_bytes as f64 / 1024.0)
            } else {
                format!("{:.1} KB | {} rows", f.size_bytes as f64 / 1024.0, f.rows_est)
            };
            cv.draw_text(gc, 350, ry + 4, 10, false, MUTED, &meta);
        }
    }

    fn render_menu(&self, cv: &mut Canvas, gc: &mut GlyphCache) {
        cv.fill_rect(6, 28, W as i32 - 12, 236, PANEL);
        cv.draw_rect(6, 28, W as i32 - 12, 236, BORDER);
        cv.draw_text(gc, 16, 36, 12, true, ACCENT, "PENGATURAN SERIAL LOGGER RASPI");

        let rows: [(&str, String); 6] = [
            ("Port Serial USB", self.current_port().to_string()),
            ("Baudrate", format!("{} bps", self.current_baud())),
            ("Auto-DTR Reset Arduino", if self.reset_on_connect { "ON".into() } else { "OFF".into() }),
            ("Ekspor Buffer -> .xlsx", format!("{} baris siap", self.dataset.rows.len())),
            ("Koneksi Serial", if self.connected { "PUTUSKAN".into() } else { "HUBUNGKAN".into() }),
            ("Keluar ke Launcher", "Exit App".into()),
        ];

        for (idx, (lbl, val)) in rows.iter().enumerate() {
            let ry = 64 + idx as i32 * 28;
            let sel = idx == self.menu_sel;
            if sel {
                cv.fill_rect(14, ry, W as i32 - 28, 24, CARD);
                cv.draw_rect(14, ry, W as i32 - 28, 24, ACCENT);
            }
            cv.draw_text(gc, 24, ry + 6, 11, sel, FG, lbl);
            let vcol = if idx == 4 && self.connected { GREEN } else if idx == 5 { RED } else { ACCENT };
            cv.draw_text(gc, 280, ry + 6, 11, true, vcol, val);
        }

        cv.draw_text(gc, 16, 242, 10, false, MUTED, &format!("Status: {}", self.status));
    }
}

fn populate_selftest_data(app: &mut PiApp, dir: &Path) {
    let lines = [
        "CLEARSHEET",
        "LABEL,TANGGAL,WAKTU,S1,S2,S3,S4,S5,S6,S7,S8,Flow1,Flow2,Flow3,Flow4",
    ];
    for l in lines {
        if let Some(PlxEvent::Labels(h)) = parse_plx_line(l) {
            app.dataset.set_headers(h);
        }
    }
    for i in 0..400 {
        let t = i as f64 * 0.1;
        let s1 = 0.16 + 0.04 * (t * 0.35).sin();
        let s2 = 0.05 + 0.03 * (t * 0.5).cos().abs();
        let s3 = 0.19 + 0.02 * (t * 0.25).sin();
        let f1 = if i > 120 { 1.45 + 0.2 * (t * 0.4).sin() } else { 0.0 };
        let line = format!(
            "DATA,2025-04-17,{:.2},{:.3},{:.3},{:.3},0.000,{:.3},0.000,{:.3},0.000,{:.2},0.00,0.12,0.00",
            t, s1, s2, s3, s1 * 0.72, s3 * 0.65, f1
        );
        if let Some(PlxEvent::DataRow { raw, nums }) = parse_plx_line(&line) {
            app.dataset.push_row(raw, nums);
        }
    }
    app.rx_samples_hz = 10.0;
    app.connected = true;
    app.status = "Terhubung /dev/ttyUSB0 @ 9600".into();
    app.sync_chart_cols();

    let csv_sample = dir.join("selftest_sample.csv");
    let mut rec = CsvRecorder::new();
    let _ = rec.start(dir, "selftest_sample", &app.dataset.headers);
    for r in &app.dataset.rows {
        rec.write_row(&app.dataset.headers, r);
    }
    let _ = rec.stop();
    let _ = export_to_xlsx(&app.dataset, &csv_sample.with_extension("xlsx"));
    app.logs_dir = dir.to_path_buf();
    app.refresh_files();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut logs_dir = PathBuf::from("/home/pi/serial_logs");
    let mut self_test_dir: Option<PathBuf> = None;
    let mut sync_only = false;

    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--logs-dir" if i + 1 < args.len() => {
                logs_dir = PathBuf::from(&args[i + 1]);
                i += 2;
            }
            "--self-test" => {
                let d = args.get(i + 1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("selftest_pi"));
                self_test_dir = Some(d);
                i += 2;
            }
            "--sync-only" => {
                sync_only = true;
                i += 1;
            }
            _ => i += 1,
        }
    }

    if let Some(out_dir) = self_test_dir {
        let _ = fs::create_dir_all(&out_dir);
        let mut gc = GlyphCache::new();
        let mut cv = Canvas::new();
        let mut app = PiApp::new(out_dir.clone());
        populate_selftest_data(&mut app, &out_dir);

        let views = [
            (Tab::Live, "pi_01_live.png"),
            (Tab::Chart, "pi_02_chart.png"),
            (Tab::Files, "pi_03_files.png"),
            (Tab::Menu, "pi_04_menu.png"),
        ];
        for (tab, fname) in views {
            app.tab = tab;
            app.render(&mut cv, &mut gc);
            let p = out_dir.join(fname);
            cv.export_png(&p).expect("png export");
            println!("SAVED: {}", p.display());
        }
        return;
    }

    // Start pure-Rust TCP Sync Server (:7878) in background
    start_sync_server(logs_dir.clone(), SYNC_DEFAULT_PORT);

    if sync_only {
        loop {
            thread::sleep(Duration::from_secs(60));
        }
    }

    let mut fb = hw::Framebuffer::open();
    let mut evdev = hw::EvdevReader::open_all();
    let mut gc = GlyphCache::new();
    let mut cv = Canvas::new();
    let mut app = PiApp::new(logs_dir);

    loop {
        let (btns, exit_combo) = evdev.poll();
        if exit_combo || app.should_exit {
            app.disconnect();
            break;
        }
        for b in btns {
            app.handle_btn(b);
        }
        app.poll_serial();
        app.render(&mut cv, &mut gc);
        if let Some(ref mut f) = fb {
            f.present(&cv.buf);
        }
        thread::sleep(Duration::from_millis(33));
    }
}
