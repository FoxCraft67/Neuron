// No command is exposed to the webview: the phone app calls the plugin from its own Rust commands.
const COMMANDS: &[&str] = &[];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .build();
}
