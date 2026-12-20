//! Only the shared builder supplies a versioned Web bundle. Plain Cargo builds
//! can still serve the API without Node or any on-disk distribution.

use sha2::{Digest, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const ASSETS: [&str; 3] = ["index.html", "app.js", "app.css"];

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Web inventory or version mismatch",
    )
}

fn embed(dist: &Path, output: &Path) -> io::Result<()> {
    if !dist.symlink_metadata()?.is_dir() {
        return Err(invalid());
    }
    let mut count = 0;
    for entry in fs::read_dir(dist)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            return Err(invalid());
        }
        count += 1;
    }
    if count != ASSETS.len() + 1 {
        return Err(invalid());
    }
    let mut expected = format!("yiwocode-web {}\n", env!("CARGO_PKG_VERSION"));
    let mut verified = Vec::new();
    for name in ASSETS {
        let data = fs::read_to_string(dist.join(name))?;
        if data.is_empty() || data.contains("sourceMappingURL") {
            return Err(invalid());
        }
        let digest = data_encoding::HEXLOWER.encode(&Sha256::digest(data.as_bytes()));
        expected.push_str(&format!("{name} {} {digest}\n", data.len()));
        verified.push((name, data));
    }
    if fs::read_to_string(dist.join("inventory.txt"))? != expected {
        return Err(invalid());
    }
    // Embed the checked bytes, without reopening paths in the staging tree.
    for (name, data) in verified {
        fs::write(output.join(name), data)?;
    }
    Ok(())
}

fn main() -> io::Result<()> {
    println!("cargo::rustc-check-cfg=cfg(embedded_web)");
    println!("cargo::rerun-if-env-changed=YIWOCODE_EMBED_WEB");
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var_os("YIWOCODE_EMBED_WEB").as_deref() == Some(std::ffi::OsStr::new("1")) {
        let output = PathBuf::from(std::env::var_os("OUT_DIR").ok_or_else(invalid)?);
        println!("cargo::rerun-if-changed=../../build/web/dist");
        embed(Path::new("../../build/web/dist"), &output)?;
        println!("cargo::rustc-cfg=embedded_web");
    }
    Ok(())
}
