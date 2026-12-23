//! Bundled Dokan2 driver detection and on-demand installation (Windows).
//!
//! The NSIS installer offers to install the bundled official Dokan2 MSI during
//! setup. This module provides the same capability from the running app so a
//! user who declined the installer prompt (or runs a silent/unbundled setup)
//! can install the driver from the Mount tab. Installation runs the official
//! MSI elevated (`msiexec /i ... /qn /norestart`) via a UAC prompt.

use std::path::{Path, PathBuf};

use serde::Serialize;
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};

/// File name of the bundled official Dokan2 MSI (matches the NSIS hook).
const DOKAN_MSI_NAME: &str = "Dokan_x64.msi";
/// SHA-256 of Dokany v2.3.1.1000 `Dokan_x64.msi` (must match
/// `scripts/prepare-dokan.ps1`).
const DOKAN_MSI_SHA256: &str = "69ff8cb37bfec3a75921c85ffd1c6370b50a9ec4ecef2cf3a009d488dcbf5465";

/// Driver status reported to the frontend.
#[derive(Debug, Clone, Serialize)]
pub struct MountDriverStatus {
    pub platform: String,
    pub installed: bool,
    pub bundled: bool,
}

/// Result of an install attempt.
#[derive(Debug, Clone, Serialize)]
pub struct MountDriverInstallResult {
    pub installed: bool,
    pub reboot_required: bool,
}

/// True when the Dokan2 kernel driver and user-mode DLL are present.
#[cfg(target_os = "windows")]
fn driver_installed() -> bool {
    let system_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    system_root
        .join("System32")
        .join("drivers")
        .join("dokan2.sys")
        .is_file()
        && system_root.join("System32").join("dokan2.dll").is_file()
}

#[cfg(not(target_os = "windows"))]
fn driver_installed() -> bool {
    true
}

/// Locate the bundled MSI next to the executable (Tauri resource dir on
/// Windows is the executable directory) with a source-tree fallback for
/// development builds.
fn find_installer(app: &AppHandle) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(dir) = app.path().resource_dir() {
        candidates.push(dir.join("dokan").join(DOKAN_MSI_NAME));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("dokan").join(DOKAN_MSI_NAME));
        }
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("resources")
            .join("dokan")
            .join(DOKAN_MSI_NAME),
    );
    candidates.into_iter().find(|path| path.is_file())
}

fn sha256_hex(path: &Path) -> Result<String, String> {
    use std::io::Read;

    let mut file = std::fs::File::open(path)
        .map_err(|err| format!("cannot open {}: {err}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|err| format!("cannot read {}: {err}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Reject a tampered or partially replaced installer before elevation.
fn verify_installer(path: &Path) -> Result<(), String> {
    let actual = sha256_hex(path)?;
    if !actual.eq_ignore_ascii_case(DOKAN_MSI_SHA256) {
        return Err(format!(
            "bundled Dokan2 installer failed integrity verification (sha256 {actual})"
        ));
    }
    Ok(())
}

/// Report whether Dokan2 is installed and whether the bundled installer exists.
#[tauri::command]
pub(crate) fn mount_driver_status(app: AppHandle) -> MountDriverStatus {
    MountDriverStatus {
        platform: std::env::consts::OS.to_string(),
        installed: driver_installed(),
        bundled: find_installer(&app).is_some(),
    }
}

/// Run the bundled Dokan2 MSI elevated and wait for completion.
#[cfg(target_os = "windows")]
fn run_installer(msi: &Path) -> Result<i32, String> {
    use std::process::Command;

    const SCRIPT: &str = "$ErrorActionPreference = 'Stop'; \
$q = [char]34; \
$msi = $env:FILEBOX_DOKAN_MSI; \
$log = $env:FILEBOX_DOKAN_LOG; \
$arg = '/i ' + $q + $msi + $q + ' /qn /norestart /L*v ' + $q + $log + $q; \
$p = Start-Process -FilePath 'msiexec.exe' -Verb RunAs -Wait -PassThru -ArgumentList $arg; \
exit $p.ExitCode";

    let log_path = std::env::temp_dir().join("filebox-dokan-install.log");
    let mut command = Command::new("powershell.exe");
    command.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-WindowStyle",
        "Hidden",
        "-Command",
        SCRIPT,
    ]);
    command.env("FILEBOX_DOKAN_MSI", msi);
    command.env("FILEBOX_DOKAN_LOG", &log_path);
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command
        .output()
        .map_err(|err| format!("failed to launch elevated Dokan2 installer: {err}"))?;
    if let Some(code) = output.status.code() {
        if matches!(code, 0 | 3010 | 1641) {
            return Ok(code);
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr.trim();
        if detail.is_empty() {
            return Err(format!(
                "Dokan2 installer exited with code {code} (log: {})",
                log_path.display()
            ));
        }
        return Err(format!(
            "Dokan2 installer exited with code {code}: {detail} (log: {})",
            log_path.display()
        ));
    }
    Err("Dokan2 installer terminated without an exit code".to_string())
}

#[cfg(not(target_os = "windows"))]
fn run_installer(_msi: &Path) -> Result<i32, String> {
    Err("Dokan2 driver installation is only supported on Windows".to_string())
}

/// Install the bundled Dokan2 driver with a UAC elevation prompt and wait.
#[tauri::command]
pub(crate) async fn install_mount_driver(
    app: AppHandle,
) -> Result<MountDriverInstallResult, String> {
    if driver_installed() {
        return Ok(MountDriverInstallResult {
            installed: true,
            reboot_required: false,
        });
    }
    let msi = find_installer(&app).ok_or_else(|| {
        "bundled Dokan2 installer is missing (run scripts/prepare-dokan.ps1 and rebuild)"
            .to_string()
    })?;
    verify_installer(&msi)?;
    let outcome = tauri::async_runtime::spawn_blocking(move || run_installer(&msi))
        .await
        .map_err(|err| format!("Dokan2 installer task failed: {err}"))??;
    let reboot_required = matches!(outcome, 3010 | 1641);
    let installed = driver_installed();
    if !installed && !reboot_required {
        return Err(format!(
            "Dokan2 installer reported success (code {outcome}) but driver files were not found"
        ));
    }
    Ok(MountDriverInstallResult {
        installed,
        reboot_required,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_hex_matches_known_vector() {
        let path =
            std::env::temp_dir().join(format!("filebox-dokan-sha-test-{}.bin", std::process::id()));
        std::fs::write(&path, b"abc").expect("write temp file");
        let digest = sha256_hex(&path).expect("hash temp file");
        let _ = std::fs::remove_file(&path);
        assert_eq!(
            digest,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
