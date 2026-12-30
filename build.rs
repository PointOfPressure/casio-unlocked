/// The CG100+ files in payload/ (CGOS*.g3a and the [.]CG*.CGP parts, but for eActivity's [.]CGEACT.CGP), as a table for
/// src/payload.rs: which there are follows from packaging/cgplus/built-in.json (tools/pack-payload.sh), so a new part needs no change in the source.
fn cgplus_files() {
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let mut names: Vec<String> = std::fs::read_dir(root.join("payload"))
        .expect("payload/ is missing: tools/pack-payload.sh or tools/stub-payload.py")
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok()?.strip_suffix(".zst").map(str::to_string))
        .filter(|n| (n.starts_with("CGOS") && n.ends_with(".g3a")) || (part(n).starts_with("CG") && n.ends_with(".CGP") && part(n) != "CGEACT.CGP"))
        .collect();
    names.sort();
    let rows: String = names
        .iter()
        .map(|n| format!("({n:?}, include_bytes!({:?}).as_slice()),\n", root.join("payload").join(format!("{n}.zst"))))
        .collect();
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("cgplus_files.rs");
    std::fs::write(out, format!("&[\n{rows}]")).expect("writing cgplus_files.rs");
}

/// A part file's name without the dot that hides it on the calculator.
fn part(n: &str) -> &str {
    n.strip_prefix('.').unwrap_or(n)
}

fn main() {
    cgplus_files();
    let dotted = std::path::Path::new("payload/.CGEACT.CGP.zst").exists();
    println!("cargo:rustc-env=CG_EACT_PART={}CGEACT.CGP", if dotted { "." } else { "" });
    // tools/stub-payload.py: made-up files. A build with them is for tests and never opens a calculator (payload::STANDIN).
    println!("cargo:rustc-check-cfg=cfg(standin)");
    if std::path::Path::new("payload/STANDIN").exists() {
        println!("cargo:rustc-cfg=standin");
    }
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
