fn main() {
    println!("cargo:rerun-if-changed=assets/windows/app.rc");
    println!("cargo:rerun-if-changed=assets/windows/app.manifest");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=payload");
    // Icon + admin manifest. Uses rc.exe on Windows, llvm-rc / windres when cross-building.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let v = |k: &str| std::env::var(k).unwrap();
        let defs = [
            format!("VER_MAJOR={}", v("CARGO_PKG_VERSION_MAJOR")),
            format!("VER_MINOR={}", v("CARGO_PKG_VERSION_MINOR")),
            format!("VER_PATCH={}", v("CARGO_PKG_VERSION_PATCH")),
            format!("VER_STRING=\\\"{}\\\"", v("CARGO_PKG_VERSION")),
        ];
        embed_resource::compile("assets/windows/app.rc", &defs)
            .manifest_required()
            .expect("embedding the icon and admin manifest");
    }
}
