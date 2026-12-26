//! Compiles the icon, manifest and version info with the Windows SDK's rc.exe.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe not found; building without icon, manifest and version info");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let v = std::env::var("CARGO_PKG_VERSION").unwrap();
    let commas = v.replace('.', ",");
    for (bin, about, kind) in
        [("bloodgit", "BloodGit", "1 24 \"assets/bloodgit.manifest\"\n"), ("bgit", "BloodGit command line", "")]
    {
        let script = out.join(format!("{bin}.rc"));
        let res = out.join(format!("{bin}.res"));
        std::fs::write(
            &script,
            format!(
                "1 ICON \"assets/bloodgit.ico\"\n{kind}1 VERSIONINFO\nFILEVERSION {commas},0\nPRODUCTVERSION {commas},0\nBEGIN\nBLOCK \"StringFileInfo\"\nBEGIN\nBLOCK \"040904b0\"\nBEGIN\nVALUE \"FileDescription\", \"{about}\"\nVALUE \"ProductName\", \"BloodGit\"\nVALUE \"FileVersion\", \"{v}\"\nVALUE \"ProductVersion\", \"{v}\"\nVALUE \"LegalCopyright\", \"MIT License\"\nEND\nEND\nBLOCK \"VarFileInfo\"\nBEGIN\nVALUE \"Translation\", 0x409, 1200\nEND\nEND\n"
            ),
        )
        .unwrap();
        let ok = Command::new(&rc).args(["/nologo", "/fo"]).arg(&res).arg(&script).status().is_ok_and(|s| s.success());
        assert!(ok, "rc.exe failed");
        println!("cargo:rustc-link-arg-bin={bin}={}", res.display());
    }
    // Our own manifest replaces the linker's default one.
    println!("cargo:rustc-link-arg-bin=bloodgit=/MANIFEST:NO");
}

fn find_rc() -> Option<PathBuf> {
    let base = Path::new(&std::env::var_os("ProgramFiles(x86)")?).join("Windows Kits\\10\\bin");
    let mut found: Vec<PathBuf> =
        std::fs::read_dir(base).ok()?.flatten().map(|e| e.path().join("x64\\rc.exe")).filter(|p| p.is_file()).collect();
    found.sort();
    found.pop()
}
