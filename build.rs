use std::{env, path::PathBuf, process::Command};

fn main() {
    let target = env::var("TARGET").unwrap_or_default();
    if target.ends_with("-windows-gnu") {
        // The GNU linker needs the CNG import library after static OpenSSL.
        println!("cargo:rustc-link-arg=-lbcrypt");
        embed_windows_icon(&target);
    }
}

fn embed_windows_icon(target: &str) {
    println!("cargo:rerun-if-changed=assets/blackcurrant.rc");
    println!("cargo:rerun-if-changed=assets/blackcurrant.ico");
    println!("cargo:rerun-if-env-changed=WINDRES");
    let linker_variable = format!(
        "CARGO_TARGET_{}_LINKER",
        target.replace('-', "_").to_uppercase()
    );
    println!("cargo:rerun-if-env-changed={linker_variable}");
    let default_tool = if cfg!(windows) {
        "windres.exe"
    } else {
        "windres"
    };
    let windres = env::var_os("WINDRES")
        .map(PathBuf::from)
        .or_else(|| {
            let linker = PathBuf::from(env::var_os(linker_variable)?);
            let stem = linker.file_stem()?.to_str()?;
            let prefix = stem.strip_suffix("gcc")?;
            let tool = linker.with_file_name(format!("{prefix}{default_tool}"));
            Some(tool)
        })
        .unwrap_or_else(|| PathBuf::from(default_tool));
    let object = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo provides OUT_DIR"))
        .join("blackcurrant-icon.o");
    let status = Command::new(&windres)
        .args(["-i", "assets/blackcurrant.rc", "-o"])
        .arg(&object)
        .status()
        .unwrap_or_else(|error| panic!("Could not run {}: {error}", windres.display()));
    assert!(
        status.success(),
        "windres failed to compile the BlackCurrant icon"
    );
    println!("cargo:rustc-link-arg={}", object.display());
}
