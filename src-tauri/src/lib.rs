mod clipboard;
mod keychain;
mod links;
mod log;
mod room;
mod screen;
mod server;
#[cfg(target_os = "macos")]
mod title_bar;

use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicI64, Ordering},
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
    AppHandle, LogicalPosition, LogicalSize, Manager, State, Theme, TitleBarStyle, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_notification::NotificationExt;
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
/// How often saved servers are checked for the Servers menu.
const STATUS_EVERY: Duration = Duration::from_secs(30);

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
    /// What the server's page last said; reset by every page load.
    page: Mutex<Page>,
    /// `nekodesk://` links waiting for a connected page.
    links: Mutex<Vec<Url>>,
    last_download: Mutex<Option<PathBuf>>,
    /// The size of the display the window is on, in points, as the Resolution menu last used it.
    display: Mutex<Option<(f64, f64)>>,
    /// Chat messages that came while the window was in the background, on the Dock icon.
    unread: AtomicI64,
    /// Whether each saved server answered when last checked, by `url`.
    online: Mutex<HashMap<String, bool>>,
    /// How the page last said it found the title bar colour.
    top_note: Mutex<String>,
    /// Wakes the server check early, after a server is added or changed.
    check_now: Mutex<Option<mpsc::Sender<()>>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Page {
    /// The page has reported, so it is neko and connected.
    live: bool,
    screen: screen::Screen,
    /// The space the picture has, in points.
    area: Option<screen::Area>,
    /// We have control of the remote desktop.
    host: bool,
    muted: bool,
    /// The colour at the top of the page.
    top: Option<[u8; 3]>,
    /// Who is connected to the room.
    people: Vec<room::Person>,
    /// The remote browser's downloads, when the server shares them.
    files: Option<room::Files>,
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
    /// None until checked.
    reachable: Option<bool>,
}

#[derive(Serialize)]
struct ServerList {
    servers: Vec<ServerView>,
    current: Option<String>,
}

#[tauri::command]
fn list_servers(state: State<'_, AppState>) -> ServerList {
    let config = state.config.lock().unwrap();
    let online = state.online.lock().unwrap();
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
                reachable: online.get(&s.url).copied(),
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
    check_servers_soon(&app);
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

/// Neko's page reports its screen, whether we have control, and its sound, for the menus.
#[tauri::command]
fn page_state(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    mut report: screen::Report,
) -> Result<(), String> {
    clipboard::check_origin(&window, &state)?;
    let note = std::mem::take(&mut report.top_note);
    if *state.top_note.lock().unwrap() != note {
        log::line(format!("title bar: the page says {note}"));
        *state.top_note.lock().unwrap() = note;
    }
    let page = Page {
        live: true,
        area: report.area,
        host: report.host,
        muted: report.muted,
        top: report.top,
        people: room::tidy_people(std::mem::take(&mut report.people)),
        files: report.files.take().map(room::Files::tidy),
        screen: screen::choose(report),
    };
    let old = std::mem::replace(&mut *state.page.lock().unwrap(), page.clone());
    if old.screen != page.screen {
        refresh_resolution_menu(&app);
    }
    if old.top != page.top {
        let [r, g, b] = page.top.unwrap_or([BACKGROUND.0, BACKGROUND.1, BACKGROUND.2]);
        set_title_bar(&window, Color(r, g, b, 255), "the page's top colour");
    }
    if (old.live, old.host, old.muted) != (page.live, page.host, page.muted) {
        refresh_page_items(&app);
    }
    if (old.live, old.host, &old.people) != (page.live, page.host, &page.people) {
        refresh_room_menu(&app);
    }
    if old.files != page.files {
        refresh_files_menu(&app);
    }
    if !old.live {
        send_links(&app);
    }
    Ok(())
}

/// Something happened in the room. While the window is in the background, a notification says so,
/// if its setting is on; chat also counts on the Dock icon.
#[tauri::command]
fn page_event(
    app: AppHandle,
    window: WebviewWindow,
    state: State<'_, AppState>,
    event: room::Event,
) -> Result<(), String> {
    clipboard::check_origin(&window, &state)?;
    let on = {
        let config = state.config.lock().unwrap();
        match event.setting() {
            room::Setting::Chat => config.notify_chat,
            room::Setting::Control => config.notify_control,
            room::Setting::People => config.notify_people,
            room::Setting::Always => true,
        }
    };
    if !on || window.is_focused().unwrap_or(false) {
        return Ok(());
    }
    if event.kind == room::Kind::Chat {
        let unread = state.unread.fetch_add(1, Ordering::Relaxed) + 1;
        let _ = window.set_badge_count(Some(unread));
    }
    let (title, body) = event.notification();
    notify(&app, &title, &body);
    Ok(())
}

fn notify(app: &AppHandle, title: &str, body: &str) {
    if let Err(e) = app.notification().builder().title(title).body(body).show() {
        eprintln!("could not show a notification: {e}");
    }
}

/// The window is looked at again, or the page changed: nothing is unread.
fn clear_unread(app: &AppHandle) {
    if app.state::<AppState>().unread.swap(0, Ordering::Relaxed) == 0 {
        return;
    }
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.set_badge_count(None);
    }
}

