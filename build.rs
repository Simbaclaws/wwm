fn main() {
    println!("cargo:rerun-if-changed=assets/wwm.ico");
    winresource::WindowsResource::new()
        .set_icon("assets/wwm.ico") // resource id 1, also loaded for the tray in main.rs
        .set("ProductName", "wwm")
        .set("FileDescription", "wwm - Windows Workspace Manager")
        .compile()
        .expect("could not embed the icon");
}
