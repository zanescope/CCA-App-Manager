//! Pure rules shared by profile writers, native portals and HTTP clients.
//! Path helpers expect validated base URLs without queries or fragments.
//! Preserve the exact spelling of the authority and any custom path prefix.

use std::net::{IpAddr, Ipv4Addr};
use url::{Host, Url};

/// Local HTTP is a manual profile capability, never an import or download
/// capability. Check the source spelling before WHATWG normalizes numeric IPs.
pub fn loopback_http(raw: &str) -> Option<Url> {
    let raw = raw.trim();
    let (scheme, rest) = raw.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http")
        || rest
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '\\' | '?' | '#'))
    {
        return None;
    }
    let authority = rest.split('/').next()?.to_ascii_lowercase();
    let suffix = ["127.0.0.1", "[::1]", "localhost"]
        .into_iter()
        .find_map(|host| authority.strip_prefix(host))?;
    if !suffix.is_empty() {
        let port = suffix.strip_prefix(':')?;
        if !port.bytes().all(|b| b.is_ascii_digit()) || port.parse::<u16>().ok()? == 0 {
            return None;
        }
    }
    Url::parse(&format!("http://{rest}")).ok()
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !matches!(
        (a, b, c),
        (0 | 10 | 127 | 224..=255, _, _)
            | (100, 64..=127, _)
            | (169, 254, _)
            | (172, 16..=31, _)
            | (192, 0, 0 | 2)
            | (192, 88, 99)
            | (192, 168, _)
            | (198, 18 | 19, _)
            | (198, 51, 100)
            | (203, 0, 113)
    ) && ip.octets() != [168, 63, 129, 16] // Azure virtual platform address
}

pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => {
            let [a, b, ..] = v6.segments();
            // Global unicast excluding transition, special-purpose and documentation space.
            (a & 0xe000) == 0x2000
                && !(a == 0x2001 && (b < 0x200 || b == 0xdb8))
                && a != 0x2002
                && !(a == 0x3fff && b < 0x1000)
        }
    }
}

/// Check the literal authority of an HTTPS portal or gateway. This performs
/// no DNS lookup. The transport separately checks resolved addresses.
pub fn is_public_authority(authority: &str) -> bool {
    if authority.is_empty()
        || authority.ends_with(':')
        || authority.contains("..")
        || !authority
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b".-:[]".contains(&c))
    {
        return false;
    }
    // Match the URL parser used by HTTP clients, including numeric IPv4 spellings.
    let Ok(url) = Url::parse(&format!("https://{authority}")) else {
        return false;
    };
    if url.port() == Some(0) {
        return false;
    }
    match url.host() {
        Some(Host::Domain(host)) => {
            !host.starts_with('.')
                && !host.ends_with('.')
                && host != "localhost"
                && !host.ends_with(".localhost")
        }
        Some(Host::Ipv4(ip)) => {
            is_public_ip(ip.into()) && url.host_str() == authority.split(':').next()
        }
        Some(Host::Ipv6(ip)) => is_public_ip(ip.into()),
        None => false,
    }
}

fn has_path(base: &str) -> bool {
    base.split_once("://")
        .is_some_and(|(_, rest)| rest.contains('/'))
}

// A host named "v1" or "v1beta" must never be mistaken for a path segment.
fn without_version<'a>(base: &'a str, suffix: &str) -> &'a str {
    let base = base.trim_end_matches('/');
    match base.strip_suffix(suffix) {
        Some(prefix) if has_path(base) => prefix.trim_end_matches('/'),
        _ => base,
    }
}

pub fn without_v1(base: &str) -> &str {
    without_version(base, "/v1")
}

pub fn openai_base(base: &str) -> String {
    format!("{}/v1", without_v1(base))
}

pub fn gemini_base(base: &str) -> String {
    let base = base.trim_end_matches('/');
    if base.ends_with("/v1beta") && has_path(base) {
        return base.to_owned();
    }
    format!("{}/v1beta", without_v1(base))
}

