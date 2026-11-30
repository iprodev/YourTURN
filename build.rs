//! Embeds the icon and version information into Windows executables.
//! Does nothing for other targets.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icon.ico")
        .set("ProductName", "YourTURN")
        .set("FileDescription", "YourTURN - WebRTC TURN server")
        .set("CompanyName", "Hemin Chawroka Yekshava")
        .set(
            "LegalCopyright",
            "Copyright (c) 2026 Hemin Chawroka Yekshava. MIT License.",
        )
        .set("ProductVersion", &version)
        .set("FileVersion", &version);

    if let Err(e) = res.compile() {
        // A missing resource compiler must not break the build; the program
        // just will not have an embedded icon.
        println!("cargo:warning=could not embed Windows icon/version info: {e}");
    }
}
