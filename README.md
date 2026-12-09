# Serial Logger — Standalone PLX-DAQ Compatible Logger & Excel Exporter

High-capacity Rust replacement for legacy Excel PLX-DAQ macros, designed to log tens of thousands of serial rows reliably across **PC Desktop** (`pc-app`) and **Raspberry Pi Handheld** (`pi-app`) with wireless session transfer to PC.

## Workspace Crates
- `crates/plx-core` — Full PLX-DAQ serial protocol parser (`LABEL`, `DATA`, `TIME`, `TIMER`, `CLEARDATA`, `CELL,SET`, `MSG`, `BEEP`, `ROW`, etc.) and `.xlsx` spreadsheet exporter with timestamped filenames.
- `crates/pc-app` — Desktop GUI application with live serial monitor, real-time multi-channel plotting, `.xlsx` export, and one-click Raspberry Pi session sync client.
- `crates/pi-app` — Standalone GPIO/framebuffer UI for Raspberry Pi handheld field logging + on-demand TCP sync server (`port 7878`).

## Building
### Desktop App
```bash
cargo build --release -p pc-app
```

### Raspberry Pi App
```bash
cargo build --release -p pi-app
```

## License
- [MIT License](LICENSE)
- Bundled monospace font (`DejaVuSansMono`) under its respective open-source license.
