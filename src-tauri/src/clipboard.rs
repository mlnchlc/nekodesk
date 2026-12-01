//! Clipboard for the neko page. WebKit only lets a page use the clipboard right after a click or
//! key press, but neko syncs on window focus and on server messages. clipboard.js sends those
//! calls here instead.

use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_clipboard_manager::ClipboardExt;

use crate::{server, AppState};

pub const SCRIPT: &str = include_str!("clipboard.js");

/// Capabilities cannot be revoked at run time, so a server used earlier still has one. Only the
/// current server may use the clipboard.
fn check_origin(window: &WebviewWindow, state: &AppState) -> Result<(), String> {
    let page = window.url().map_err(|e| e.to_string())?;
    match &*state.server.lock().unwrap() {
        Some(current) if server::origin(current) == server::origin(&page) => Ok(()),
        _ => Err("this page may not use the clipboard".into()),
    }
}

#[tauri::command]
pub fn clipboard_read(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
) -> Result<String, String> {
    check_origin(&window, &state)?;
    if !window.is_focused().unwrap_or(false) {
        return Err("the window is not focused".into());
    }
    app.clipboard().read_text().map_err(|e| e.to_string())
}

#[tauri::command]
pub fn clipboard_write(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    text: String,
) -> Result<(), String> {
    check_origin(&window, &state)?;
    app.clipboard().write_text(text).map_err(|e| e.to_string())
}