/// Lets pages on the server's origin use the clipboard, get the saved login and report what they
/// show and what happens, and nothing else.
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
            .permission("allow-page-state")
            .permission("allow-page-event"),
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
    let config = state.config.lock().unwrap().clone();
    let _ = window.eval(format!(
        "window.__nekodesk?.set({{ pause: {}, stats: {}, fetch: {} }})",
        config.pause_when_hidden,
        state.show_stats.load(Ordering::Relaxed),
        config.fetch_remote_downloads,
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
    let items = app.state::<MenuItems>();
    items.pause.set_checked(config.pause_when_hidden)?;
    items.float.set_checked(config.float_on_top)?;
    refresh_servers_menu(app);
    refresh_room_menu(app);
    refresh_files_menu(app);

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
        .title_bar_style(TitleBarStyle::Transparent)
        .hidden_title(true)
        .always_on_top(app.state::<AppState>().config.lock().unwrap().float_on_top)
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
                *state.page.lock().unwrap() = Page::default();
                let local = page.url().scheme() == "tauri";
                log::line(format!(
                    "page load: {}://{}",
                    page.url().scheme(),
                    page.url().host_str().unwrap_or_default()
                ));
                set_title_bar(&window, title_bar_color(&window, local), "a page started loading");
                refresh_resolution_menu(window.app_handle());
                refresh_page_items(window.app_handle());
                refresh_room_menu(window.app_handle());
                refresh_files_menu(window.app_handle());
                clear_unread(window.app_handle());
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
            match event {
                DownloadEvent::Requested { destination, .. } => {
                    let Ok(dir) = webview.path().download_dir() else {
                        return false;
                    };
                    let name = destination.file_name().map(PathBuf::from);
                    *destination = free_path(dir, name.unwrap_or_else(|| "download".into()));
                }
                DownloadEvent::Finished { path, success, .. } => {
                    download_finished(webview.app_handle(), path, success)
                }
                _ => {}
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
    room: Submenu<tauri::Wry>,
    remote_files: Submenu<tauri::Wry>,
    pause: CheckMenuItem<tauri::Wry>,
    stats: CheckMenuItem<tauri::Wry>,
    mute: CheckMenuItem<tauri::Wry>,
    float: CheckMenuItem<tauri::Wry>,
    /// Greyed out unless we have control of the remote desktop.
    needs_control: Vec<MenuItem<tauri::Wry>>,
    /// Greyed out unless neko's page is connected.
    needs_page: Vec<MenuItem<tauri::Wry>>,
}

/// One item per saved server, the current one ticked, then Add and Manage.
fn refresh_servers_menu(app: &AppHandle) {
    let fill = || -> tauri::Result<()> {
        let menu = &app.state::<MenuItems>().servers;
        for item in menu.items()? {
            menu.remove(&item)?;
        }
        let config = app.state::<AppState>().config.lock().unwrap().clone();
        let online = app.state::<AppState>().online.lock().unwrap().clone();
        for server in &config.servers {
            let on = config.current.as_deref() == Some(server.url.as_str());
            let id = format!("server:{}", server.url);
            let mut label = server.label();
            if online.get(&server.url) == Some(&false) {
                label += " — not reachable";
            }
            menu.append(&CheckMenuItem::with_id(app, id, label, true, on, None::<&str>)?)?;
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

/// Checks every saved server in the background, now and then, for the Servers menu and the list.
fn watch_servers(app: &AppHandle) {
    let (now, asked) = mpsc::channel();
    *app.state::<AppState>().check_now.lock().unwrap() = Some(now);
    let app = app.clone();
    thread::spawn(move || loop {
        check_servers(&app);
        if let Err(mpsc::RecvTimeoutError::Disconnected) = asked.recv_timeout(STATUS_EVERY) {
            return;
        }
        while asked.try_recv().is_ok() {}
    });
}

fn check_servers(app: &AppHandle) {
    let state = app.state::<AppState>();
    let servers: Vec<(String, Url)> = {
        let config = state.config.lock().unwrap();
        config
            .servers
            .iter()
            .filter_map(|s| Some((s.url.clone(), s.url()?)))
            .collect()
    };
    // side by side, so that one slow server does not hold up the others
    let checks: Vec<_> = servers
        .into_iter()
        .map(|(key, url)| (key, thread::spawn(move || server::reachable(&url, CONNECT_TIMEOUT))))
        .collect();
    let online: HashMap<String, bool> = checks
        .into_iter()
        .map(|(key, check)| (key, check.join().unwrap_or(false)))
        .collect();
    let changed = {
        let mut known = state.online.lock().unwrap();
        let changed = *known != online;
        *known = online;
        changed
    };
    if changed {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || refresh_servers_menu(&handle));
    }
}

fn check_servers_soon(app: &AppHandle) {
    if let Some(now) = app.state::<AppState>().check_now.lock().unwrap().as_ref() {
        let _ = now.send(());
    }
}

/// The display the window is on, in points.
fn display_size(app: &AppHandle) -> Option<(f64, f64)> {
    let monitor = app.get_webview_window(WINDOW)?.current_monitor().ok()??;
    let size = monitor.size().to_logical::<f64>(monitor.scale_factor());
    Some((size.width, size.height))
}

/// The window moved, perhaps to a display of another shape.
fn display_changed(app: &AppHandle) {
    let last = *app.state::<AppState>().display.lock().unwrap();
    if display_size(app) != last {
        refresh_resolution_menu(app);
    }
}

/// The title bar shows the window's background colour. On the local page, that is the page's own
/// background for the light or dark theme; on neko's, the colour at the top of the page, once it
/// says (`page_state`).
fn title_bar_color(window: &WebviewWindow, local: bool) -> Color {
    match window.theme() {
        Ok(Theme::Light) if local => Color(0xf4, 0xf4, 0xf6, 255),
        _ => BACKGROUND,
    }
}

/// Fit Window and Highest Quality, then every size neko offers with the current one ticked. Only
/// admins get the list; anyone else sees the current size, greyed out.
/// The title bar shows the window's background colour.
fn set_title_bar(window: &WebviewWindow, color: Color, why: &str) {
    let result = window.set_background_color(Some(color));
    #[cfg(target_os = "macos")]
    let now = title_bar::describe(window);
    #[cfg(not(target_os = "macos"))]
    let now = String::new();
    log::line(format!(
        "title bar: set to rgb({}, {}, {}) because {why}: {}; {now}",
        color.0,
        color.1,
        color.2,
        match result {
            Ok(()) => "ok".to_string(),
            Err(e) => format!("failed: {e}"),
        }
    ));
}

fn refresh_resolution_menu(app: &AppHandle) {
    let fill = || -> tauri::Result<()> {
        let menu = &app.state::<MenuItems>().resolution;
        for item in menu.items()? {
            menu.remove(&item)?;
        }
        let screen = app.state::<AppState>().page.lock().unwrap().screen.clone();
        let display = display_size(app);
        *app.state::<AppState>().display.lock().unwrap() = display;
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
        let heading = |group: &screen::Group| {
            let text = if group.like_display {
                format!("{} — like your display", group.name)
            } else {
                group.name.clone()
            };
            MenuItem::new(app, text, false, None::<&str>)
        };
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
        for group in screen::groups(&screen.sizes, display) {
            menu.append(&PredefinedMenuItem::separator(app)?)?;
            menu.append(&heading(&group)?)?;
            for size in &group.sizes {
                let on = screen.current == Some(*size);
                let item = CheckMenuItem::with_id(app, size.id(), size.label(), true, on, None::<&str>)?;
                menu.append(&item)?;
            }
        }
        Ok(())
    };
    if let Err(e) = fill() {
        eprintln!("could not update the Resolution menu: {e}");
    }
}

/// Who is in the room, Take and Release Control, and which notifications to show.
fn refresh_room_menu(app: &AppHandle) {
    let fill = || -> tauri::Result<()> {
        let menu = &app.state::<MenuItems>().room;
        for item in menu.items()? {
            menu.remove(&item)?;
        }
        let state = app.state::<AppState>();
        let page = state.page.lock().unwrap().clone();
        let config = state.config.lock().unwrap().clone();
        let note = |text: &str| MenuItem::new(app, text, false, None::<&str>);
        let check = |id: &str, text: &str, on: bool| CheckMenuItem::with_id(app, id, text, true, on, None::<&str>);
        if !page.live {
            menu.append(&note("Not connected")?)?;
        } else if page.people.is_empty() {
            menu.append(&note("neko does not list who is here")?)?;
        }
        for person in page.people.iter().filter(|_| page.live) {
            menu.append(&note(&room::person_label(person))?)?;
        }
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        // asking while someone has it notifies them, as in neko
        let someone_else = page.people.iter().any(|p| p.host && !p.me);
        let take = if someone_else { "Request Control" } else { "Take Control" };
        let can_take = page.live && !page.host;
        menu.append(&MenuItem::with_id(app, "take-control", take, can_take, None::<&str>)?)?;
        let can_release = page.live && page.host;
        menu.append(&MenuItem::with_id(app, "release-control", "Release Control", can_release, None::<&str>)?)?;
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        menu.append(&note("Notify while nekodesk is in the background:")?)?;
        menu.append(&check("notify-chat", "Chat Messages", config.notify_chat)?)?;
        menu.append(&check("notify-control", "Control Taken or Requested", config.notify_control)?)?;
        menu.append(&check("notify-people", "People Joining or Leaving", config.notify_people)?)
    };
    if let Err(e) = fill() {
        eprintln!("could not update the Room menu: {e}");
    }
}

/// The files the remote browser has downloaded, to save on this Mac, and the ways to send files.
fn refresh_files_menu(app: &AppHandle) {
    let fill = || -> tauri::Result<()> {
        let menu = &app.state::<MenuItems>().remote_files;
        for item in menu.items()? {
            menu.remove(&item)?;
        }
        let state = app.state::<AppState>();
        let page = state.page.lock().unwrap().clone();
        let fetch_new = state.config.lock().unwrap().fetch_remote_downloads;
        let note = |text: &str| MenuItem::new(app, text, false, None::<&str>);
        let files = page.files.as_ref();
        match files {
            _ if !page.live => menu.append(&note("Not connected")?)?,
            None => menu.append(&note("This server does not share them")?)?,
            Some(f) if !f.download => menu.append(&note("This server does not let you save them")?)?,
            Some(f) if f.list.is_empty() => menu.append(&note("None yet")?)?,
            Some(f) => {
                menu.append(&note("Save to This Mac:")?)?;
                for (n, file) in f.list.iter().enumerate() {
                    let label = format!(
                        "{} — {}",
                        room::clean(&file.name, 60),
                        room::size_label(file.size)
                    );
                    let id = format!("remote-file:{n}");
                    menu.append(&MenuItem::with_id(app, id, label, true, None::<&str>)?)?;
                }
            }
        }
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        let text = "Save New Remote Downloads Automatically";
        menu.append(&CheckMenuItem::with_id(app, "fetch-new", text, true, fetch_new, None::<&str>)?)?;
        let can_upload = page.live && files.is_some_and(|f| f.upload);
        let upload = "Upload Files to Remote Downloads…";
        menu.append(&MenuItem::with_id(app, "upload-remote", upload, can_upload, None::<&str>)?)?;
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        let show = "Show Downloads in Finder";
        menu.append(&MenuItem::with_id(app, "downloads", show, true, None::<&str>)?)
    };
    if let Err(e) = fill() {
        eprintln!("could not update the Remote Downloads menu: {e}");
    }
}

/// Browser menu items that press keys in the remote browser: (action, title, Mac shortcut). A
/// `None` marks a separator. The keys themselves are in stream.js.
const BROWSER_ACTIONS: [Option<(&str, &str, Option<&str>)>; 15] = [
    Some(("back", "Back", Some("CmdOrCtrl+["))),
    Some(("forward", "Forward", Some("CmdOrCtrl+]"))),
    // no shortcut: Cmd+R already reaches the remote browser
    Some(("reload", "Reload Page", None)),
    None,
    Some(("new-tab", "New Tab", None)),
    Some(("close-tab", "Close Tab", None)),
    Some(("reopen-tab", "Reopen Closed Tab", None)),
    Some(("next-tab", "Next Tab", None)),
    Some(("previous-tab", "Previous Tab", None)),
    None,
    Some(("find", "Find…", None)),
    None,
    Some(("zoom-in", "Zoom In", None)),
    Some(("zoom-out", "Zoom Out", None)),
    Some(("zoom-reset", "Actual Size", None)),
];

/// The default menu minus Close Window, so that Cmd+W can reach the remote desktop.
fn build_menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let sep = || PredefinedMenuItem::separator(app);
    let item = |id: &str, text: &str, key: Option<&str>| MenuItem::with_id(app, id, text, false, key);
    let check = |id, text, on| CheckMenuItem::with_id(app, id, text, true, on, None::<&str>);
    let servers = Submenu::with_id(app, "servers", "Servers", true)?;
    // no shortcut: Cmd+R belongs to the remote desktop
    let reload = MenuItem::with_id(app, "reload", "Reload", true, None::<&str>)?;
    let pause = check("pause", "Pause Video When Hidden", true)?;
    let stats = check("stats", "Stream Statistics", false)?;
    let mute = CheckMenuItem::with_id(app, "mute", "Mute", false, false, None::<&str>)?;
    let pip = item("pip", "Picture in Picture", None)?;
    let float = check("float", "Float on Top", false)?;
    let fit = item("fit-window", "Fit Window to Remote Screen", None)?;
    let resolution = Submenu::with_id(app, "resolution", "Resolution", true)?;
    resolution.append(&MenuItem::new(app, "Not connected", false, None::<&str>)?)?;

    let browser = Submenu::with_id(app, "browser", "Browser", true)?;
    let address = item("open-address", "Open Address…", Some("CmdOrCtrl+Shift+L"))?;
    let on_mac = item("open-on-mac", "Open Remote Page on This Mac", None)?;
    let remote_files = Submenu::with_id(app, "remote-files", "Remote Downloads", true)?;
    let room = Submenu::with_id(app, "room", "Room", true)?;
    browser.append(&address)?;
    browser.append(&sep()?)?;
    let mut needs_control = vec![on_mac.clone()];
    for entry in BROWSER_ACTIONS {
        match entry {
            Some((action, text, key)) => {
                let entry = item(&format!("browser:{action}"), text, key)?;
                browser.append(&entry)?;
                needs_control.push(entry);
            }
            None => browser.append(&sep()?)?,
        }
    }
    browser.append(&sep()?)?;
    browser.append(&on_mac)?;
    browser.append(&remote_files)?;

    app.manage(MenuItems {
        servers: servers.clone(),
        resolution: resolution.clone(),
        room: room.clone(),
        remote_files: remote_files.clone(),
        pause: pause.clone(),
        stats: stats.clone(),
        mute: mute.clone(),
        float: float.clone(),
        needs_control,
        needs_page: vec![address, pip.clone(), fit.clone()],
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
                    &mute,
                    &pip,
                    &sep()?,
                    &pause,
                    &stats,
                ],
            )?,
            &browser,
            &room,
            &servers,
            &Submenu::with_items(
                app,
                "Window",
                true,
                &[
                    &PredefinedMenuItem::minimize(app, None)?,
                    &PredefinedMenuItem::maximize(app, None)?,
                    &sep()?,
                    &float,
                    &fit,
                ],
            )?,
        ],
    )
}

/// Greys out what the page cannot do now, and ticks Mute as neko has it.
fn refresh_page_items(app: &AppHandle) {
    let page = app.state::<AppState>().page.lock().unwrap().clone();
    let items = app.state::<MenuItems>();
    let set = || -> tauri::Result<()> {
        for item in &items.needs_control {
            item.set_enabled(page.host)?;
        }
        for item in &items.needs_page {
            item.set_enabled(page.live)?;
        }
        items.mute.set_enabled(page.live)?;
        items.mute.set_checked(page.muted)
    };
    if let Err(e) = set() {
        eprintln!("could not update the menus: {e}");
    }
}

/// Runs `script` in neko's page, if the window is on the current server.
fn on_page(app: &AppHandle, script: &str) {
    let Some(window) = app.get_webview_window(WINDOW) else {
        return;
    };
    let state = app.state::<AppState>();
    if window.url().is_ok_and(|page| state.is_server(&page)) {
        let _ = window.eval(script);
    }
}

/// At most this many `nekodesk://` links wait for the page.
const MAX_WAITING_LINKS: usize = 10;

/// `nekodesk://` links from other apps.
fn receive_links(app: &AppHandle, urls: Vec<Url>) {
    let targets: Vec<Url> = urls.iter().filter_map(links::target).collect();
    if targets.is_empty() {
        return;
    }
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
    let state = app.state::<AppState>();
    {
        let mut waiting = state.links.lock().unwrap();
        waiting.extend(targets);
        let extra = waiting.len().saturating_sub(MAX_WAITING_LINKS);
        waiting.drain(..extra);
    }
    if state.page.lock().unwrap().live {
        send_links(app);
    }
}

fn send_links(app: &AppHandle) {
    let links = std::mem::take(&mut *app.state::<AppState>().links.lock().unwrap());
    for link in links {
        // a JSON string is a JavaScript string
        let text = serde_json::to_string(link.as_str()).expect("a string serializes");
        on_page(app, &format!("window.__nekodesk?.open({text}, true)"));
    }
}

fn download_finished(app: &AppHandle, path: Option<PathBuf>, success: bool) {
    let name = path
        .as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "A file".into());
    if success {
        *app.state::<AppState>().last_download.lock().unwrap() = path;
    }
    let title = if success { "Downloaded" } else { "Download failed" };
    notify(app, title, &name);
}

