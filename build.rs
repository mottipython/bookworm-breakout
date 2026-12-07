//! Gives the Windows executables their icon.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows") {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/icon.ico");
        // The same product name and version on every signed file, as the code signing policy asks.
        resource.set("ProductName", "Bookworm Breakout");
        resource.set("FileDescription", "Bookworm Breakout");
        resource.set("CompanyName", "Bookworm Breakout project");
        resource.set("LegalCopyright", "Motti Schleider, AGPL-3.0-or-later");
        if let Err(e) = resource.compile() {
            println!("cargo:warning=no icon: {e}");
        }
    }
}
