//! `nekodesk://open?url=…` links, which other apps use to open a page in the remote browser.

use url::Url;

pub const SCHEME: &str = "nekodesk";
/// Longer links are refused; they also go through the remote clipboard.
pub const MAX_LINK: usize = 8 * 1024;

/// The web address a link asks to open, if it is a well-formed `nekodesk://open` link to an http
/// or https page.
pub fn target(link: &Url) -> Option<Url> {
    if link.scheme() != SCHEME {
        return None;
    }
    // nekodesk://open?url=… has "open" as its host; nekodesk:open?url=… as its path
    let action = link.host_str().unwrap_or_else(|| link.path());
    if action.trim_matches('/') != "open" {
        return None;
    }
    let (_, value) = link.query_pairs().find(|(key, _)| key == "url")?;
    web_address(&value)
}

/// An http(s) address of sensible length, with no login in it.
pub fn web_address(text: &str) -> Option<Url> {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_LINK {
        return None;
    }
    let url = Url::parse(text).ok()?;
    let web = matches!(url.scheme(), "http" | "https") && url.host_str().is_some();
    let no_login = url.username().is_empty() && url.password().is_none();
    (web && no_login).then_some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(link: &str) -> Option<String> {
        target(&Url::parse(link).unwrap()).map(String::from)
    }

    #[test]
    fn opens_web_pages() {
        assert_eq!(
            open("nekodesk://open?url=https%3A%2F%2Fexample.com%2Fa%3Fb%3D1%23c").as_deref(),
            Some("https://example.com/a?b=1#c")
        );
        assert_eq!(
            open("nekodesk://open/?url=http://example.com").as_deref(),
            Some("http://example.com/")
        );
        assert_eq!(
            open("nekodesk:open?url=https://example.com/x").as_deref(),
            Some("https://example.com/x")
        );
    }

    #[test]
    fn refuses_anything_else() {
        for link in [
            "nekodesk://open",
            "nekodesk://open?url=",
            "nekodesk://open?url=file:///etc/passwd",
            "nekodesk://open?url=javascript:alert(1)",
            "nekodesk://open?url=https://user:pw@example.com/",
            "nekodesk://open?url=not%20a%20link",
            "nekodesk://delete?url=https://example.com",
            "https://open?url=https://example.com",
        ] {
            assert_eq!(open(link), None, "{link}");
        }
    }

    #[test]
    fn refuses_huge_links() {
        let long = format!("https://example.com/{}", "a".repeat(MAX_LINK));
        assert_eq!(web_address(&long), None);
        assert!(web_address(&long[..MAX_LINK]).is_some());
    }
}
