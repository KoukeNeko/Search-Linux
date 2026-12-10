//! Builds the web process extension, src/web_request.c, which Search keeps inside its binary and
//! writes out for WebKit at run time (extensions/web_request.rs). Without WebKitGTK's -dev files
//! it is left empty, and Search runs as before, without chrome.webRequest's events.
use std::{env, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=src/web_request.c");
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR")).join("web_request.so");
    let flags = Command::new("pkg-config").args(["--cflags", "--libs", "webkitgtk-web-process-extension-6.0"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    let built = flags.is_some_and(|flags| {
        Command::new(env::var("CC").unwrap_or_else(|_| "cc".into()))
            .args(["-shared", "-fPIC", "-O2", "-Wall", "-o"])
            .arg(&out)
            .arg("src/web_request.c")
            .args(flags.split_whitespace())
            .status()
            .is_ok_and(|s| s.success())
    });
    if !built {
        println!("cargo:warning=the web process extension was not built: chrome.webRequest's events will not fire");
        std::fs::write(&out, b"").expect("OUT_DIR is writable");
    }
}
