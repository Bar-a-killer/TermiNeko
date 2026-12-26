// Windows 執行檔內嵌橘貓圖示，讓檔案總管在程式第一次執行前就能顯示。
fn main() {
    println!("cargo:rerun-if-changed=assets/cat.ico");
    println!("cargo:rerun-if-env-changed=NEKO_VISIT_SERVICE");
    #[cfg(windows)]
    if std::env::var_os("CARGO_FEATURE_DESKTOP").is_some() {
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/cat.ico");
        resource.compile().expect("embed Windows icon");
    }
}
