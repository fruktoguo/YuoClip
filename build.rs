fn main() {
    println!("cargo:rerun-if-changed=assets/clip.ico");
    println!("cargo:rerun-if-changed=assets/app.manifest");
    winresource::WindowsResource::new()
        .set_icon("assets/clip.ico")
        .set_manifest_file("assets/app.manifest")
        .set("ProductName", "YuoClip")
        .set("FileDescription", "YuoClip · 剪贴板管理器")
        .compile()
        .expect("Windows SDK resource compiler");
}
