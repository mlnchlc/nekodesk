fn main() {
    // Declaring the commands puts them under Tauri's ACL: a page can only call the ones a
    // capability grants it. Local page: capabilities/default.json. neko server: lib.rs.
    let attributes = tauri_build::Attributes::new().app_manifest(
        tauri_build::AppManifest::new().commands(&[
            "get_server",
            "connect",
            "forget_server",
            "clipboard_read",
            "clipboard_write",
        ]),
    );
    tauri_build::try_build(attributes).expect("failed to run tauri-build");
}
