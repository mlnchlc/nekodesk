//! The saved neko server: URL handling, reachability check and the config file.

use std::{
    fs, io,
    io::Write,
    net::{SocketAddr, TcpStream},
    path::Path,
    sync::mpsc,
    thread,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use url::Url;

/// One saved server. Its password, if any, is in the Keychain under `url`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Server {
    /// Normalised, without `usr` and `pwd`; also the server's key.
    pub url: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub username: String,
    #[serde(default)]
    pub has_password: bool,
}

impl Server {
    pub fn url(&self) -> Option<Url> {
        normalize(&self.url).ok()
    }

    /// The name, or else the address without the scheme.
    pub fn label(&self) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        let Some(url) = self.url() else {
            return self.url.clone();
        };
        let mut label = url.host_str().unwrap_or_default().to_string();
        if let Some(port) = url.port() {
            label += &format!(":{port}");
        }
        label + url.path().trim_end_matches('/')
    }

    /// What the window opens: with no saved password, neko's own `?usr=` fills in the name.
    pub fn open_url(&self) -> Option<Url> {
        let mut url = self.url()?;
        if !self.username.is_empty() && !self.has_password {
            url.query_pairs_mut().append_pair("usr", &self.username);
        }
        Some(url)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub servers: Vec<Server>,
    /// The `url` of the server opened at launch.
    pub current: Option<String>,
    /// Stop the video, but not the audio, while the window is out of sight.
    pub pause_when_hidden: bool,
    /// Keep the window above other windows.
    pub float_on_top: bool,
    /// Bring files the remote browser downloads onto this Mac as they appear.
    pub fetch_remote_downloads: bool,
    /// Notifications while the window is in the background: chat messages,
    pub notify_chat: bool,
    /// control taken from us or asked for,
    pub notify_control: bool,
    /// and people joining or leaving.
    pub notify_people: bool,
    /// The single server of version 0.1; moved into `servers` on load.
    #[serde(skip_serializing)]
    server: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            servers: Vec::new(),
            current: None,
            pause_when_hidden: true,
            float_on_top: false,
            fetch_remote_downloads: false,
            notify_chat: true,
            notify_control: true,
            notify_people: false,
            server: None,
        }
    }
}

impl Config {
    pub fn get(&self, url: &str) -> Option<&Server> {
        self.servers.iter().find(|s| s.url == url)
    }

    pub fn get_mut(&mut self, url: &str) -> Option<&mut Server> {
        self.servers.iter_mut().find(|s| s.url == url)
    }

    pub fn current(&self) -> Option<&Server> {
        self.get(self.current.as_deref()?)
    }

    pub fn remove(&mut self, url: &str) {
        self.servers.retain(|s| s.url != url);
        if self.current.as_deref() == Some(url) {
            self.current = None;
        }
    }

    /// Moves a version 0.1 config into the list. Returns the server and a password taken out of
    /// its address, which the caller puts in the Keychain.
    pub fn migrate(&mut self) -> Option<(String, String)> {
        let old = self.server.take()?;
        let url = normalize(&old).ok()?;
        let (url, username, password) = split_login(&url);
        let key = url.to_string();
        if self.get(&key).is_none() {
            self.servers.push(Server {
                url: key.clone(),
                name: String::new(),
                username: username.unwrap_or_default(),
                has_password: password.is_some(),
            });
        }
        self.current.get_or_insert(key.clone());
        password.map(|p| (key, p))
    }
}

/// Takes neko's `usr` and `pwd` out of an address, so that passwords never sit in it.
pub fn split_login(url: &Url) -> (Url, Option<String>, Option<String>) {
    let (mut username, mut password) = (None, None);
    let mut rest = Vec::new();
    for (k, v) in url.query_pairs() {
        match &*k {
            "usr" => username = Some(v.into_owned()).filter(|v| !v.is_empty()),
            "pwd" => password = Some(v.into_owned()).filter(|v| !v.is_empty()),
            _ => rest.push((k.into_owned(), v.into_owned())),
        }
    }
    let mut clean = url.clone();
    if username.is_some() || password.is_some() || url.query() == Some("") {
        clean.set_query(None);
        if !rest.is_empty() {
            clean.query_pairs_mut().extend_pairs(rest);
        }
    }
    (clean, username, password)
}

