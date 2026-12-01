//! The saved neko server: URL handling, reachability check and the config file.

use std::{
    fs, io,
    io::Write,
    net::TcpStream,
    path::Path,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Serialize, Deserialize)]
struct Config {
    server: String,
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

/// Whether something accepts TCP connections at the URL's host and port.
pub fn reachable(url: &Url, timeout: Duration) -> bool {
    let Ok(addrs) = url.socket_addrs(|| None) else {
        return false;
    };
    let deadline = Instant::now() + timeout;
    addrs.iter().any(|addr| {
        let left = deadline.saturating_duration_since(Instant::now());
        !left.is_zero() && TcpStream::connect_timeout(addr, left).is_ok()
    })
}

pub fn load(path: &Path) -> Option<Url> {
    let config: Config = serde_json::from_str(&fs::read_to_string(path).ok()?).ok()?;
    normalize(&config.server).ok()
}

/// Readable by this user only, because the URL may carry `?pwd=`.
pub fn save(path: &Path, url: &Url) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let json = serde_json::to_vec_pretty(&Config {
        server: url.to_string(),
    })?;
    options.open(path)?.write_all(&json)
}

pub fn forget(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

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
    fn saves_loads_and_forgets() {
        let dir = std::env::temp_dir().join(format!("nekodesk-test-{}", std::process::id()));
        let path = dir.join("sub/config.json");
        assert!(load(&path).is_none());
        forget(&path).unwrap();

        let url = normalize("neko.example/?usr=me").unwrap();
        save(&path, &url).unwrap();
        assert_eq!(load(&path), Some(url));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }

        fs::write(&path, "not json").unwrap();
        assert!(load(&path).is_none());
        forget(&path).unwrap();
        assert!(!path.exists());
        fs::remove_dir_all(dir).unwrap();
    }
}
