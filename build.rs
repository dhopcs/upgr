//! Gives the Windows executables their icon, manifest and version information.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=assets/windows");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let version = |part: &str| {
        let value = std::env::var(format!("CARGO_PKG_VERSION_{part}")).unwrap_or_default();
        format!("UPGR_VERSION_{part}={value}")
    };
    let macros = ["MAJOR", "MINOR", "PATCH"].map(version);
    // Without a resource compiler (checking a Windows build from another
    // system, say) the executables still work, just without an icon.
    if let Err(err) = embed_resource::compile("assets/windows/upgr.rc", &macros).manifest_optional()
    {
        println!("cargo::warning=building without Windows resources: {err}");
    }
}
