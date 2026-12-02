mod clipboard;
mod keychain;
mod screen;
mod server;

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Mutex,
    },
    thread,
    time::Duration,
};

use serde::Serialize;
use server::{Config, Server};
use tauri::{
    ipc::CapabilityBuilder,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu},
    webview::{
        Color, DownloadEvent, NewWindowResponse, PageLoadEvent, PermissionKind, PermissionResponse,
    },
    AppHandle, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_window_state::StateFlags;
use url::Url;

const WINDOW: &str = "main";
const LOCAL_PAGE: &str = "tauri://localhost/index.html";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long quitting waits for the page to close its connection.
const QUIT_TIMEOUT: Duration = Duration::from_secs(1);
/// Then, for the closing messages to leave.
const QUIT_FLUSH: Duration = Duration::from_millis(200);
const STREAM_SCRIPT: &str = include_str!("stream.js");
const LOGIN_SCRIPT: &str = include_str!("login.js");
/// Shown until a page has drawn itself, so that the window does not flash white.
const BACKGROUND: Color = Color(31, 32, 35, 255);

#[derive(Default)]
pub(crate) struct AppState {
    /// What is in config.json. It is saved while still locked, so writes cannot cross.
    config: Mutex<Config>,
    /// The address of the server the window is on, or last was on.
    server: Mutex<Option<Url>>,
    /// Origins that already have a capability; it lasts until the app quits.
    granted: Mutex<HashSet<String>>,
    /// Some web page has loaded: the server's, or one it sent us to.
    arrived: AtomicBool,
    /// Off at every start.
    show_stats: AtomicBool,
    quitting: AtomicBool,
    /// What the server's page last said about its screen; reset by every page load.
    screen: Mutex<screen::Screen>,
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

/// Changes the config and saves it.
fn update<R>(app: &AppHandle, change: impl FnOnce(&mut Config) -> R) -> Result<R, String> {
    let path = config_path(app).map_err(|e| e.to_string())?;
    let state = app.state::<AppState>();
    let mut config = state.config.lock().unwrap();
    let result = change(&mut config);
    server::save(&path, &config).map_err(|e| format!("could not save the settings: {e}"))?;
    Ok(result)
}

#[derive(Serialize)]
struct ServerView {
    url: String,
    label: String,
    name: String,
    username: String,
    has_password: bool,
}

#[derive(Serialize)]
struct ServerList {
    servers: Vec<ServerView>,
    current: Option<String>,
}

#[tauri::command]
fn list_servers(state: State<'_, AppState>) -> ServerList {
    let config = state.config.lock().unwrap();
    ServerList {
        servers: config
            .servers
            .iter()
            .map(|s| ServerView {
                url: s.url.clone(),
                label: s.label(),
                name: s.name.clone(),
                username: s.username.clone(),
                has_password: s.has_password,
            })
            .collect(),
        current: config.current.clone(),
    }
}

/// Adds a server, or changes the one at `original`. A `usr` or `pwd` in the address counts as
/// typed into the fields, and leaves the address. `password: None` keeps a saved password.
/// Returns the server's address as saved.
#[allow(clippy::too_many_arguments)]
#[tauri::command(async)]
fn save_server(
    app: AppHandle,
    state: State<'_, AppState>,
    original: Option<String>,
    url: String,
    name: String,
    username: String,
    password: Option<String>,
    forget_password: bool,
) -> Result<String, ConnectError> {
    let invalid = |message: &str| ConnectError::Invalid {
        message: message.into(),
    };
    let parsed = server::normalize(&url).map_err(|message| ConnectError::Invalid { message })?;
    let (clean, url_user, url_pass) = server::split_login(&parsed);
    let key = clean.to_string();
    let username = Some(username.trim().to_string())
        .filter(|u| !u.is_empty())
        .or(url_user)
        .unwrap_or_default();
    let password = password.filter(|p| !p.is_empty()).or(url_pass);
    if password.is_some() && username.is_empty() {
        return Err(invalid("Enter the login name that goes with the password."));
    }

    let old = {
        let config = state.config.lock().unwrap();
        if original.as_deref() != Some(key.as_str()) && config.get(&key).is_some() {
            return Err(invalid("That server is already in your list."));
        }
        original.as_deref().and_then(|o| config.get(o)).cloned()
    };

    // the Keychain first, so that a failure there changes nothing
    let had_password = old.as_ref().is_some_and(|o| o.has_password);
    let has_password = if let Some(password) = &password {
        keychain::set(&key, password).map_err(ConnectError::failed)?;
        true
    } else if forget_password || username.is_empty() || !had_password {
        false
    } else if old.as_ref().is_some_and(|o| o.url != key) {
        // the address changed: the password moves with it
        let moved = keychain::get(&old.as_ref().unwrap().url).map_err(ConnectError::failed)?;
        match moved {
            Some(p) => keychain::set(&key, &p).map(|_| true).map_err(ConnectError::failed)?,
            None => false,
        }
    } else {
        true
    };
    if let Some(old) = old.as_ref().filter(|o| o.has_password) {
        if old.url != key || !has_password {
            let _ = keychain::delete(&old.url);
        }
    }

    let entry = Server {
        url: key.clone(),
        name: name.trim().to_string(),
        username,
        has_password,
    };
    update(&app, |config| {
        let at = original
            .as_deref()
            .and_then(|o| config.servers.iter().position(|s| s.url == o));
        match at {
            Some(i) => config.servers[i] = entry,
            None => config.servers.push(entry),
        }
        if original.is_some() && config.current == original {
            config.current = Some(key.clone());
        }
    })
    .map_err(ConnectError::failed)?;
    refresh_servers_menu(&app);
    Ok(key)
}

#[tauri::command(async)]
fn remove_server(app: AppHandle, state: State<'_, AppState>, url: String) -> Result<(), String> {
    let had_password = update(&app, |config| {
        let had = config.get(&url).is_some_and(|s| s.has_password);
        config.remove(&url);
        had
    })?;
    {
        let mut current = state.server.lock().unwrap();
        if current.as_ref().is_some_and(|c| c.as_str() == url) {
            *current = None;
        }
    }
    refresh_servers_menu(&app);
    if had_password {
        keychain::delete(&url)?;
    }
    Ok(())
}

/// Opens a saved server. `force` skips the reachability check.
#[tauri::command(async)]
fn connect(
    app: AppHandle,
    state: State<'_, AppState>,
    url: String,
    force: bool,
) -> Result<(), ConnectError> {
    let server = state.config.lock().unwrap().get(&url).cloned();
    let server = server.ok_or(ConnectError::Invalid {
        message: "That server is not in your list.".into(),
    })?;
    let address = server.url().ok_or(ConnectError::Invalid {
        message: "That address isn't valid.".into(),
    })?;
    if !force && !server::reachable(&address, CONNECT_TIMEOUT) {
        return Err(ConnectError::Unreachable {
            host: address.host_str().unwrap_or_default().to_string(),
        });
    }
    open_server(&app, &server, false).map_err(ConnectError::failed)
}

#[derive(Serialize)]
struct Login {
    username: String,
    password: String,
}

/// For login.js on the current server's page.
#[tauri::command(async)]
fn saved_login(window: WebviewWindow, state: State<'_, AppState>) -> Result<Option<Login>, String> {
    let page = window.url().map_err(|e| e.to_string())?;
    if !state.is_server(&page) {
        return Err("this page may not use the saved login".into());
    }
    let server = {
        let current = state.server.lock().unwrap();
        let config = state.config.lock().unwrap();
        current.as_ref().and_then(|c| config.get(c.as_str()).cloned())
    };
    let Some(server) = server.filter(|s| s.has_password) else {
        return Ok(None);
    };
    Ok(keychain::get(&server.url)?.map(|password| Login {
        username: server.username,
        password,
    }))
}

/// Neko's page reports the remote screen sizes for the Resolution menu.
#[tauri::command]
fn screen_changed(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    report: screen::Report,
) -> Result<(), String> {
    clipboard::check_origin(&window, &state)?;
    let screen = screen::choose(report);
    let mut last = state.screen.lock().unwrap();
    if *last != screen {
        *last = screen;
        drop(last);
        refresh_resolution_menu(&app);
    }
    Ok(())
}

/// Lets pages on the server's origin use the clipboard, get the saved login and report the screen
/// size, and nothing else.
fn grant_server_commands(app: &AppHandle, state: &AppState, url: &Url) -> tauri::Result<()> {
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
            .permission("allow-clipboard-write")
            .permission("allow-saved-login")
            .permission("allow-screen-changed"),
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

/// Tells stream.js what is turned on.
fn apply_settings(window: &WebviewWindow) {
    let state = window.state::<AppState>();
    if !window.url().is_ok_and(|page| state.is_server(&page)) {
        return;
    }
    let _ = window.eval(format!(
        "window.__nekodesk?.set({{ pause: {}, stats: {} }})",
        state.config.lock().unwrap().pause_when_hidden,
        state.show_stats.load(Ordering::Relaxed),
    ));
}

/// Opens the server in the window straight away. With `check`, the window goes to the local page
/// if the server turns out not to answer before any page has loaded.
fn open_server(app: &AppHandle, server: &Server, check: bool) -> tauri::Result<()> {
    let (Some(address), Some(open)) = (server.url(), server.open_url()) else {
        return Ok(());
    };
    let state = app.state::<AppState>();
    grant_server_commands(app, &state, &address)?;
    *state.server.lock().unwrap() = Some(address.clone());
    state.arrived.store(false, Ordering::Relaxed);
    if let Err(e) = update(app, |config| config.current = Some(server.url.clone())) {
        eprintln!("{e}");
    }
    refresh_servers_menu(app);

    let title = server.label();
    match app.get_webview_window(WINDOW) {
        Some(window) => {
            window.set_title(&title)?;
            window.navigate(open)?;
        }
        None => build_window(app, WebviewUrl::External(open), &title)?,
    }
    if !check {
        return Ok(());
    }

    let app = app.clone();
    thread::spawn(move || {
        if server::reachable(&address, CONNECT_TIMEOUT) {
            return;
        }
        // on the main thread, like page loads, so that the two cannot cross
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            let state = handle.state::<AppState>();
            let still = state.server.lock().unwrap().as_ref() == Some(&address);
            if still && !state.arrived.load(Ordering::Relaxed) {
                open_local(&handle, "?unreachable");
            }
        });
    });
    Ok(())
}