/// Turns what the user typed into a URL. The path and query stay: servers can live under a path,
/// and neko reads options such as `?usr=` from the query.
pub fn normalize(input: &str) -> Result<Url, String> {
    let input = input.trim();
    if input.is_empty() {
        return Err("Enter your neko server's address.".into());
    }
    let full = if input.contains("://") {
        input.to_string()
    } else {
        format!("https://{input}")
    };
    let mut url = Url::parse(&full).map_err(|e| format!("That address isn't valid: {e}."))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("The address must start with http:// or https://.".into());
    }
    url.set_fragment(None);
    Ok(url)
}

/// Scheme, host and port, e.g. `https://neko.example:8443`.
pub fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

/// Whether something accepts TCP connections at the URL's host and port. `timeout` covers
/// everything, the name lookup included.
pub fn reachable(url: &Url, timeout: Duration) -> bool {
    let url = url.clone();
    any_answers(move || url.socket_addrs(|| None).unwrap_or_default(), timeout)
}

/// Tries all addresses at once, so that a dead one (often IPv6) cannot use up the time of the rest.
fn any_answers(
    lookup: impl FnOnce() -> Vec<SocketAddr> + Send + 'static,
    timeout: Duration,
) -> bool {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        for addr in lookup() {
            let tx = tx.clone();
            thread::spawn(move || {
                if TcpStream::connect_timeout(&addr, timeout).is_ok() {
                    let _ = tx.send(());
                }
            });
        }
    });
    // an error is either the timeout, or every attempt having failed and dropped its sender
    rx.recv_timeout(timeout).is_ok()
}