/// Antigravity appends its own GenAI version.
pub fn genai_gateway(base: &str) -> &str {
    without_version(base, "/v1beta")
}

/// For Antigravity OpenAI, only bare authorities need a default path.
/// Custom gateway paths are complete.
pub fn openai_gateway(base: &str) -> String {
    let base = base.trim_end_matches('/');
    if has_path(base) {
        base.to_owned()
    } else {
        format!("{base}/v1")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_host_is_ascii_case_insensitive_without_rewriting_paths() {
        assert_eq!(
            loopback_http("HTTP://LOCALhost:11434/CaseSensitive")
                .unwrap()
                .as_str(),
            "http://localhost:11434/CaseSensitive"
        );
        for host in [
            "LOCALHOST.",
            "LOCALHOST.:80",
            "app.LOCALHOST",
            "LOCALHOST@127.0.0.1",
        ] {
            assert!(loopback_http(&format!("http://{host}/v1")).is_none());
        }
    }

    #[test]
    fn only_literal_loopback_and_decimal_effective_ports_round_trip() {
        for host in ["localhost", "127.0.0.1", "[::1]"] {
            let bare = loopback_http(&format!(" HTTP://{host}/v1 ")).unwrap();
            let port = loopback_http(&format!("http://{host}:80/v1")).unwrap();
            assert_eq!(port, bare);
            assert_eq!(loopback_http(port.as_str()).unwrap(), bare);
            assert_eq!(bare.port_or_known_default(), Some(80));
            for bad in [":", ":0", ":+80", ":65536", ":80@127.0.0.1", "."] {
                assert!(loopback_http(&format!("http://{host}{bad}/v1")).is_none());
            }
        }
        for host in [
            "localhost.localdomain",
            "2130706433",
            "127.1",
            "127.0.0.2",
            "0x7f000001",
            "[::ffff:127.0.0.1]",
            "192.168.1.1",
            "%6cocalhost",
        ] {
            assert!(
                loopback_http(&format!("http://{host}/v1")).is_none(),
                "{host}"
            );
        }
    }

    #[test]
    fn authorities_use_the_transport_address_rules() {
        for host in [
            "api.example.org:8443",
            "v1",
            "8.8.8.8:53",
            "[2606:4700:4700::1111]:443",
        ] {
            assert!(is_public_authority(host), "{host}");
        }
        for host in [
            "localhost",
            "local.LOCALHOST:80",
            "127.0.0.1",
            "127.1",
            "0.0.0.1",
            "168.63.129.16",
            "192.88.99.1",
            "[::1]",
            "[2001:db8::1]:123",
            "example.org:",
            "example.org:0",
            "example.org:65536",
            "a@b",
            "a/b",
            "example..org",
            "example.org.:443",
            ".invalid",
            "example.org:+80",
        ] {
            assert!(!is_public_authority(host), "{host}");
        }
    }

    #[test]
    fn versions_are_path_segments_only() {
        assert_eq!(without_v1("https://v1/"), "https://v1");
        assert_eq!(openai_base("https://v1"), "https://v1/v1");
        assert_eq!(gemini_base("https://v1beta"), "https://v1beta/v1beta");
        assert_eq!(genai_gateway("https://v1beta/"), "https://v1beta");
        assert_eq!(
            genai_gateway("https://v1beta/custom/v1beta/"),
            "https://v1beta/custom"
        );
        assert_eq!(openai_gateway("https://v1///"), "https://v1/v1");
        assert_eq!(
            openai_gateway("https://api.test/custom/"),
            "https://api.test/custom"
        );
        assert_eq!(
            openai_base("https://api.test/custom/"),
            "https://api.test/custom/v1"
        );
        assert_eq!(
            gemini_base("https://api.test/custom/v1/"),
            "https://api.test/custom/v1beta"
        );
    }
}