fn start(app: &AppHandle) -> tauri::Result<()> {
    let mut config = server::load(&config_path(app)?);
    let moved = config.migrate();
    if let Some((url, password)) = &moved {
        if let Err(e) = keychain::set(url, password) {
            eprintln!("could not move the saved password to the Keychain: {e}");
            if let Some(server) = config.get_mut(url) {
                server.has_password = false;
            }
        }
    }
    let state = app.state::<AppState>();
    *state.config.lock().unwrap() = config.clone();
    if moved.is_some() || config.current.is_some() && config.current().is_none() {
        // the password leaves the file now
        if let Err(e) = update(app, |_| ()) {
            eprintln!("{e}");
        }
    }
    app.state::<MenuItems>()
        .pause
        .set_checked(config.pause_when_hidden)?;
    refresh_servers_menu(app);

    match config.current() {
        Some(server) => open_server(app, server, true),
        None => build_window(app, WebviewUrl::App("index.html".into()), "nekodesk"),
    }
}

/// Lets neko's page close its connection, then quits. Within a second either way: a page that
/// does not answer only means the server notices a few seconds later.
fn quit(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.quitting.swap(true, Ordering::SeqCst) {
        return;
    }
    let window = app.get_webview_window(WINDOW);
    let on_server = window
        .as_ref()
        .is_some_and(|w| w.url().is_ok_and(|page| state.is_server(&page)));
    let (done, closed) = mpsc::channel();
    let asked = on_server
        && window.is_some_and(|w| {
            w.eval_with_callback("window.__nekodesk?.quit() ?? false", move |_| {
                let _ = done.send(());
            })
            .is_ok()
        });
    let app = app.clone();
    thread::spawn(move || {
        if asked && closed.recv_timeout(QUIT_TIMEOUT).is_ok() {
            thread::sleep(QUIT_FLUSH);
        }
        app.exit(0);
    });
}

