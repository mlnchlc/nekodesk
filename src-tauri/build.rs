fn main() {
    // Declaring the commands puts them under Tauri's ACL: a page can only call the ones a
    // capability grants it. Local page: capabilities/default.json. neko server: lib.rs.
    let attributes = tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "list_servers",
            "save_server",
            "remove_server",
            "connect",
            "saved_login",
            "clipboard_read",
            "clipboard_write",
            "screen_changed",
        ]),
    );
    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}
