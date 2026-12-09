use std::io;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct PortInfo {
    pub name: String,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Devices::Communication::*;
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::Storage::FileSystem::*;
    use windows_sys::Win32::System::Registry::*;

    pub fn list_ports() -> Vec<PortInfo> {
        let mut out = Vec::new();
        let subkey: Vec<u16> = OsStr::new("HARDWARE\\DEVICEMAP\\SERIALCOMM")
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mut hkey: HKEY = ptr::null_mut();
        let rc = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
        if rc == 0 {
            let mut idx = 0u32;
            loop {
                let mut name_buf = [0u16; 256];
                let mut name_len = name_buf.len() as u32;
                let mut data_buf = [0u8; 256];
                let mut data_len = data_buf.len() as u32;
                let mut typ = 0u32;
                let r = unsafe {
                    RegEnumValueW(
                        hkey,
                        idx,
                        name_buf.as_mut_ptr(),
                        &mut name_len,
                        ptr::null_mut(),
                        &mut typ,
                        data_buf.as_mut_ptr(),
                        &mut data_len,
                    )
                };
                if r != 0 {
                    break;
                }
                if typ == REG_SZ && data_len >= 2 {
                    let u16_slice: Vec<u16> = data_buf[..data_len as usize]
                        .chunks_exact(2)
                        .map(|c| u16::from_le_bytes([c[0], c[1]]))
                        .take_while(|&v| v != 0)
                        .collect();
                    let s = String::from_utf16_lossy(&u16_slice);
                    if !s.is_empty() {
                        out.push(PortInfo { name: s });
                    }
                }
                idx += 1;
            }
            unsafe { RegCloseKey(hkey) };
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub struct SerialHandle {
        handle: HANDLE,
    }

    unsafe impl Send for SerialHandle {}

    impl SerialHandle {
        pub fn open(port_name: &str, baud: u32, reset_dtr: bool) -> io::Result<Self> {
            let dev_path = if port_name.starts_with("\\\\.\\") {
                port_name.to_string()
            } else {
                format!("\\\\.\\{}", port_name)
            };
            let wide: Vec<u16> = OsStr::new(&dev_path).encode_wide().chain(Some(0)).collect();
            let handle = unsafe {
                CreateFileW(
                    wide.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    ptr::null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    ptr::null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }

            unsafe {
                SetupComm(handle, 16384, 4096);
                let mut dcb: DCB = std::mem::zeroed();
                dcb.DCBlength = std::mem::size_of::<DCB>() as u32;
                if GetCommState(handle, &mut dcb) == 0 {
                    CloseHandle(handle);
                    return Err(io::Error::last_os_error());
                }
                dcb.BaudRate = baud;
                dcb.ByteSize = 8;
                dcb.Parity = NOPARITY;
                dcb.StopBits = ONESTOPBIT;
                // Disable automatic flow-control override so manual DTR reset works cleanly
                dcb._bitfield = 0x0001; // fBinary=1, fDtrControl=DISABLE initially
                if SetCommState(handle, &dcb) == 0 {
                    CloseHandle(handle);
                    return Err(io::Error::last_os_error());
                }
                let timeouts = COMMTIMEOUTS {
                    ReadIntervalTimeout: 30,
                    ReadTotalTimeoutMultiplier: 0,
                    ReadTotalTimeoutConstant: 80,
                    WriteTotalTimeoutMultiplier: 0,
                    WriteTotalTimeoutConstant: 200,
                };
                SetCommTimeouts(handle, &timeouts);
            }

            let mut sh = Self { handle };
            if reset_dtr {
                sh.pulse_reset();
            } else {
                unsafe {
                    EscapeCommFunction(sh.handle, SETDTR);
                    EscapeCommFunction(sh.handle, SETRTS);
                }
            }
            Ok(sh)
        }

        pub fn pulse_reset(&mut self) {
            unsafe {
                EscapeCommFunction(self.handle, CLRDTR);
                EscapeCommFunction(self.handle, CLRRTS);
                std::thread::sleep(Duration::from_millis(150));
                PurgeComm(self.handle, PURGE_RXCLEAR | PURGE_TXCLEAR);
                EscapeCommFunction(self.handle, SETDTR);
                EscapeCommFunction(self.handle, SETRTS);
            }
        }

        pub fn read_chunk(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut n = 0u32;
            let ok = unsafe { ReadFile(self.handle, buf.as_mut_ptr(), buf.len() as u32, &mut n, ptr::null_mut()) };
            if ok == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(n as usize)
            }
        }
    }

    impl Drop for SerialHandle {
        fn drop(&mut self) {
            unsafe {
                if self.handle != INVALID_HANDLE_VALUE {
                    CloseHandle(self.handle);
                }
            }
        }
    }
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::ffi::CString;
    use std::fs;
    use std::os::unix::io::RawFd;

    pub fn list_ports() -> Vec<PortInfo> {
        let mut out = Vec::new();
        if let Ok(rd) = fs::read_dir("/dev") {
            for ent in rd.flatten() {
                let name = ent.file_name().to_string_lossy().into_owned();
                if name.starts_with("ttyUSB") || name.starts_with("ttyACM") {
                    out.push(PortInfo {
                        name: format!("/dev/{}", name),
                    });
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub struct SerialHandle {
        fd: RawFd,
    }

    impl SerialHandle {
        pub fn open(port_name: &str, baud: u32, reset_dtr: bool) -> io::Result<Self> {
            let _ = std::process::Command::new("stty")
                .args([
                    "-F",
                    port_name,
                    &baud.to_string(),
                    "raw",
                    "clocal",
                    "-echo",
                    "-echoe",
                    "-echok",
                    "min",
                    "0",
                    "time",
                    "1",
                ])
                .status();

            let cpath = CString::new(port_name).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "bad path"))?;
            let fd = unsafe { libc::open(cpath.as_ptr(), libc::O_RDWR | libc::O_NOCTTY) };
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let mut tio: libc::termios = unsafe { std::mem::zeroed() };
            if unsafe { libc::tcgetattr(fd, &mut tio) } == 0 {
                unsafe { libc::cfmakeraw(&mut tio) };
                tio.c_cflag |= libc::CLOCAL | libc::CREAD;
                let spd = match baud {
                    9600 => libc::B9600,
                    19200 => libc::B19200,
                    38400 => libc::B38400,
                    57600 => libc::B57600,
                    115200 => libc::B115200,
                    _ => libc::B9600,
                };
                unsafe {
                    libc::cfsetispeed(&mut tio, spd);
                    libc::cfsetospeed(&mut tio, spd);
                }
                tio.c_cc[libc::VMIN] = 0;
                tio.c_cc[libc::VTIME] = 1; // 100ms read timeout
                unsafe { libc::tcsetattr(fd, libc::TCSANOW, &tio) };
            }
            let mut sh = Self { fd };
            if reset_dtr {
                sh.pulse_reset();
            }
            Ok(sh)
        }

        pub fn pulse_reset(&mut self) {
            let mut flags: libc::c_int = libc::TIOCM_DTR | libc::TIOCM_RTS;
            unsafe {
                libc::ioctl(self.fd, libc::TIOCMBIC, &mut flags);
                std::thread::sleep(Duration::from_millis(150));
                libc::tcflush(self.fd, libc::TCIOFLUSH);
                libc::ioctl(self.fd, libc::TIOCMBIS, &mut flags);
            }
        }

        pub fn read_chunk(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = unsafe { libc::read(self.fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if n < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::WouldBlock {
                    Ok(0)
                } else {
                    Err(err)
                }
            } else {
                Ok(n as usize)
            }
        }
    }

    impl Drop for SerialHandle {
        fn drop(&mut self) {
            unsafe {
                libc::close(self.fd);
            }
        }
    }
}

pub use imp::{list_ports, SerialHandle};