/// The saved config, or the defaults if there is none or it cannot be read.
pub fn load(path: &Path) -> Config {
    fs::read_to_string(path)
        .ok()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

/// Replaces the file in one step, so a crash cannot leave half a config. It is readable by this
/// user only, because the URL may carry `?pwd=`.
pub fn save(path: &Path, config: &Config) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    file.write_all(&serde_json::to_vec_pretty(config)?)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, time::Instant};

    #[test]
    fn adds_https_when_there_is_no_scheme() {
        assert_eq!(normalize(" neko.example ").unwrap().as_str(), "https://neko.example/");
        assert_eq!(normalize("localhost:8080").unwrap().as_str(), "https://localhost:8080/");
    }

    #[test]
    fn keeps_http_path_and_query_but_not_the_fragment() {
        assert_eq!(
            normalize("http://10.0.0.2:8080/room/a?usr=me&lang=en#x").unwrap().as_str(),
            "http://10.0.0.2:8080/room/a?usr=me&lang=en"
        );
    }

    #[test]
    fn rejects_what_is_not_a_web_address() {
        for bad in ["", "   ", "file:///etc/passwd", "javascript://x", "ftp://host", "https://", "a b"] {
            assert!(normalize(bad).is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn origin_ignores_credentials_path_and_default_port() {
        let of = |s| origin(&normalize(s).unwrap());
        assert_eq!(of("https://u:p@neko.example:443/a?b"), "https://neko.example");
        assert_eq!(of("http://neko.example:8080/"), "http://neko.example:8080");
        assert_ne!(of("http://neko.example"), of("https://neko.example"));
    }

    #[test]
    fn tells_open_from_closed_ports() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = normalize(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        assert!(reachable(&url, Duration::from_secs(1)));
        drop(listener);
        assert!(!reachable(&url, Duration::from_secs(1)));
    }

    #[test]
    fn a_dead_address_does_not_hide_a_live_one() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let live = listener.local_addr().unwrap();
        // TEST-NET-1 is never routed: packets vanish or are refused, depending on the network
        let dead: SocketAddr = "192.0.2.1:9".parse().unwrap();
        let start = Instant::now();
        assert!(any_answers(move || vec![dead, live], Duration::from_secs(3)));
        assert!(start.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn the_timeout_covers_the_lookup_and_all_addresses() {
        let start = Instant::now();
        let dead: SocketAddr = "192.0.2.1:9".parse().unwrap();
        assert!(!any_answers(move || vec![dead; 4], Duration::from_millis(300)));
        let slow_lookup = || {
            thread::sleep(Duration::from_secs(5));
            vec![]
        };
        assert!(!any_answers(slow_lookup, Duration::from_millis(300)));
        assert!(!any_answers(Vec::new, Duration::from_secs(5)));
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    fn temp_config(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nekodesk-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join("sub/config.json")
    }

    fn sample() -> Config {
        Config {
            servers: vec![
                Server {
                    url: "https://neko.example/".into(),
                    name: "Work".into(),
                    username: "me".into(),
                    has_password: true,
                },
                Server {
                    url: "http://10.0.0.2:8080/room/".into(),
                    name: String::new(),
                    username: String::new(),
                    has_password: false,
                },
            ],
            current: Some("https://neko.example/".into()),
            pause_when_hidden: false,
            float_on_top: true,
            fetch_remote_downloads: true,
            notify_chat: false,
            notify_control: false,
            notify_people: true,
            server: None,
        }
    }

    #[test]
    fn saves_and_loads() {
        let path = temp_config("save");
        assert_eq!(load(&path), Config::default());

        let config = sample();
        save(&path, &Config::default()).unwrap();
        save(&path, &config).unwrap();
        assert_eq!(load(&path), config);
        assert_eq!(load(&path).current().unwrap().name, "Work");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }

        // a temporary file left by a crash is neither read nor in the way
        fs::write(path.with_extension("json.tmp"), "half").unwrap();
        assert_eq!(load(&path), config);
        save(&path, &config).unwrap();
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
        assert!(!fs::read_to_string(&path).unwrap().contains("\"server\""));
    }

    #[test]
    fn moves_a_first_version_config_and_its_password_out_of_the_address() {
        let path = temp_config("old");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{ "server": "https://neko.example/r/?usr=me&lang=de&pwd=s%26cret" }"#).unwrap();
        let mut config = load(&path);
        assert!(config.pause_when_hidden);
        assert!(!config.float_on_top);
        // settings added later take their defaults in older files
        assert!(!config.fetch_remote_downloads && !config.notify_people);
        assert!(config.notify_chat && config.notify_control);
        let moved = config.migrate();
        assert_eq!(
            moved,
            Some(("https://neko.example/r/?lang=de".into(), "s&cret".into()))
        );
        let server = config.current().unwrap();
        assert_eq!(
            (server.username.as_str(), server.has_password),
            ("me", true)
        );
        assert_eq!(config.migrate(), None, "only once");
        assert_eq!(config.servers.len(), 1);

        fs::write(&path, r#"{ "server": "https://neko.example/" }"#).unwrap();
        let mut config = load(&path);
        assert_eq!(config.migrate(), None);
        assert_eq!(config.current().unwrap().url, "https://neko.example/");

        for broken in ["not json", r#"{ "server": "file:///etc/passwd" }"#] {
            fs::write(&path, broken).unwrap();
            let mut config = load(&path);
            assert_eq!(config.migrate(), None);
            assert!(config.servers.is_empty() && config.current.is_none());
        }
    }

    #[test]
    fn splits_the_login_out_of_an_address() {
        let split = |s: &str| {
            let (url, u, p) = split_login(&normalize(s).unwrap());
            (url.to_string(), u, p)
        };
        assert_eq!(split("neko.example"), ("https://neko.example/".into(), None, None));
        assert_eq!(
            split("neko.example/?usr=a+b&pwd="),
            ("https://neko.example/".into(), Some("a b".into()), None)
        );
        assert_eq!(
            split("neko.example/?lang=de&pwd=x"),
            ("https://neko.example/?lang=de".into(), None, Some("x".into()))
        );
        // untouched when there is no login in it
        assert_eq!(split("neko.example/?a=1&b").0, "https://neko.example/?a=1&b");
    }

    #[test]
    fn labels_and_open_urls() {
        let config = sample();
        let [work, room] = &config.servers[..] else { panic!() };
        assert_eq!(work.label(), "Work");
        assert_eq!(room.label(), "10.0.0.2:8080/room");
        // with a saved password the address has no login in it; without, neko fills in the name
        assert_eq!(work.open_url().unwrap().as_str(), "https://neko.example/");
        let named = Server { has_password: false, ..work.clone() };
        assert_eq!(named.open_url().unwrap().as_str(), "https://neko.example/?usr=me");
    }

    #[test]
    fn removing_the_current_server_clears_it() {
        let mut config = sample();
        config.remove("http://10.0.0.2:8080/room/");
        assert_eq!(config.current().unwrap().name, "Work");
        config.remove("https://neko.example/");
        assert!(config.servers.is_empty() && config.current.is_none());
    }
}
