fn main() {
    // Embed our own manifest (PerMonitorV2 DPI awareness + Common-Controls v6,
    // which Tauri needs for native dialogs) instead of tauri-build's default.
    let windows = tauri_build::WindowsAttributes::new().app_manifest(include_str!("app.manifest"));
    let attrs = tauri_build::Attributes::new().windows_attributes(windows);
    if let Err(e) = tauri_build::try_build(attrs) {
        panic!("tauri-build failed: {e:#}");
    }
}
