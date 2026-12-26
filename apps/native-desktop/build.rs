//! Embeds the application icon and version information into the Windows executable.

fn main() {
    println!("cargo:rerun-if-changed=app-icon/thoptera.ico");
    #[cfg(windows)]
    {
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("app-icon/thoptera.ico")
            .set("ProductName", "Thoptera")
            .set("FileDescription", "Thoptera")
            .set("CompanyName", "COIM");
        if let Err(error) = resource.compile() {
            panic!("could not embed the Windows application resources: {error}");
        }
    }
}
