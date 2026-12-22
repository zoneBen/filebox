//! Embed the built `apps/web/dist` bundle into the crate without requiring
//! any external embed crate. Generates `OUT_DIR/assets.rs` with static bytes.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn collect(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.filter_map(|entry| entry.ok()).collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, base, out);
        } else if path.is_file() {
            if let Ok(rel) = path.strip_prefix(base) {
                let rel = rel
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/");
                out.push((rel, path));
            }
        }
    }
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn main() {
    println!("cargo:rerun-if-changed=../../apps/web/dist");
    println!("cargo:rerun-if-env-changed=FILEBOX_WEB_DIST");
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let dist = env::var("FILEBOX_WEB_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest.join("../../apps/web/dist"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let mut generated = String::new();
    generated.push_str("pub struct EmbeddedAsset {\n");
    generated.push_str("    pub path: &'static str,\n");
    generated.push_str("    pub content_type: &'static str,\n");
    generated.push_str("    pub bytes: &'static [u8],\n");
    generated.push_str("}\n\n");

    let mut files = Vec::new();
    if dist.is_dir() {
        collect(&dist, &dist, &mut files);
    }
    generated.push_str(&format!(
        "pub const HAS_FRONTEND: bool = {};\n",
        !files.is_empty()
    ));
    generated.push_str("pub static ASSETS: &[EmbeddedAsset] = &[\n");
    for (rel, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
        let literal_path = path.to_string_lossy().replace('\\', "/");
        generated.push_str("    EmbeddedAsset {\n");
        generated.push_str(&format!("        path: {},\n", rust_str(rel)));
        generated.push_str(&format!("        content_type: {:?},\n", content_type(rel)));
        generated.push_str(&format!(
            "        bytes: include_bytes!(r#\"{}\"#),\n",
            literal_path
        ));
        generated.push_str("    },\n");
    }
    generated.push_str("];\n");
    fs::write(out_dir.join("assets.rs"), generated).expect("write assets.rs");
}

fn rust_str(value: &str) -> String {
    format!("{:?}", value)
}
