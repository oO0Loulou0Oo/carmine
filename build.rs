use std::path::{Path, PathBuf};
use std::process::Command;

fn run(cmd: &mut Command) {
    let status = cmd.status().unwrap_or_else(|e| panic!("{cmd:?}: {e} (clang, lld and llvm are needed)"));
    assert!(status.success(), "{cmd:?} failed");
}

/// The small Windows program that asks winexboxauth for the account's items.
fn build_helper(out: &Path) {
    let (def, lib, obj, exe) = (out.join("kernel32.def"), out.join("kernel32.lib"), out.join("helper.o"), out.join("helper.exe"));
    std::fs::write(&def, "LIBRARY kernel32.dll\nEXPORTS\nLoadLibraryA\nGetProcAddress\nGetCommandLineA\nExitProcess\nCreateFileW\nReadFile\nWriteFile\nCloseHandle\nGetEnvironmentVariableW\nMoveFileExW\n").unwrap();
    let flag = |name: &str, p: &Path| format!("/{name}:{}", p.display());
    run(Command::new("llvm-dlltool").args(["-m", "i386:x86-64", "-d"]).arg(&def).arg("-l").arg(&lib));
    run(Command::new("clang")
        .args(["--target=x86_64-windows-gnu", "-O2", "-ffreestanding", "-fno-stack-protector", "-c", "src/helper.c", "-o"])
        .arg(&obj));
    run(Command::new("lld-link").args(["/subsystem:console", "/entry:start"]).arg(flag("out", &exe)).arg(&obj).arg(&lib));
}

fn main() {
    println!("cargo:rerun-if-changed=src/helper.c");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    build_helper(&out);
    slint_build::compile("ui/app.slint").unwrap();
}
