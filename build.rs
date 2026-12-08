use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();

    if target == "windows" {
        embed_windows_icon();
    }

    // Only Linux needs the custom link order below. Windows and macOS let cef-dll-sys
    // link the wrapper and copy or load the runtime itself.
    if target != "linux" {
        return;
    }

    // Chromium's close() interposer in base/files/scoped_file_linux.cc resolves the
    // real libc close with dlsym(RTLD_NEXT, "close") and ImmediateCrash()es when it
    // gets NULL. RTLD_NEXT only searches objects loaded *after* libcef.so, so libcef
    // has to come before libc in the loader's global scope. The cef crate dlopen()s
    // libcef on Linux, which puts it last every time and crashes inside
    // cef_initialize. Linking it as a normal dependency instead makes it a DT_NEEDED
    // entry ahead of libc, which is the load order the interposer expects.
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    // <target>/<profile>/build/<pkg>-<hash>/out -> <target>/<profile>, where cef-dll-sys
    // copies the runtime libraries next to the binary.
    let bin_dir = Path::new(&out)
        .ancestors()
        .nth(3)
        .expect("binary directory")
        .to_path_buf();

    println!("cargo:rustc-link-search=native={}", bin_dir.display());
    println!("cargo:rustc-link-lib=dylib=cef");
    // Find libcef.so beside the executable at runtime, wherever the app is unpacked.
    println!("cargo:rustc-link-arg=-Wl,-rpath,$ORIGIN");
}

/// Windows takes the icon from the executable's resources, never from the window: CEF's
/// `set_window_icon` is Linux only, so a build with no icon resource shows the generic
/// blank page in Explorer, on the taskbar and in the title bar alike. rc.exe compiles
/// the .ico into a resource file and the linker folds it into the exe.
fn embed_windows_icon() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dir = root.join("packaging").join("windows");
    let rc_file = dir.join("app.rc");
    println!("cargo:rerun-if-changed={}", rc_file.display());
    println!("cargo:rerun-if-changed={}", dir.join("app.ico").display());

    let Some(rc) = find_rc() else {
        // Cross-compiling from Linux: there is no rc.exe to run and nothing to fix, so
        // say so and carry on. On a Windows host a missing rc.exe is a real problem and
        // failing here is the only thing that stops the icon quietly disappearing again.
        let host_is_windows = std::env::var("HOST").map(|h| h.contains("windows")).unwrap_or(false);
        let message = "rc.exe not found, so pokem-online.exe would ship without its icon";
        if host_is_windows {
            panic!("{message}: run the build from a Visual Studio developer prompt, or install the Windows SDK build tools");
        }
        println!("cargo:warning={message}");
        return;
    };

    let res = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("app.res");
    let status = Command::new(&rc)
        .arg("/nologo")
        .arg(format!("/fo{}", res.display()))
        .arg(&rc_file)
        .current_dir(&dir)
        .status();

    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg={}", res.display()),
        Ok(s) => panic!("rc.exe could not compile {} ({s})", rc_file.display()),
        Err(e) => panic!("could not run {} ({e})", rc.display()),
    }
}

/// rc.exe on PATH first, then the Windows SDK under Program Files, so a plain `cargo
/// build` works without opening a developer prompt.
fn find_rc() -> Option<PathBuf> {
    if let Ok(out) = Command::new("where").arg("rc.exe").output() {
        if out.status.success() {
            if let Some(line) = String::from_utf8_lossy(&out.stdout).lines().next() {
                let path = PathBuf::from(line.trim());
                if path.is_file() {
                    return Some(path);
                }
            }
        }
    }

    let kits = PathBuf::from(std::env::var_os("ProgramFiles(x86)")?).join("Windows Kits").join("10").join("bin");
    let mut versions: Vec<PathBuf> = std::fs::read_dir(kits)
        .ok()?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.is_dir())
        .collect();
    versions.sort();
    versions
        .into_iter()
        .rev()
        .map(|version| version.join("x64").join("rc.exe"))
        .find(|rc| rc.is_file())
}
