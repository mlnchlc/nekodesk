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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub server: Option<String>,
    /// Stop the video, but not the audio, while the window is out of sight.
    pub pause_when_hidden: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server: None,
            pause_when_hidden: true,
        }
    }
}

impl Config {
    pub fn url(&self) -> Option<Url> {
        normalize(self.server.as_deref()?).ok()
    }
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

    #[test]
    fn saves_and_loads() {
        let path = temp_config("save");
        assert_eq!(load(&path), Config::default());

        let config = Config {
            server: Some("https://neko.example/?usr=me".into()),
            pause_when_hidden: false,
        };
        save(&path, &Config::default()).unwrap();
        save(&path, &config).unwrap();
        assert_eq!(load(&path), config);
        assert_eq!(load(&path).url(), normalize("neko.example/?usr=me").ok());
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
    }

    #[test]
    fn reads_configs_of_the_first_version_and_survives_broken_ones() {
        let path = temp_config("old");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, r#"{ "server": "https://neko.example/" }"#).unwrap();
        let config = load(&path);
        assert_eq!(config.url(), normalize("neko.example").ok());
        assert!(config.pause_when_hidden);

        fs::write(&path, "not json").unwrap();
        assert_eq!(load(&path), Config::default());
        fs::write(&path, r#"{ "server": "file:///etc/passwd" }"#).unwrap();
        assert_eq!(load(&path).url(), None);
    }
}
