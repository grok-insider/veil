//! Embeds Windows PE resources (`veil.ico`, `VERSIONINFO`, and Per-Monitor-V2
//! application manifest) into `veil.exe` on Windows MSVC builds with zero extra
//! build-dependencies. No-op on non-Windows targets.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/windows/veil.ico");
    println!("cargo:rerun-if-changed=assets/windows/veil.exe.manifest");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        #[cfg(windows)]
        embed_windows_resources();
    }
}

#[cfg(windows)]
fn embed_windows_resources() {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());

    let ico = manifest_dir.join("assets/windows/veil.ico");
    let app_manifest = manifest_dir.join("assets/windows/veil.exe.manifest");
    if !ico.exists() || !app_manifest.exists() {
        panic!(
            "missing Windows resources: {} or {}",
            ico.display(),
            app_manifest.display()
        );
    }

    let pkg_ver = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.1.0".into());
    let mut parts = pkg_ver
        .split('.')
        .map(|s| s.split('-').next().unwrap_or("0").parse::<u16>().unwrap_or(0));
    let major = parts.next().unwrap_or(0);
    let minor = parts.next().unwrap_or(1);
    let patch = parts.next().unwrap_or(0);
    let ver_comma = format!("{major},{minor},{patch},0");
    let ver_dot = format!("{major}.{minor}.{patch}.0");

    let rc_escape = |p: &Path| p.to_string_lossy().replace('\\', "\\\\");
    let rc_content = format!(
        r#"1 ICON "{ico}"
1 24 "{manifest}"

1 VERSIONINFO
FILEVERSION {ver_comma}
PRODUCTVERSION {ver_comma}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "Fabrials\0"
            VALUE "FileDescription", "Veil - Freeze-first native screenshot and annotation tool\0"
            VALUE "FileVersion", "{ver_dot}\0"
            VALUE "InternalName", "veil\0"
            VALUE "LegalCopyright", "MIT License - Fabrials\0"
            VALUE "OriginalFilename", "veil.exe\0"
            VALUE "ProductName", "Veil\0"
            VALUE "ProductVersion", "{pkg_ver}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#,
        ico = rc_escape(&ico),
        manifest = rc_escape(&app_manifest),
    );

    let rc_path = out_dir.join("veil.rc");
    let res_path = out_dir.join("veil.res");
    std::fs::write(&rc_path, rc_content).expect("failed writing veil.rc");

    let Some(rc_exe) = find_rc_exe() else {
        println!(
            "cargo:warning=rc.exe not found; building veil.exe without embedded Windows icon/VERSIONINFO"
        );
        return;
    };

    let status = Command::new(&rc_exe)
        .arg("/nologo")
        .arg("/c")
        .arg("65001")
        .arg("/fo")
        .arg(&res_path)
        .arg(&rc_path)
        .status()
        .unwrap_or_else(|e| panic!("failed spawning {}: {e}", rc_exe.display()));

    if !status.success() {
        panic!("rc.exe failed with status {status}");
    }

    // Link only into the final `veil.exe` binary (not unit test harnesses).
    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}

#[cfg(windows)]
fn find_rc_exe() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
    use std::process::Command;

    if Command::new("rc.exe")
        .arg("/?")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok()
    {
        return Some(PathBuf::from("rc.exe"));
    }

    let arch = match std::env::var("CARGO_CFG_TARGET_ARCH").as_deref() {
        Ok("aarch64") => "arm64",
        Ok("x86") => "x86",
        _ => "x64",
    };

    if let Ok(bin_dir) = std::env::var("WindowsSdkVerBinPath") {
        let candidate = PathBuf::from(bin_dir).join(arch).join("rc.exe");
        if candidate.is_file() {
            return Some(candidate);
        }
    }

    let mut sdk_roots = Vec::new();
    if let Ok(sdk) = std::env::var("WindowsSdkDir") {
        sdk_roots.push(PathBuf::from(sdk).join("bin"));
    }
    sdk_roots.push(PathBuf::from(r"C:\Program Files (x86)\Windows Kits\10\bin"));
    sdk_roots.push(PathBuf::from(r"C:\Program Files\Windows Kits\10\bin"));

    for root in sdk_roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        for dir in versions.into_iter().rev() {
            let candidate = dir.join(arch).join("rc.exe");
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}
