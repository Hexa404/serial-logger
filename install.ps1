param(
    [switch]$DepsOnly,
    [switch]$BuildInstaller,
    [switch]$NoShortcut
)

$ErrorActionPreference = "Stop"
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path

Write-Host "=== Serial Logger Windows Installer & Builder ===" -ForegroundColor Cyan

# 1. Ensure Cargo/Rust exists (skip if already installed)
$CargoExe = (Get-Command cargo -ErrorAction SilentlyContinue | Select-Object -First 1).Source
if (-not $CargoExe -and (Test-Path "$env:USERPROFILE\.cargo\bin\cargo.exe")) {
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
    $CargoExe = "$env:USERPROFILE\.cargo\bin\cargo.exe"
}

if ($CargoExe) {
    Write-Host "[OK]   Rust toolchain already installed: $(& $CargoExe --version) (skipping)" -ForegroundColor Green
} else {
    Write-Host "[INFO] Rust toolchain not found. Installing via winget / rustup without touching other tools..." -ForegroundColor Yellow
    if (Get-Command winget -ErrorAction SilentlyContinue) {
        winget install -e --id Rustlang.Rustup --accept-package-agreements --accept-source-agreements
    } else {
        $tmpInit = Join-Path $env:TEMP "rustup-init.exe"
        Invoke-WebRequest -Uri "https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe" -OutFile $tmpInit
        & $tmpInit -y --no-modify-path
        Remove-Item -Force $tmpInit -ErrorAction SilentlyContinue
    }
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
    $CargoExe = "$env:USERPROFILE\.cargo\bin\cargo.exe"
    if (-not (Test-Path $CargoExe)) {
        throw "Failed to locate cargo.exe after Rustup installation. Reopen your terminal and run again."
    }
}

if ($DepsOnly) {
    Write-Host "=== Dependencies ready (-DepsOnly complete; skipped build & setup) ===" -ForegroundColor Green
    exit 0
}

# 2. Build serial_logger_pc (release)
Push-Location $ScriptDir
try {
    Write-Host "[INFO] Building serial_logger_pc (release)..." -ForegroundColor Cyan
    & $CargoExe build --release -p serial_logger_pc
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

    $meta = (& $CargoExe metadata --format-version 1 --no-deps | ConvertFrom-Json)
    $targetDir = $meta.target_directory
    $builtExe = Join-Path $targetDir "release\serial_logger_pc.exe"
    if (-not (Test-Path $builtExe)) {
        # Fallback for explicit GNU/MSVC target dir
        $cand = Get-ChildItem -Path $targetDir -Recurse -Filter "serial_logger_pc.exe" | Where-Object { $_.FullName -match "\\release\\" } | Select-Object -First 1
        if ($cand) { $builtExe = $cand.FullName }
    }
    if (-not (Test-Path $builtExe)) {
        throw "Could not find compiled serial_logger_pc.exe under $targetDir"
    }

    $distDir = Join-Path $ScriptDir "dist"
    New-Item -ItemType Directory -Force -Path $distDir | Out-Null
    Copy-Item -Force $builtExe (Join-Path $distDir "serial_logger_pc.exe")
    Write-Host "[OK]   Built dist\serial_logger_pc.exe" -ForegroundColor Green

    if ($BuildInstaller) {
        $winSetupDir = Join-Path $ScriptDir "installer\win-setup"
        if (Test-Path $winSetupDir) {
            Write-Host "[INFO] Building standalone GUI Setup Wizard (SerialLogger_Setup.exe)..." -ForegroundColor Cyan
            Push-Location $winSetupDir
            try {
                & $CargoExe build --release
                if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
                $setupMeta = (& $CargoExe metadata --format-version 1 --no-deps | ConvertFrom-Json)
                $setupExe = Get-ChildItem -Path $setupMeta.target_directory -Recurse -Filter "serial_logger_setup.exe" | Where-Object { $_.FullName -match "\\release\\" } | Select-Object -First 1
                if ($setupExe) {
                    Copy-Item -Force $setupExe.FullName (Join-Path $distDir "SerialLogger_Setup.exe")
                    Write-Host "[OK]   Built dist\SerialLogger_Setup.exe" -ForegroundColor Green
                }
            } finally {
                Pop-Location
            }
        }
    }
} finally {
    Pop-Location
}

# 3. Install to user LocalAppData cleanly (non-admin, preserves user data)
$InstallDir = Join-Path $env:LOCALAPPDATA "SerialLogger"
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null
$InstalledExe = Join-Path $InstallDir "serial_logger_pc.exe"
Copy-Item -Force (Join-Path $ScriptDir "dist\serial_logger_pc.exe") $InstalledExe
Write-Host "[OK]   Installed to $InstalledExe" -ForegroundColor Green

if (-not $NoShortcut) {
    $ws = New-Object -ComObject WScript.Shell
    $startMenu = Join-Path $env:APPDATA "Microsoft\Windows\Start Menu\Programs\Serial Logger.lnk"
    $sc1 = $ws.CreateShortcut($startMenu)
    $sc1.TargetPath = $InstalledExe
    $sc1.WorkingDirectory = $InstallDir
    $sc1.Description = "Serial Logger (PLX-DAQ Replacement)"
    $sc1.Save()

    $desktopLnk = Join-Path ([Environment]::GetFolderPath("Desktop")) "Serial Logger.lnk"
    if (-not (Test-Path $desktopLnk)) {
        $sc2 = $ws.CreateShortcut($desktopLnk)
        $sc2.TargetPath = $InstalledExe
        $sc2.WorkingDirectory = $InstallDir
        $sc2.Description = "Serial Logger (PLX-DAQ Replacement)"
        $sc2.Save()
    }
    Write-Host "[OK]   Shortcuts created (Start Menu & Desktop)" -ForegroundColor Green
}

Write-Host "=== Setup complete! Run Serial Logger from Start Menu / Desktop. ===" -ForegroundColor Green
