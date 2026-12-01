mod clipboard;
mod server;

use std::{collections::HashSet, path::PathBuf, sync::Mutex, time::Duration};

use serde::Serialize;
use tauri::{
    ipc::CapabilityBuilder,
    menu::{Menu, MenuItem, PredefinedMenuItem, Submenu},
    webview::{DownloadEvent, NewWindowResponse, PermissionKind, PermissionResponse},
    AppHandle, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use tauri_plugin_opener::OpenerExt;
use url::Url;

const WINDOW: &str = "main";
const LOCAL_PAGE: &str = "tauri://localhost/index.html";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(crate) struct AppState {
    /// The server the window is on, or last was on.
    server: Mutex<Option<Url>>,
    /// Origins that already have a capability; it lasts until the app quits.
    granted: Mutex<HashSet<String>>,
}

impl AppState {
    /// Whether a page is on the current server's origin.
    fn is_server(&self, page: &Url) -> bool {
        let current = self.server.lock().unwrap();
        current
            .as_ref()
            .is_some_and(|s| server::origin(s) == server::origin(page))
    }
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum ConnectError {
    Invalid { message: String },
    Unreachable { host: String },
    Failed { message: String },
}

impl ConnectError {
    fn failed(e: impl ToString) -> Self {
        Self::Failed {
            message: e.to_string(),
        }
    }
}

fn config_path(app: &AppHandle) -> tauri::Result<PathBuf> {
    Ok(app.path().app_config_dir()?.join("config.json"))
}

#[tauri::command]
fn get_server(app: AppHandle) -> Option<String> {
    let path = config_path(&app).ok()?;
    server::load(&path).map(|url| url.to_string())
}

/// Saves the server and opens it in the window. `force` skips the reachability check.
#[tauri::command(async)]
fn connect(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    url: String,
    force: bool,
) -> Result<(), ConnectError> {
    let url = server::normalize(&url).map_err(|message| ConnectError::Invalid { message })?;
    if !force && !server::reachable(&url, CONNECT_TIMEOUT) {
        return Err(ConnectError::Unreachable {
            host: url.host_str().unwrap_or_default().to_string(),
        });
    }
    let path = config_path(&app).map_err(ConnectError::failed)?;
    server::save(&path, &url).map_err(ConnectError::failed)?;
    grant_clipboard(&app, &state, &url).map_err(ConnectError::failed)?;
    *state.server.lock().unwrap() = Some(url.clone());
    window.navigate(url).map_err(ConnectError::failed)
}

#[tauri::command]
fn forget_server(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    *state.server.lock().unwrap() = None;
    let path = config_path(&app).map_err(|e| e.to_string())?;
    server::forget(&path).map_err(|e| e.to_string())
}

/// Lets pages on the server's origin call the clipboard commands, and nothing else.
fn grant_clipboard(app: &AppHandle, state: &AppState, url: &Url) -> tauri::Result<()> {
    // Tauri's URL patterns cannot express IPv6 addresses: connect without the clipboard bridge
    if matches!(url.host(), Some(url::Host::Ipv6(_))) {
        return Ok(());
    }
    let origin = server::origin(url);
    let mut granted = state.granted.lock().unwrap();
    if granted.contains(&origin) {
        return Ok(());
    }
    app.add_capability(
        CapabilityBuilder::new(format!("neko-server-{}", granted.len()))
            .local(false)
            .remote(origin.clone())
            .window(WINDOW)
            .permission("allow-clipboard-read")
            .permission("allow-clipboard-write"),
    )?;
    granted.insert(origin);
    Ok(())
}

/// Plain http only for the saved server. Any https page is fine, since OAuth logins leave the
/// server and come back; those pages get no commands.
fn may_navigate(app: &AppHandle, url: &Url) -> bool {
    match url.scheme() {
        "tauri" | "https" | "about" | "blob" => true,
        "http" => app.state::<AppState>().is_server(url),
        _ => false,
    }
}

fn build_window(app: &AppHandle) -> tauri::Result<()> {
    let nav = app.clone();
    let opener = app.clone();
    WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::App("index.html".into()))
        .title("nekodesk")
        .inner_size(1280.0, 800.0)
        .min_inner_size(480.0, 320.0)
        .initialization_script(clipboard::SCRIPT)
        // neko takes dropped files itself
        .disable_drag_drop_handler()
        .on_navigation(move |url| may_navigate(&nav, url))
        .on_new_window(move |url, _| {
            if matches!(url.scheme(), "http" | "https") {
                let _ = opener.opener().open_url(url.as_str(), None::<&str>);
            }
            NewWindowResponse::Deny
        })
        // without a handler, wry grants camera and microphone to any page without asking
        .on_permission_request(|webview, kind| {
            let on_server = webview
                .url()
                .is_ok_and(|page| webview.state::<AppState>().is_server(&page));
            match kind {
                PermissionKind::Microphone if on_server => PermissionResponse::Default, // asks
                _ => PermissionResponse::Deny,
            }
        })
        .on_download(|webview, event| {
            if let DownloadEvent::Requested { destination, .. } = event {
                let Ok(dir) = webview.path().download_dir() else {
                    return false;
                };
                let name = destination.file_name().map(PathBuf::from);
                *destination = free_path(dir, name.unwrap_or_else(|| "download".into()));
            }
            true
        })
        .build()?;
    Ok(())
}

/// `dir/name`, or `dir/name (1)` and so on if that exists.
fn free_path(dir: PathBuf, name: PathBuf) -> PathBuf {
    let stem = name.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = name
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut path = dir.join(&name);
    let mut n = 1;
    while path.exists() {
        path = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    path
}

/// The default menu minus Close Window, so that Cmd+W can reach the remote desktop.
fn build_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let sep = || PredefinedMenuItem::separator(app);
    let change =
        MenuItem::with_id(app, "change-server", "Change Server…", true, Some("CmdOrCtrl+,"))?;
    // no shortcut: Cmd+R belongs to the remote desktop
    let reload = MenuItem::with_id(app, "reload", "Reload", true, None::<&str>)?;
    Menu::with_items(
        app,
        &[
            &Submenu::with_items(
                app,
                "nekodesk",
                true,
                &[
                    &PredefinedMenuItem::about(app, None, None)?,
                    &sep()?,
                    &change,
                    &sep()?,
                    &PredefinedMenuItem::hide(app, None)?,
                    &PredefinedMenuItem::hide_others(app, None)?,
                    &sep()?,
                    &PredefinedMenuItem::quit(app, None)?,
                ],
            )?,
            &Submenu::with_items(
                app,
                "Edit",
                true,
                &[
                    &PredefinedMenuItem::undo(app, None)?,
                    &PredefinedMenuItem::redo(app, None)?,
                    &sep()?,
                    &PredefinedMenuItem::cut(app, None)?,
                    &PredefinedMenuItem::copy(app, None)?,
                    &PredefinedMenuItem::paste(app, None)?,
                    &PredefinedMenuItem::select_all(app, None)?,
                ],
            )?,
            &Submenu::with_items(
                app,
                "View",
                true,
                &[&reload, &PredefinedMenuItem::fullscreen(app, None)?],
            )?,
        ],
    )
}

fn on_menu(app: &AppHandle, id: &str) {
    let Some(window) = app.get_webview_window(WINDOW) else {
        return;
    };
    let _ = match id {
        "change-server" => {
            // a query, not a fragment: it has to load the page even when already on it
            let page = format!("{LOCAL_PAGE}?change");
            window.navigate(page.parse().expect("valid local page URL"))
        }
        "reload" => window.reload(),
        _ => Ok(()),
    };
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::init())
        .manage(AppState::default())
        .menu(build_menu)
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
        .invoke_handler(tauri::generate_handler![
            get_server,
            connect,
            forget_server,
            clipboard::clipboard_read,
            clipboard::clipboard_write,
        ])
        .setup(|app| Ok(build_window(app.handle())?))
        .run(tauri::generate_context!())
        .expect("error while running nekodesk");
}