/// `query` selects what the local page shows. It is not a fragment, because the page has to load
/// even when it is already open.
fn open_local(app: &AppHandle, query: &str) {
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.set_title("nekodesk");
        let page = format!("{LOCAL_PAGE}{query}");
        let _ = window.navigate(page.parse().expect("valid local page URL"));
    }
}

fn build_window(app: &AppHandle, url: WebviewUrl, title: &str) -> tauri::Result<()> {
    let nav = app.clone();
    let opener = app.clone();
    WebviewWindowBuilder::new(app, WINDOW, url)
        .title(title)
        .inner_size(1280.0, 800.0)
        .min_inner_size(480.0, 320.0)
        .background_color(BACKGROUND)
        .initialization_script(clipboard::SCRIPT)
        .initialization_script(STREAM_SCRIPT)
        .initialization_script(LOGIN_SCRIPT)
        .on_page_load(|window, page| match page.event() {
            PageLoadEvent::Started => {
                let state = window.state::<AppState>();
                if matches!(page.url().scheme(), "http" | "https") {
                    state.arrived.store(true, Ordering::Relaxed);
                }
                // the new page reports again once it is connected
                *state.screen.lock().unwrap() = Default::default();
                refresh_resolution_menu(window.app_handle());
            }
            PageLoadEvent::Finished => apply_settings(&window),
        })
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

struct MenuItems {
    servers: Submenu<tauri::Wry>,
    resolution: Submenu<tauri::Wry>,
    pause: CheckMenuItem<tauri::Wry>,
    stats: CheckMenuItem<tauri::Wry>,
}

/// One item per saved server, the current one ticked, then Add and Manage.
fn refresh_servers_menu(app: &AppHandle) {
    let fill = || -> tauri::Result<()> {
        let menu = &app.state::<MenuItems>().servers;
        for item in menu.items()? {
            menu.remove(&item)?;
        }
        let config = app.state::<AppState>().config.lock().unwrap().clone();
        for server in &config.servers {
            let on = config.current.as_deref() == Some(server.url.as_str());
            let id = format!("server:{}", server.url);
            menu.append(&CheckMenuItem::with_id(app, id, server.label(), true, on, None::<&str>)?)?;
        }
        if !config.servers.is_empty() {
            menu.append(&PredefinedMenuItem::separator(app)?)?;
        }
        menu.append(&MenuItem::with_id(app, "add-server", "Add Server…", true, None::<&str>)?)?;
        let manage = MenuItem::with_id(app, "manage-servers", "Manage Servers…", true, Some("CmdOrCtrl+,"))?;
        menu.append(&manage)
    };
    if let Err(e) = fill() {
        eprintln!("could not update the Servers menu: {e}");
    }
}

/// Fit Window and Highest Quality, then every size neko offers with the current one ticked. Only
/// admins get the list; anyone else sees the current size, greyed out.
fn refresh_resolution_menu(app: &AppHandle) {
    let fill = || -> tauri::Result<()> {
        let menu = &app.state::<MenuItems>().resolution;
        for item in menu.items()? {
            menu.remove(&item)?;
        }
        let screen = app.state::<AppState>().screen.lock().unwrap().clone();
        let note = |text: &str| MenuItem::new(app, text, false, None::<&str>);
        if screen.sizes.is_empty() {
            match screen.current {
                Some(size) => {
                    menu.append(&note(&size.label())?)?;
                    menu.append(&note("Only a neko admin can change it")?)?;
                }
                None => menu.append(&note("Not connected")?)?,
            }
            return Ok(());
        }
        let pick = |text: &str, size: Option<screen::Size>| -> tauri::Result<MenuItem<tauri::Wry>> {
            match size {
                Some(size) => {
                    let label = format!("{text}: {}", size.label());
                    MenuItem::with_id(app, size.alias(text), label, true, None::<&str>)
                }
                None => note(text),
            }
        };
        menu.append(&pick("Fit Window", screen.fit)?)?;
        menu.append(&pick("Highest Quality", screen.best)?)?;
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        for size in &screen.sizes {
            let on = screen.current == Some(*size);
            let item = CheckMenuItem::with_id(app, size.id(), size.label(), true, on, None::<&str>)?;
            menu.append(&item)?;
        }
        Ok(())
    };
    if let Err(e) = fill() {
        eprintln!("could not update the Resolution menu: {e}");
    }
}

/// The default menu minus Close Window, so that Cmd+W can reach the remote desktop.
fn build_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let sep = || PredefinedMenuItem::separator(app);
    let servers = Submenu::with_id(app, "servers", "Servers", true)?;
    // no shortcut: Cmd+R belongs to the remote desktop
    let reload = MenuItem::with_id(app, "reload", "Reload", true, None::<&str>)?;
    let check = |id, text, on| CheckMenuItem::with_id(app, id, text, true, on, None::<&str>);
    let pause = check("pause", "Pause Video When Hidden", true)?;
    let stats = check("stats", "Stream Statistics", false)?;
    let resolution = Submenu::with_id(app, "resolution", "Resolution", true)?;
    resolution.append(&MenuItem::new(app, "Not connected", false, None::<&str>)?)?;
    app.manage(MenuItems {
        servers: servers.clone(),
        resolution: resolution.clone(),
        pause: pause.clone(),
        stats: stats.clone(),
    });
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
                    &PredefinedMenuItem::hide(app, None)?,
                    &PredefinedMenuItem::hide_others(app, None)?,
                    &sep()?,
                    &MenuItem::with_id(app, "quit", "Quit nekodesk", true, Some("CmdOrCtrl+Q"))?,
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
                &[
                    &reload,
                    &PredefinedMenuItem::fullscreen(app, None)?,
                    &sep()?,
                    &resolution,
                    &sep()?,
                    &pause,
                    &stats,
                ],
            )?,
            &servers,
        ],
    )
}

