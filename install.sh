#!/usr/bin/env bash
# Safe, idempotent one-command installer for Serial Logger (Linux & Raspberry Pi)
# Usage:
#   bash install.sh              # Check/install missing deps + build + setup
#   bash install.sh --deps-only  # Check/install missing deps only (skip build & deploy)
#   bash install.sh --pi         # Force Raspberry Pi handheld target (serial_logger_pi)
#   bash install.sh --pc         # Force Desktop Linux target (serial_logger_pc)

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REQ_FILE="$SCRIPT_DIR/requirements-os.txt"

DEPS_ONLY=0
MODE="auto"

for arg in "$@"; do
    case "$arg" in
        --deps-only) DEPS_ONLY=1 ;;
        --pi)        MODE="pi" ;;
        --pc)        MODE="pc" ;;
        -h|--help)
            sed -n '2,8p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "[ERROR] Unknown option: $arg" >&2
            exit 1
            ;;
    esac
done

if [[ "$MODE" == "auto" ]]; then
    ARCH="$(uname -m)"
    if [[ "$ARCH" == arm* || "$ARCH" == aarch64 ]] && [[ -d /home/pi/RetroPie || -d /opt/vc ]]; then
        MODE="pi"
    else
        MODE="pc"
    fi
fi

echo "=== Serial Logger Installer (mode: $MODE, deps_only: $DEPS_ONLY) ==="

parse_req_sections() {
    local want_sections=("$@")
    local cur=""
    while IFS= read -r line || [[ -n "$line" ]]; do
        line="${line%%#*}"
        line="$(echo "$line" | xargs)"
        [[ -z "$line" ]] && continue
        if [[ "$line" =~ ^\[(.+)\]$ ]]; then
            cur="${BASH_REMATCH[1]}"
            continue
        fi
        for s in "${want_sections[@]}"; do
            if [[ "$cur" == "$s" ]]; then
                echo "$line"
                break
            fi
        done
    done < "$REQ_FILE"
}

install_missing_apt_pkgs() {
    if ! command -v dpkg >/dev/null 2>&1 || ! command -v apt-get >/dev/null 2>&1; then
        echo "[SKIP] Non-Debian system detected; ensure build-essential, pkg-config, and libudev headers are installed."
        return 0
    fi
    local missing=()
    local pkg
    for pkg in "$@"; do
        if dpkg -s "$pkg" >/dev/null 2>&1; then
            echo "[OK]   OS package already installed: $pkg (skipping)"
        else
            missing+=("$pkg")
        fi
    done
    if [[ ${#missing[@]} -eq 0 ]]; then
        echo "[OK]   All required OS packages are already present."
        return 0
    fi
    echo "[INFO] Installing missing OS packages (no existing packages upgraded): ${missing[*]}"
    sudo apt-get update -qq
    sudo apt-get install -y --no-install-recommends "${missing[@]}"
}

ensure_rust_toolchain() {
    if [[ -f "$HOME/.cargo/env" ]]; then
        # shellcheck disable=SC1090
        source "$HOME/.cargo/env"
    fi
    if command -v cargo >/dev/null 2>&1 && command -v rustc >/dev/null 2>&1; then
        echo "[OK]   Rust toolchain already installed: $(rustc --version) (skipping)"
        return 0
    fi
    echo "[INFO] Installing Rust toolchain via rustup (non-destructive user install)..."
    if ! command -v curl >/dev/null 2>&1; then
        sudo apt-get update -qq && sudo apt-get install -y --no-install-recommends curl ca-certificates
    fi
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path
    # shellcheck disable=SC1090
    source "$HOME/.cargo/env"
    echo "[OK]   Installed: $(rustc --version)"
}

mapfile -t PKGS < <(parse_req_sections "linux-build" "raspi-runtime")
install_missing_apt_pkgs "${PKGS[@]}"
ensure_rust_toolchain

if [[ "$DEPS_ONLY" -eq 1 ]]; then
    echo "=== Dependencies ready (--deps-only complete; skipped build & setup) ==="
    exit 0
fi

cd "$SCRIPT_DIR"
if [[ "$MODE" == "pi" ]]; then
    echo "[INFO] Building serial_logger_pi (release)..."
    cargo build --release -p serial_logger_pi
    BIN_SRC="$SCRIPT_DIR/target/release/serial_logger_pi"
    if [[ ! -f "$BIN_SRC" ]]; then
        BIN_SRC="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import sys,json; print(json.load(sys.stdin)["target_directory"])')/release/serial_logger_pi"
    fi
    sudo mkdir -p /opt/serial_logger
    if [[ -f /opt/serial_logger/serial_logger_pi ]]; then
        sudo cp -a /opt/serial_logger/serial_logger_pi "/opt/serial_logger/serial_logger_pi.bak.$(date +%Y%m%d_%H%M%S)"
    fi
    sudo cp "$BIN_SRC" /opt/serial_logger/serial_logger_pi
    sudo chmod +x /opt/serial_logger/serial_logger_pi
    mkdir -p "$HOME/serial_logs"

    if [[ -d "$HOME/RetroPie/roms/ports" ]]; then
        PORT_SH="$HOME/RetroPie/roms/ports/SerialLogger.sh"
        if [[ ! -f "$PORT_SH" ]]; then
            cat > "$PORT_SH" <<'EOF'
#!/bin/bash
/opt/serial_logger/serial_logger_pi
EOF
            chmod +x "$PORT_SH"
            echo "[OK]   Created RetroPie Ports launcher: $PORT_SH"
        else
            echo "[OK]   RetroPie Ports launcher already exists: $PORT_SH (skipping)"
        fi
    fi
    echo "=== Serial Logger Pi installed at /opt/serial_logger/serial_logger_pi ==="
else
    echo "[INFO] Building serial_logger_pc (release)..."
    cargo build --release -p serial_logger_pc
    BIN_SRC="$SCRIPT_DIR/target/release/serial_logger_pc"
    if [[ ! -f "$BIN_SRC" ]]; then
        BIN_SRC="$(cargo metadata --format-version 1 --no-deps | python3 -c 'import sys,json; print(json.load(sys.stdin)["target_directory"])')/release/serial_logger_pc"
    fi
    mkdir -p "$HOME/.local/bin"
    cp "$BIN_SRC" "$HOME/.local/bin/serial_logger_pc"
    chmod +x "$HOME/.local/bin/serial_logger_pc"
    if [[ -d "$HOME/.local/share/applications" ]]; then
        DESK="$HOME/.local/share/applications/serial-logger.desktop"
        if [[ ! -f "$DESK" ]]; then
            cat > "$DESK" <<EOF
[Desktop Entry]
Name=Serial Logger
Comment=PLX-DAQ Serial Logger & Excel Exporter
Exec=$HOME/.local/bin/serial_logger_pc
Terminal=false
Type=Application
Categories=Development;Utility;
EOF
        fi
    fi
    echo "=== Serial Logger PC installed at $HOME/.local/bin/serial_logger_pc ==="
fi
