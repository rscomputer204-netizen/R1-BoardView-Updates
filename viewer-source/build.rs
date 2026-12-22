//! Embeds the R1 icon and version information in BoardViewer.exe.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/icon.ico")
            .set("ProductName", "R1 BoardViewer")
            .set("FileDescription", "R1 BoardViewer - R1 IT LAB")
            .set("CompanyName", "R1 IT LAB")
            .set("LegalCopyright", "R1 IT LAB")
            .set("OriginalFilename", "BoardViewer.exe");
        if let Err(error) = resource.compile() {
            println!("cargo:warning=Windows resources were not embedded: {error}");
        }
    }
}
