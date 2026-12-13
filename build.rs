use std::{env, path::PathBuf, process::Command};
fn main() {
    for path in ["web", "pulse.ico", "pulse.rc", "compress.ps1"] {
        println!("cargo:rerun-if-changed={path}");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let ok = Command::new("pwsh.exe")
        .args(["-NoProfile", "-NonInteractive", "-File", "compress.ps1"])
        .arg(&out)
        .status()
        .expect("PowerShell is required to compress assets");
    assert!(ok.success(), "Web assets could not be compressed");
    let res = out.join("pulse.res");
    if Command::new("rc.exe")
        .args(["/nologo", "/fo"])
        .arg(&res)
        .arg("pulse.rc")
        .status()
        .is_ok_and(|s| s.success())
    {
        println!("cargo:rustc-link-arg={}", res.display());
    } else {
        println!("cargo:warning=rc.exe was not found, building without an application icon");
    }
}
