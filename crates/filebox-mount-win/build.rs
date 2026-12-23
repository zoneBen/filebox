//! Linker configuration for the Dokan user-mode DLL.
//!
//! `fileboxd.exe` imports `dokan2.dll` from the Dokan2 installation. Using
//! MSVC delay-load keeps that import optional so the daemon starts (and the
//! vault/sync features keep working) on machines where the Dokan2 driver has
//! not been installed yet; the DLL is only resolved if a mount is attempted.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        println!("cargo:rustc-link-arg=/DELAYLOAD:dokan2.dll");
        println!("cargo:rustc-link-arg=delayimp.lib");
    }
}
