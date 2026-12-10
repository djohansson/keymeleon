# Builds and installs Keymeleon for Windows (tray app, starts at sign-in).
#   install.cmd              install or update (double-click)
#   install.cmd -Uninstall   remove
param([switch]$Uninstall)
$ErrorActionPreference = 'Stop'

$dest   = Join-Path $env:LOCALAPPDATA 'Keymeleon'
$exe    = Join-Path $dest 'keymeleon.exe'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'

Get-Process keymeleon -ErrorAction SilentlyContinue | Stop-Process -Force
Start-Sleep -Milliseconds 300

if ($Uninstall) {
    Remove-ItemProperty $runKey -Name Keymeleon -ErrorAction SilentlyContinue
    Remove-Item $dest -Recurse -Force -ErrorAction SilentlyContinue
    Write-Host "Keymeleon removed. Learned keyboards are kept in $env:APPDATA\Keymeleon."
    return
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'Rust (cargo) was not found. Install it from https://rustup.rs and run this again.'
}

Write-Host 'Building...'
Push-Location $PSScriptRoot
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) { throw 'Build failed (see the messages above).' }
} finally { Pop-Location }

New-Item -ItemType Directory -Force $dest | Out-Null
Copy-Item (Join-Path $PSScriptRoot 'target\release\keymeleon.exe') $exe -Force

# Start at sign-in.
Set-ItemProperty $runKey -Name Keymeleon -Value "`"$exe`""

# One keyboard layout for the whole system instead of one per app window
# (= untick "Let me use a different input method for each app window").
Set-WinLanguageBarOption

Start-Process $exe
Write-Host "Done. Keymeleon is running in the tray and will start with Windows."