fn on_menu(app: &AppHandle, id: &str) {
    if id == "quit" {
        return quit(app);
    }
    let Some(window) = app.get_webview_window(WINDOW) else {
        return;
    };
    let state = app.state::<AppState>();
    let items = app.state::<MenuItems>();
    match id {
        "manage-servers" => open_local(app, "?change"),
        "add-server" => open_local(app, "?add"),
        _ if id.starts_with("server:") => {
            let server = state.config.lock().unwrap().get(&id["server:".len()..]).cloned();
            if let Some(server) = server {
                if let Err(e) = open_server(app, &server, true) {
                    eprintln!("could not open {}: {e}", server.url);
                }
            }
        }
        // with nothing loaded yet there is nothing to reload; the local page connects again
        "reload" if !state.arrived.load(Ordering::Relaxed) => open_local(app, ""),
        "reload" => {
            let _ = window.reload();
        }
        "pause" => {
            let on = items.pause.is_checked().unwrap_or(true);
            if let Err(e) = update(app, |config| config.pause_when_hidden = on) {
                eprintln!("{e}");
            }
            apply_settings(&window);
        }
        _ if id.starts_with("screen:") => {
            // the tick follows what neko reports back, not the click
            refresh_resolution_menu(app);
            let size = screen::Size::from_id(id).filter(|s| state.screen.lock().unwrap().offers(s));
            let on_server = window.url().is_ok_and(|page| state.is_server(&page));
            if let (Some(size), true) = (size, on_server) {
                let _ = window.eval(format!(
                    "window.__nekodesk?.screen({}, {}, {})",
                    size.width, size.height, size.rate
                ));
            }
        }
        "stats" => {
            let on = items.stats.is_checked().unwrap_or(false);
            state.show_stats.store(on, Ordering::Relaxed);
            apply_settings(&window);
        }
        _ => {}
    }
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_state_flags(StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED)
                .build(),
        )
        .manage(AppState::default())
        .menu(build_menu)
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
        // closing the window quits, so it gets the same clean disconnect
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                quit(window.app_handle());
            }
        })
        .invoke_handler(tauri::generate_handler![
            list_servers,
            save_server,
            remove_server,
            connect,
            saved_login,
            clipboard::clipboard_read,
            clipboard::clipboard_write,
            screen_changed,
        ])
        .setup(|app| Ok(start(app.handle())?))
        .run(tauri::generate_context!())
        .expect("error while running nekodesk");
}
