kal# Serial Logger — Standalone PLX-DAQ Replacement & Arduino Excel `.xlsx` Logger (Rust)

> **Cross-platform, open-source PLX-DAQ alternative for Arduino, ESP32, STM32, and embedded sensors.** Stream 100,000+ rows smoothly, inspect live 60 FPS charts, and export timestamped Excel `.xlsx` spreadsheets on PC Desktop or standalone Raspberry Pi handhelds.

## Overview & Purpose
**Serial Logger** is a standalone Rust replacement for legacy Microsoft Excel **PLX-DAQ** macros. Built for **Arduino**, **ESP32**, and microcontroller rigs that already output standard PLX-DAQ serial commands (`LABEL`, `DATA`, `TIME`, `TIMER`, `CLEARDATA`, `CELL,SET`, `SAVEWORKBOOK`, etc.), it solves Excel VBA freezes on large logs—capturing, graphing, and exporting **tens of thousands of rows** reliably to `.csv` and `.xlsx` on **Windows/Linux/macOS** and portable **Raspberry Pi handhelds** in the field.

## Screenshots (Raspberry Pi Handheld UI)

| Live PLX-DAQ Capture | Real-Time Multi-Channel Chart | Handheld Settings & Export |
| :---: | :---: | :---: |
| ![Serial Logger PLX-DAQ live capture on Raspberry Pi](docs/screenshots/pi_01_live.png) | ![Serial Logger real-time multi-channel chart on Raspberry Pi](docs/screenshots/pi_02_chart.png) | ![Serial Logger handheld USB port baudrate and xlsx export settings](docs/screenshots/pi_04_menu.png) |

## Supported PLX-DAQ Serial Commands
No Arduino/ESP32 sketch rewrite required—standard PLX-DAQ syntax works out of the box:
- **Setup & Headers:** `CLEARSHEET`, `CLEARDATA`, `LABEL,Col1,Col2,...`, `RESETTIMER`
- **Data Logging:** `DATA,TIME,TIMER,...` (`TIME` / `TIMER` / `AUTOSCROLL` token expansion)
- **Spreadsheet Control:** `CELL,SET,row,col,val`, `ROW,SET,n`, `PAUSELOGGING`, `RESUMELOGGING`, `SAVEWORKBOOK`, `MSG,...`, `BEEP`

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

## Ready-to-Use Download & Install (No Compiling Required)

Most users do **not** need Rust or build tools—just download the prebuilt executable or run the one-command Raspberry Pi installer:

### Windows PC (Portable Single `.exe` — 5.36 MB)
1. **[Download `serial_logger_pc.exe` (Windows 64-bit)](https://github.com/Hexa404/serial-logger/raw/main/bin/serial_logger_pc.exe)**
2. Save it anywhere (e.g., `Desktop` or `Documents`) and double-click to run (no installation or Python/Java/Excel required).
   - *Windows SmartScreen note:* If Windows shows *"Windows protected your PC"*, click **More info** -> **Run anyway**.
   - *USB driver note:* Only needed if your Arduino clone uses CH340/CP2102 and the `COM` port does not appear under **Refresh**.
3. Plug in your Arduino/ESP32, click **Refresh**, choose your `COM` port and **Baud** (`9600` / `115200`), keep **Reset DTR** checked, and click **Connect & Record**.
4. Logs (`.csv`) and **Export Excel (.xlsx)** files are saved under `Documents\SerialLogger\`.

### Raspberry Pi (Ready-to-Use Binary — No Compiling Required)
You do **not** need Rust or a PC to use Serial Logger on your Raspberry Pi:
- **Method 1 — 1-Command Installer (Recommended):**
  ```bash
  git clone https://github.com/Hexa404/serial-logger.git && cd serial-logger && bash install.sh
  ```
  `install.sh` checks [`system-deps.txt`](system-deps.txt), skips packages you already have, copies the prebuilt ARMv7 binary (`bin/serial_logger_pi`) to `/opt/serial_logger/serial_logger_pi`, and sets up RetroPie `Ports` (`SerialLogger.sh`).
- **Method 2 — Direct Binary Download (Without `git`):**
  **[Download `serial_logger_pi` (ARMv7)](https://github.com/Hexa404/serial-logger/raw/main/bin/serial_logger_pi)** (`2.27 MB`), or run directly on your Pi:
  ```bash
  sudo mkdir -p /opt/serial_logger && sudo curl -fSL https://github.com/Hexa404/serial-logger/raw/main/bin/serial_logger_pi -o /opt/serial_logger/serial_logger_pi && sudo chmod +x /opt/serial_logger/serial_logger_pi
  ```

---

## Learn & Build from Source (For Developers)

> **Raspberry Pi Zero 2 W Build Note:** Compiling Rust directly on a 512 MB Pi Zero 2 W is slow and can hit Out-Of-Memory during `LTO` linking unless swap is enabled and `CARGO_BUILD_JOBS=1` is used. The recommended workflow is to **cross-compile from a PC** (`armv7-unknown-linux-gnueabihf` via `cross` / `zig`) and copy the binary to your Pi, or run `bash install.sh --build` on a PC / Pi 3 / Pi 4.

### Windows (PowerShell 1 Command)
```powershell
git clone https://github.com/Hexa404/serial-logger.git; cd serial-logger; powershell -ExecutionPolicy Bypass -File .\install.ps1
```
- Pass `-DepsOnly` to check/install Rust prerequisites only without building.

### Linux / Raspberry Pi (1 Command)
```bash
git clone https://github.com/Hexa404/serial-logger.git && cd serial-logger && bash install.sh --build
```
- Pass `--deps-only` to install prerequisites only (`system-deps.txt` + Rust), or `--pc` / `--pi` to choose the target.

### Manual Cross-Compile from PC (`armv7-unknown-linux-gnueabihf`) & Cargo Commands
- Rust dependencies are managed via `Cargo.toml` + `Cargo.lock` ([Rust & Cargo](https://rustup.rs/) 1.75+).
- Linux/Raspberry Pi OS build packages in [`system-deps.txt`](system-deps.txt) (`libudev-dev`, `pkg-config`, `build-essential`):
  ```bash
  sudo apt-get update && sudo apt-get install -y --no-install-recommends libudev-dev pkg-config build-essential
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

## Personal Configuration & Privacy
No personal Wi-Fi passwords, SSH keys, IP addresses, or log files are bundled in this repository. Each user configures their own local settings:
- **PC Sync Settings:** Saved automatically to `Documents\SerialLogger\config.json` (set **Raspi IP** to `retropie.local` or your Pi's local LAN IP, **SSH Host** to `pi@<your-pi-ip>`, and **Sync Port** `7878`).
- **Raspberry Pi Logs:** Stored locally in `/home/pi/serial_logs/`.

---

## Personal Configuration & Privacy
No personal Wi-Fi passwords, SSH keys, IP addresses, or log files are bundled in this repository. Each user configures their own local settings:
- **PC Sync Settings:** Saved automatically to `Documents\SerialLogger\config.json` (set **Raspi IP** to `retropie.local` or your Pi's local LAN IP, **SSH Host** to `pi@<your-pi-ip>`, and **Sync Port** `7878`).
- **Raspberry Pi Logs:** Stored locally in `/home/pi/serial_logs/`.

---

## License
- [MIT License](LICENSE)
- Bundled monospace font (`DejaVuSansMono`) under the Bitstream Vera / DejaVu Fonts License.
