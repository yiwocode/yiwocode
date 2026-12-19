//! The shared builder supplies the verified Web distribution. Standalone
//! Cargo users can still build the API and CLI without a Node installation.
fn main() {
    println!("cargo::rustc-check-cfg=cfg(embedded_web)");
    println!("cargo::rerun-if-env-changed=YIWOCODE_EMBED_WEB");
    println!("cargo::rerun-if-changed=build.rs");
    if std::env::var_os("YIWOCODE_EMBED_WEB").as_deref() == Some(std::ffi::OsStr::new("1")) {
        println!("cargo::rustc-cfg=embedded_web");
        println!("cargo::rerun-if-changed=../../build/web/dist");
    }
}
