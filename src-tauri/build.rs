fn main() {
    // The icons are embedded at compile time (exe resource + window icon): rebuild when they change.
    println!("cargo:rerun-if-changed=icons");
    // Without `desktop` the crate is a library of the phone app (mobile/): that app's own build script prepares
    // Tauri (config, capabilities); this crate never builds a window.
    if std::env::var_os("CARGO_FEATURE_DESKTOP").is_some() {
        tauri_build::build()
    }
}
