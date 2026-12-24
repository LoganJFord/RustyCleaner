fn main() {
    // The icon and the version block, on Windows builds only (the GNU toolchain uses windres).
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        embed_resource::compile("rustycleaner.rc", embed_resource::NONE).manifest_optional().unwrap();
    }
    println!("cargo:rerun-if-changed=rustycleaner.rc");
    println!("cargo:rerun-if-changed=assets/rustycleaner.ico");
}
