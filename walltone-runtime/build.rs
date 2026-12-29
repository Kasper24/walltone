//! Tells Windows what this program is made for: high-resolution screens, long
//! paths, and transparent child windows, which it refuses to older programs.

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        let manifest = embed_manifest::new_manifest(env!("CARGO_PKG_NAME"));
        embed_manifest::embed_manifest(manifest).expect("could not embed the manifest");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
