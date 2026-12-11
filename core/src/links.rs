//! Android's "Handle custom twitter links" (HandleCustomDeepLinksPatch): a link to one of the
//! embed-fixing mirrors of X (and their subdomains) opens in the app, as the same path on x.com.

/// CustomDeepLinksPatch's default `customLinkHosts`.
pub const CUSTOM_HOSTS: [&str; 6] = ["vxtwitter.com", "fixvx.com", "fxtwitter.com", "fixupx.com", "twittpr.com", "xcancel.com"];

/// Whether the bytes name any of the hosts (a cheap check before a response is parsed).
pub fn mentions_custom_host(body: &[u8]) -> bool {
    CUSTOM_HOSTS.iter().any(|h| memchr::memmem::find(body, h.as_bytes()).is_some())
}

/// The x.com link for a link to one of the hosts (Android's `host.endsWith(customHost)` → authority
/// x.com), or `None` for any other link.
pub fn custom_link(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") && !scheme.eq_ignore_ascii_case("http") {
        return None;
    }
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let host = authority.rsplit('@').next()?.split(':').next()?.to_ascii_lowercase();
    // The host or a subdomain of it (evilfxtwitter.com is neither).
    if !CUSTOM_HOSTS.iter().any(|h| host == *h || host.strip_suffix(h).is_some_and(|p| p.ends_with('.'))) {
        return None;
    }
    Some(format!("{scheme}://x.com{}", &rest[end..]))
}

#[cfg(test)]
mod tests {
    use super::custom_link;

    #[test]
    fn mirrors_become_x_links() {
        assert_eq!(custom_link("https://fxtwitter.com/a/status/1?s=20").as_deref(), Some("https://x.com/a/status/1?s=20"));
        assert_eq!(custom_link("https://d.FixupX.com/a/status/1").as_deref(), Some("https://x.com/a/status/1"));
        assert_eq!(custom_link("http://vxtwitter.com").as_deref(), Some("http://x.com"));
        assert_eq!(custom_link("https://example.com/fxtwitter.com"), None);
        assert_eq!(custom_link("https://x.com/a"), None);
        assert_eq!(custom_link("https://evilfxtwitter.com/a"), None);
        assert_eq!(custom_link("fxtwitter.com/a"), None);
    }
}