/// The last download selected in Finder, or else the Downloads folder.
fn show_downloads(app: &AppHandle) {
    let last = app.state::<AppState>().last_download.lock().unwrap().clone();
    let result = match last.filter(|p| p.exists()) {
        Some(path) => app.opener().reveal_item_in_dir(path),
        None => match app.path().download_dir() {
            Ok(dir) => app.opener().open_path(dir.to_string_lossy(), None::<&str>),
            Err(e) => return eprintln!("no Downloads folder: {e}"),
        },
    };
    if let Err(e) = result {
        eprintln!("could not show the downloads: {e}");
    }
}

/// Sizes the window so that the remote screen shows one pixel per point, within the screen it is on.
fn fit_window(app: &AppHandle) -> tauri::Result<()> {
    let Some(window) = app.get_webview_window(WINDOW) else {
        return Ok(());
    };
    let page = app.state::<AppState>().page.lock().unwrap().clone();
    let (Some(size), Some(area)) = (page.screen.current, page.area) else {
        return Ok(());
    };
    if window.is_fullscreen()? {
        return Ok(());
    }
    if window.is_maximized()? {
        window.unmaximize()?;
    }
    let scale = window.scale_factor()?;
    let inner = window.inner_size()?.to_logical::<f64>(scale);
    let outer = window.outer_size()?.to_logical::<f64>(scale);
    let (frame_w, frame_h) = (outer.width - inner.width, outer.height - inner.height);
    let monitor = window.current_monitor()?;
    let work = monitor.as_ref().map(|m| {
        let rect = m.work_area();
        (
            rect.position.to_logical::<f64>(m.scale_factor()),
            rect.size.to_logical::<f64>(m.scale_factor()),
        )
    });
    let limit = match work {
        Some((_, size)) => screen::Area {
            width: size.width - frame_w,
            height: size.height - frame_h,
        },
        None => screen::Area {
            width: 100_000.0,
            height: 100_000.0,
        },
    };
    let current = screen::Area {
        width: inner.width,
        height: inner.height,
    };
    let new = screen::window_for(size, current, area, limit);
    window.set_size(LogicalSize::new(new.width, new.height))?;
    // a window that grew past the edge of the screen comes back onto it
    if let Some((origin, room)) = work {
        let at = window.outer_position()?.to_logical::<f64>(scale);
        let x = at.x.min(origin.x + room.width - (new.width + frame_w)).max(origin.x);
        let y = at.y.min(origin.y + room.height - (new.height + frame_h)).max(origin.y);
        if (x, y) != (at.x, at.y) {
            window.set_position(LogicalPosition::new(x, y))?;
        }
    }
    Ok(())
}

