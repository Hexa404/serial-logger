# Serial Logger — Standalone PLX-DAQ Compatible Logger & Excel Exporter

## Overview & Purpose
**Serial Logger** is a standalone, cross-platform Rust replacement for legacy Microsoft Excel **PLX-DAQ** macros. Built for Arduino, ESP32, and embedded sensor rigs that stream PLX-DAQ serial commands (`LABEL`, `DATA`, `TIME`, `TIMER`, `CLEARDATA`, `CELL,SET`, `SAVEWORKBOOK`, etc.), it captures, visualizes, and exports **tens of thousands of data rows** cleanly to `.csv` and formatted `.xlsx` Excel workbooks—both on **PC Desktop** and standalone **Raspberry Pi Handhelds** in the field.

## Screenshots (Raspberry Pi Handheld UI)

| Live PLX-DAQ Capture | Real-Time Multi-Channel Chart | Handheld Settings & Export |
| :---: | :---: | :---: |
| ![Live Data Capture](docs/screenshots/pi_01_live.png) | ![Live Multi-Channel Chart](docs/screenshots/pi_02_chart.png) | ![Handheld Settings](docs/screenshots/pi_04_menu.png) |

## Key Advantages
- **Zero Spreadsheet Freezing on Large Datasets:** Legacy Excel PLX-DAQ frequently stalls or crashes after a few thousand rows. Serial Logger streams directly to disk and handles **100,000+ rows** effortlessly with a 60 FPS decimated live multi-channel chart.
- **Universal PLX-DAQ Protocol Support:** Works with any Arduino/MCU sketch already written for PLX-DAQ (`CLEARSHEET`, `LABEL`, `DATA`, `TIME`, `TIMER`, `ROW,SET`, `CELL,SET`, `PAUSELOGGING`, `SAVEWORKBOOK`, `MSG`, etc.) without rewriting microcontroller firmware—including automatic DTR reset on connect so setup headers are never missed.
- **True Dual-Platform Workflow (PC + Portable Raspi):** Log sensor data anywhere in the field using only your battery-powered **Raspberry Pi handheld** (`serial_logger_pi`) without bringing a laptop, then pull recorded `.csv` sessions over Wi-Fi (TCP port `7878` or SCP) directly into the **PC Desktop** app (`serial_logger_pc`) for review and Excel export.
- **Clean Timestamped Archives:** Every recording and `.xlsx` export automatically includes human-readable local timestamps (`YYYYMMDD_HHMMSS`) alongside auto-frozen header rows and numeric formatting.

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
