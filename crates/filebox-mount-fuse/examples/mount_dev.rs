//! Development helper: mount an existing vault with FUSE until Enter is pressed.
//!
//! Usage:
//!   FILEBOX_PASSWORD=... cargo run -p filebox-mount-fuse --example mount_dev -- \
//!       <vault-root> <mount-point> [--read-only] [--allow-other]

#[cfg(unix)]
fn main() {
    use std::path::PathBuf;
    use std::sync::Arc;

    use filebox_core::repo::VaultRepo;
    use filebox_core::vault::VaultManager;
    use filebox_mount::{Vfs, VfsConfig};
    use filebox_mount_fuse::{FuseMount, MountConfig};

    fn usage() {
        eprintln!(
            "Usage: FILEBOX_PASSWORD=<password> mount_dev <vault-root> <mount-point> \
             [--read-only] [--allow-other]"
        );
    }

    let args = std::env::args().skip(1);
    let mut vault_root: Option<PathBuf> = None;
    let mut mount_point: Option<PathBuf> = None;
    let mut read_only = false;
    let mut allow_other = false;
    for arg in args {
        match arg.as_str() {
            "--read-only" => read_only = true,
            "--allow-other" => allow_other = true,
            "-h" | "--help" => {
                usage();
                return;
            }
            other if other.starts_with('-') => {
                eprintln!("unknown option: {other}");
                usage();
                std::process::exit(2);
            }
            positional => {
                if vault_root.is_none() {
                    vault_root = Some(PathBuf::from(positional));
                } else if mount_point.is_none() {
                    mount_point = Some(PathBuf::from(positional));
                } else {
                    eprintln!("unexpected extra argument: {positional}");
                    usage();
                    std::process::exit(2);
                }
            }
        }
    }

    let (Some(vault_root), Some(mount_point)) = (vault_root, mount_point) else {
        usage();
        std::process::exit(2);
    };
    let password = match std::env::var("FILEBOX_PASSWORD") {
        Ok(password) if !password.is_empty() => password,
        _ => {
            eprintln!("FILEBOX_PASSWORD must be set to the vault password");
            std::process::exit(2);
        }
    };

    let session = match VaultManager::unlock(&vault_root, &password) {
        Ok(session) => session,
        Err(err) => {
            eprintln!("failed to unlock vault {}: {err}", vault_root.display());
            std::process::exit(1);
        }
    };
    let repo = VaultRepo::new(session);
    let config = VfsConfig {
        read_only,
        ..VfsConfig::default()
    };
    let vfs = Arc::new(Vfs::new(repo, config));

    let mut mount_config = MountConfig::new(&mount_point);
    mount_config.read_only = read_only;
    mount_config.allow_other = allow_other;
    let mount = match FuseMount::mount(vfs, mount_config) {
        Ok(mount) => mount,
        Err(err) => {
            eprintln!(
                "failed to mount FileBox at {}: {err}",
                mount_point.display()
            );
            std::process::exit(1);
        }
    };

    println!(
        "Mounted FileBox at {} (press Enter to unmount)",
        mount_point.display()
    );
    let mut line = String::new();
    let _ = std::io::stdin().read_line(&mut line);
    if let Err(err) = mount.unmount() {
        eprintln!("unmount reported an error: {err}");
        std::process::exit(1);
    }
    println!("Unmounted FileBox from {}", mount_point.display());
}

#[cfg(not(unix))]
fn main() {
    eprintln!("filebox-mount-fuse only supports Unix/Linux targets");
    std::process::exit(1);
}
