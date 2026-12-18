use std::{env, path::PathBuf, process::Command};

fn main() {
    let config = slint_build::CompilerConfiguration::new()
        .with_style(
            if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
                "cupertino-light"
            } else {
                "fluent-light"
            }
            .into(),
        )
        .embed_resources(slint_build::EmbedResourcesKind::EmbedFiles);
    slint_build::compile_with_config("ui/main.slint", config).unwrap();
    if env::var("CARGO_CFG_TARGET_OS").unwrap() != "windows" {
        return;
    }
    println!("cargo:rerun-if-changed=assets/Gridbox.ico");
    println!("cargo:rerun-if-changed=assets/Gridbox.rc");
    println!("cargo:rerun-if-env-changed=GRIDBOX_RC_PREPROCESSOR");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let msvc = env::var("CARGO_CFG_TARGET_ENV").unwrap() == "msvc";
    let resource = out.join(if msvc { "icon.res" } else { "icon.o" });
    let mut cmd = Command::new(if msvc { "rc.exe" } else { "windres" });
    if msvc {
        cmd.args(["/nologo", "/fo"])
            .arg(&resource)
            .arg("assets/Gridbox.rc");
    } else {
        if let Ok(pre) = env::var("GRIDBOX_RC_PREPROCESSOR") {
            cmd.arg(format!("--preprocessor={pre}"));
        }
        cmd.args(["-O", "coff", "-i", "assets/Gridbox.rc", "-o"])
            .arg(&resource);
    }
    assert!(cmd
        .status()
        .expect("Install Windows SDK rc.exe or MinGW windres")
        .success());
    println!("cargo:rustc-link-arg={}", resource.display());
}
