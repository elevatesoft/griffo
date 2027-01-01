use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    for path in [
        "windows/Griffo.rc",
        "windows/Griffo.ico",
        "windows/Griffo-dark.ico",
        "windows/Griffo.manifest",
        "Cargo.lock",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    println!("cargo:rerun-if-env-changed=GRIFFO_WINDOWS_NOTICES");
    println!("cargo:rerun-if-env-changed=RC");

    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let compiled = out.join("Griffo.res");
    fs::write(out.join("version.h"), version_header()).expect("write Windows version details");
    let status = Command::new(rc())
        .current_dir("windows")
        .arg("/nologo")
        .arg("/i")
        .arg(&out)
        .arg("/fo")
        .arg(&compiled)
        .arg("Griffo.rc")
        .status()
        .expect("Windows SDK resource compiler (rc.exe) is required");
    assert!(status.success(), "Windows icon resource compilation failed");
    println!("cargo:rustc-link-arg={}", compiled.display());

    let notice = out.join("notices.zip");
    if let Some(path) = env::var_os("GRIFFO_WINDOWS_NOTICES").map(PathBuf::from) {
        println!("cargo:rerun-if-changed={}", path.display());
        fs::copy(path, notice).expect("copy locked Windows license archive");
    } else {
        assert_ne!(
            env::var("PROFILE").as_deref(),
            Ok("release"),
            "Use scripts/build-windows.ps1 to generate the locked Windows license archive"
        );
        fs::write(notice, []).expect("initialize debug license placeholder");
    }
}

fn version_header() -> String {
    let part = |name: &str| env::var(format!("CARGO_PKG_VERSION_{name}")).unwrap();
    format!(
        "#define GRIFFO_VERSION {},{},{},0\n#define GRIFFO_VERSION_TEXT \"{}\"\n",
        part("MAJOR"),
        part("MINOR"),
        part("PATCH"),
        env::var("CARGO_PKG_VERSION").unwrap(),
    )
}

fn rc() -> PathBuf {
    if let Some(rc) = env::var_os("RC") {
        return rc.into();
    }
    if let Some(sdk) = env::var_os("WindowsSdkDir") {
        let version = env::var("WindowsSDKVersion").unwrap_or_default();
        let rc = Path::new(&sdk).join("bin").join(version).join("x64/rc.exe");
        if rc.is_file() {
            return rc;
        }
    }
    if let Some(programs) = env::var_os("ProgramFiles(x86)") {
        let bin = Path::new(&programs).join("Windows Kits/10/bin");
        if let Ok(versions) = fs::read_dir(bin)
            && let Some(rc) = versions
                .filter_map(Result::ok)
                .map(|entry| entry.path().join("x64/rc.exe"))
                .filter(|path| path.is_file())
                .max()
        {
            return rc;
        }
    }
    PathBuf::from("rc.exe")
}