fn on_menu(app: &AppHandle, id: &str) {
    match id {
        "quit" => return quit(app),
        "downloads" => return show_downloads(app),
        _ => {}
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
            let size = screen::Size::from_id(id)
                .filter(|s| state.page.lock().unwrap().screen.offers(s));
            if let Some(size) = size {
                on_page(
                    app,
                    &format!(
                        "window.__nekodesk?.screen({}, {}, {})",
                        size.width, size.height, size.rate
                    ),
                );
            }
        }
        _ if id.starts_with("browser:") => {
            let action = &id["browser:".len()..];
            // only names from the fixed list reach the page
            let known = BROWSER_ACTIONS.iter().flatten().any(|(name, ..)| *name == action);
            if known {
                on_page(app, &format!("window.__nekodesk?.action({action:?})"));
            }
        }
        "open-address" => on_page(app, "window.__nekodesk?.address()"),
        "open-on-mac" => on_page(app, "window.__nekodesk?.openOnMac()"),
        "pip" => on_page(app, "window.__nekodesk?.pip()"),
        "mute" => {
            // the tick follows what the page reports back
            let on = items.mute.is_checked().unwrap_or(false);
            let _ = items.mute.set_checked(state.page.lock().unwrap().muted);
            on_page(app, &format!("window.__nekodesk?.mute({on})"));
        }
        "float" => {
            let on = items.float.is_checked().unwrap_or(false);
            if let Err(e) = window.set_always_on_top(on) {
                eprintln!("could not keep the window on top: {e}");
            }
            if let Err(e) = update(app, |config| config.float_on_top = on) {
                eprintln!("{e}");
            }
        }
        "fit-window" => {
            if let Err(e) = fit_window(app) {
                eprintln!("could not resize the window: {e}");
            }
        }
        _ if id.starts_with("remote-file:") => {
            let n = id["remote-file:".len()..].parse::<usize>().ok();
            let name = n.and_then(|n| {
                let page = state.page.lock().unwrap();
                Some(page.files.as_ref()?.list.get(n)?.name.clone())
            });
            if let Some(name) = name {
                let text = serde_json::to_string(&name).expect("a string serializes");
                on_page(app, &format!("window.__nekodesk?.fetchFile({text})"));
            }
        }
        "upload-remote" => on_page(app, "window.__nekodesk?.uploadFiles()"),
        "take-control" => on_page(app, "window.__nekodesk?.control(true)"),
        "release-control" => on_page(app, "window.__nekodesk?.control(false)"),
        "fetch-new" => {
            if let Err(e) = update(app, |c| c.fetch_remote_downloads = !c.fetch_remote_downloads) {
                eprintln!("{e}");
            }
            apply_settings(&window);
            refresh_files_menu(app);
        }
        "notify-chat" | "notify-control" | "notify-people" => {
            let result = update(app, |c| {
                let setting = match id {
                    "notify-chat" => &mut c.notify_chat,
                    "notify-control" => &mut c.notify_control,
                    _ => &mut c.notify_people,
                };
                *setting = !*setting;
            });
            if let Err(e) = result {
                eprintln!("{e}");
            }
            refresh_room_menu(app);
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
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_notification::init())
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
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                quit(window.app_handle());
            }
            WindowEvent::Focused(true) => clear_unread(window.app_handle()),
            WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } => {
                display_changed(window.app_handle())
            }
            WindowEvent::ThemeChanged(_) => {
                if let Some(window) = window.app_handle().get_webview_window(WINDOW) {
                    if window.url().is_ok_and(|page| page.scheme() == "tauri") {
                        set_title_bar(&window, title_bar_color(&window, true), "the theme changed");
                    }
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            list_servers,
            save_server,
            remove_server,
            connect,
            saved_login,
            clipboard::clipboard_read,
            clipboard::clipboard_write,
            page_state,
            page_event,
        ])
        .setup(|app| {
            log::init(app.handle());
            start(app.handle())?;
            watch_servers(app.handle());
            #[cfg(target_os = "macos")]
            title_bar::watch(app.handle(), WINDOW);
            let handle = app.handle().clone();
            app.deep_link()
                .on_open_url(move |event| receive_links(&handle, event.urls()));
            // the link that launched the app
            if let Ok(Some(urls)) = app.deep_link().get_current() {
                receive_links(app.handle(), urls);
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running nekodesk");
}
