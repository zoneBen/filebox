# Copy daemon/CLI binaries into the Tauri sidecar directory with the target-triple suffix.
# Usage: pwsh scripts/prepare-desktop-sidecars.ps1 [-Profile release] [-Target x86_64-pc-windows-msvc]
param(
  [ValidateSet("debug", "release")]
  [string]$Profile = "release",
  [string]$Target = "x86_64-pc-windows-msvc"
)
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$bin = Join-Path $root "target/$Profile"
$sidecar = Join-Path $root "apps/desktop/src-tauri/binaries"
New-Item -ItemType Directory -Force -Path $sidecar | Out-Null
foreach ($name in @("fileboxd", "fileboxctl")) {
  $src = Join-Path $bin "$name.exe"
  if (-not (Test-Path $src)) { throw "Missing $src; build with: cargo build --profile $Profile -p filebox-daemon -p filebox-cli" }
  Copy-Item $src (Join-Path $sidecar "$name-$Target.exe") -Force
}
Write-Host "Prepared sidecars in $sidecar"
