# Download and verify the pinned Dokan2 driver installer bundled with the
# Windows desktop installer. The MSI is intentionally not committed; CI and
# local Windows builds run this script before `tauri build`.
#
# Usage: pwsh scripts/prepare-dokan.ps1 [-Force]
param(
  [switch]$Force
)
$ErrorActionPreference = "Stop"

$DokanVersion = "2.3.1.1000"
$DokanUrl = "https://github.com/dokan-dev/dokany/releases/download/v$DokanVersion/Dokan_x64.msi"
$DokanSha256 = "69FF8CB37BFEC3A75921C85FFD1C6370B50A9EC4ECEF2CF3A009D488DCBF5465"

$root = Split-Path -Parent $PSScriptRoot
$destDir = Join-Path $root "apps/desktop/src-tauri/resources/dokan"
$dest = Join-Path $destDir "Dokan_x64.msi"

New-Item -ItemType Directory -Force -Path $destDir | Out-Null

function Get-Sha256([string]$Path) {
  (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToUpperInvariant()
}

foreach ($license in @("license.lgpl.txt", "license.mit.txt")) {
  $licensePath = Join-Path $destDir $license
  if (-not (Test-Path $licensePath)) {
    throw "Missing $licensePath; restore the Dokan license text from dokany $DokanVersion"
  }
}

if ((Test-Path $dest) -and -not $Force) {
  $actual = Get-Sha256 $dest
  if ($actual -eq $DokanSha256) {
    Write-Host "Dokan2 $DokanVersion MSI already present and verified: $dest"
    exit 0
  }
  Write-Warning "Existing $dest failed SHA256 verification; downloading a fresh copy"
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) ("Dokan_x64_{0}.msi" -f [Guid]::NewGuid().ToString("N"))
try {
  [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
  Write-Host "Downloading Dokan2 $DokanVersion from $DokanUrl"
  Invoke-WebRequest -UseBasicParsing -Uri $DokanUrl -OutFile $tmp
  $actual = Get-Sha256 $tmp
  if ($actual -ne $DokanSha256) {
    throw "SHA256 mismatch for Dokan_x64.msi (expected $DokanSha256, got $actual)"
  }
  Move-Item -Force -LiteralPath $tmp -Destination $dest
  Write-Host "Prepared verified Dokan2 MSI: $dest"
} finally {
  if (Test-Path $tmp) {
    Remove-Item -Force -LiteralPath $tmp
  }
}
