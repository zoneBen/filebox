//! Keep `dokan2.dll` optional at process start.
//!
//! The daemon links `filebox-mount-win`, which imports `dokan2.dll` from the
//! Dokan2 driver installation. MSVC delay-load turns that import into a
//! runtime lookup so `fileboxd.exe` still starts (vaults, sync and Web UI
//! remain usable) when the driver is not installed yet.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg=/DELAYLOAD:dokan2.dll");
        println!("cargo:rustc-link-arg=delayimp.lib");
    }
}
