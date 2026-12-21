use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/webkit_host.m");
    println!("cargo:rerun-if-changed=src/messenger_macos.m");
    println!("cargo:rerun-if-changed=src/login_visibility.h");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let object = out.join("webkit_host.o");
    let messenger_object = out.join("messenger_macos.o");
    let library = out.join("librusty_teams_webkit.a");
    let arch = match env::var("CARGO_CFG_TARGET_ARCH").unwrap().as_str() {
        "aarch64" => "arm64",
        "x86_64" => "x86_64",
        _ => panic!("unsupported macOS architecture"),
    };
    let status = Command::new("xcrun")
        .args([
            "clang",
            "-fobjc-arc",
            "-fmodules",
            "-arch",
            arch,
            "-c",
            "src/webkit_host.m",
            "-o",
        ])
        .arg(&object)
        .status()
        .expect("run xcrun clang");
    assert!(status.success(), "compile WebKit host");
    let status = Command::new("xcrun")
        .args([
            "clang",
            "-fobjc-arc",
            "-fmodules",
            "-arch",
            arch,
            "-c",
            "src/messenger_macos.m",
            "-o",
        ])
        .arg(&messenger_object)
        .status()
        .expect("run xcrun clang for Messenger");
    assert!(status.success(), "compile Messenger WebKit view");
    let status = Command::new("xcrun")
        .args(["ar", "crs"])
        .arg(&library)
        .arg(&object)
        .arg(&messenger_object)
        .status()
        .expect("run xcrun ar");
    assert!(status.success(), "archive WebKit host");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=rusty_teams_webkit");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-lib=framework=WebKit");
}
