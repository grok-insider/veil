//! Gives veil.exe its icon, version, manifest and stack. The other systems keep theirs elsewhere.

use std::env;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

const ICON: &str = "assets/windows/veil.ico";
const MANIFEST: &str = "assets/windows/veil.exe.manifest";

fn main() {
    for file in ["build.rs", ICON, MANIFEST] {
        println!("cargo::rerun-if-changed={file}");
    }
    if var("CARGO_CFG_TARGET_OS") != "windows" {
        return;
    }
    // As on Linux. Without optimisation the 1 MB of Windows is not enough to open a window.
    println!("cargo::rustc-link-arg-bins=/STACK:8388608");

    let out = PathBuf::from(var("OUT_DIR"));
    let (source, compiled) = (out.join("veil.rc"), out.join("veil.res"));
    fs::write(&source, resources()).expect("the build folder can be written");

    let mut compiler = resource_compiler();
    let done = compiler
        .args(["/c", "65001", "/fo"])
        .args([&compiled, &source])
        .status();
    match done {
        Ok(status) => assert!(status.success(), "{compiler:?} failed: {status}"),
        Err(err) if err.kind() == ErrorKind::NotFound => {
            let name = compiler.get_program().display();
            println!(
                "cargo::warning=there is no {name}: veil.exe gets no icon, version or manifest"
            );
            return;
        }
        Err(err) => panic!("{compiler:?} did not start: {err}"),
    }
    println!("cargo::rustc-link-arg-bins={}", compiled.display());
}

fn var(name: &str) -> String {
    env::var(name).unwrap_or_else(|err| panic!("{name}: {err}"))
}

fn resources() -> String {
    let folder = PathBuf::from(var("CARGO_MANIFEST_DIR"));
    let quoted = |file: &str| format!("{:?}", folder.join(file));
    let version = var("CARGO_PKG_VERSION");
    let number = ["MAJOR", "MINOR", "PATCH"].map(|part| var(&format!("CARGO_PKG_VERSION_{part}")));
    let number = number.join(",");
    format!(
        r#"1 ICON {icon}
1 24 {manifest}
1 VERSIONINFO
FILEVERSION {number},0
PRODUCTVERSION {number},0
FILEOS 0x40004
FILETYPE 1
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "Fabrials"
            VALUE "FileDescription", "Veil"
            VALUE "FileVersion", "{version}"
            VALUE "InternalName", "veil"
            VALUE "LegalCopyright", "MIT License, Fabrials"
            VALUE "OriginalFilename", "veil.exe"
            VALUE "ProductName", "Veil"
            VALUE "ProductVersion", "{version}"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#,
        icon = quoted(ICON),
        manifest = quoted(MANIFEST),
    )
}

/// The one of the Windows SDK, or the one of LLVM where there is none.
fn resource_compiler() -> Command {
    if cfg!(windows) {
        let mut compiler = Command::new(sdk_compiler().unwrap_or_else(|| "rc.exe".into()));
        compiler.arg("/nologo");
        return compiler;
    }
    let mut compiler = Command::new("llvm-rc");
    // It would need clang for that, and there is nothing to preprocess.
    compiler.arg("/no-preprocess");
    compiler
}

/// `rc.exe` of the newest Windows SDK. Only the prompts of Visual Studio have it on their path.
fn sdk_compiler() -> Option<PathBuf> {
    let host = if var("HOST").starts_with("aarch64") {
        "arm64"
    } else {
        "x64"
    };
    let kits = [r"C:\Program Files (x86)", r"C:\Program Files"]
        .map(|programs| Path::new(programs).join(r"Windows Kits\10\bin"));
    kits.iter()
        .filter_map(|kit| fs::read_dir(kit).ok())
        .flatten()
        .filter_map(|version| Some(version.ok()?.path().join(host).join("rc.exe")))
        .filter(|compiler| compiler.is_file())
        .max()
}
