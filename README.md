# Serial Logger — Standalone PLX-DAQ Compatible Logger & Excel Exporter

High-capacity Rust replacement for legacy Excel PLX-DAQ macros, designed to log tens of thousands of serial rows reliably across **PC Desktop** (`pc-app`) and **Raspberry Pi Handheld** (`pi-app`) with wireless session transfer to PC.

## Workspace Crates
- `crates/plx-core` — Full PLX-DAQ serial protocol parser (`LABEL`, `DATA`, `TIME`, `TIMER`, `CLEARDATA`, `CELL,SET`, `MSG`, `BEEP`, `ROW`, etc.) and `.xlsx` spreadsheet exporter with timestamped filenames.
- `crates/pc-app` — Desktop GUI application (`eframe`/`egui`) with live serial monitor, real-time multi-channel plotting, `.xlsx` export, and one-click Raspberry Pi session sync client.
- `crates/pi-app` — Standalone GPIO/DispmanX UI for Raspberry Pi handheld field logging + TCP session sync server (`port 7878`).

---

## Installation

### Prerequisites
- [Rust & Cargo](https://rustup.rs/) (1.75+ recommended)
- On Linux/Raspberry Pi build hosts, install serial/udev dev headers if compiling natively:
  ```bash
  sudo apt-get update && sudo apt-get install -y libudev-dev pkg-config
  ```

### 1. PC Desktop Version (`crates/pc-app`)
Build and run on Windows / Linux / macOS:
```bash
git clone https://github.com/Hexa404/serial-logger.git
cd serial-logger
cargo build --release -p serial_logger_pc
./target/release/serial_logger_pc    # On Windows: target\release\serial_logger_pc.exe
```
**Usage on PC:**
1. Connect your Arduino/microcontroller via USB (`COMx` / `/dev/ttyUSB0`), select baud rate, and click **Connect** (DTR pulse resets Arduino cleanly so `LABEL` headers are captured automatically).
2. Watch live plots/table rows and click **Export Excel (.xlsx)** anytime to save timestamped spreadsheets.
3. To import field logs captured on Raspberry Pi, enter the Pi host/IP (e.g. `retropie.local:7878`) in the **Raspi Sync** panel and click **Fetch Sessions**.

### 2. Raspberry Pi Version (`crates/pi-app`)
Build on Raspberry Pi (or cross-compile with `--target armv7-unknown-linux-gnueabihf`):
```bash
cargo build --release -p serial_logger_pi
sudo mkdir -p /opt/serial_logger
sudo cp target/release/serial_logger_pi /opt/serial_logger/serial_logger_pi
sudo cp -r assets /opt/serial_logger/
sudo chmod +x /opt/serial_logger/serial_logger_pi
```

**(Optional) Add to RetroPie Ports:**
Create `~/RetroPie/roms/ports/SerialLogger.sh`:
```bash
#!/bin/bash
/opt/serial_logger/serial_logger_pi
```
```bash
chmod +x ~/RetroPie/roms/ports/SerialLogger.sh
```
While the Raspberry Pi app is running (or via `serial-logger-sync.service`), TCP port `7878` serves recorded sessions directly to the PC app over WiFi/LAN.

---

## License
- [MIT License](LICENSE)
- Bundled monospace font (`DejaVuSansMono`) under the Bitstream Vera / DejaVu Fonts License.
