//! Direct, DNS-pinned connections with safe TUN Fake-IP and OS HTTPS proxy support.
//! Callers own their redirect and credential rules.
use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use endpoint_policy::is_public_ip;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{header::HeaderMap, Client, Proxy, Response};
pub use tokio_util::sync::CancellationToken;
use url::{Host, Url};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
pub const READ_TIMEOUT: Duration = Duration::from_secs(30);
pub const MAX_REDIRECTS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AddressPolicy {
    PublicHttps,
    PublicHttpsOrLocalService,
}

/// RFC 2544 benchmarking range (`198.18.0.0/15`), universally used on desktop OSes
/// by Clash / Mihomo / sing-box / Surge TUN Fake-IP DNS interception.
/// Never allowed as an IP literal in URLs, only as a DNS answer for a public HTTPS domain
/// whose TLS certificate is still verified end-to-end by rustls against the domain name.
fn is_tun_fake_ip_v4(ip: Ipv4Addr) -> bool {
    matches!(ip.octets(), [198, 18 | 19, _, _])
}

fn local_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(h)) => h.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip == Ipv4Addr::LOCALHOST,
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

impl AddressPolicy {
    pub fn validate(self, url: &Url) -> Result<(), &'static str> {
        if url.host().is_none() || url.port_or_known_default() == Some(0) {
            return Err("URL 缺少有效主机或端口");
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("URL 不得内嵌凭据");
        }
        if url.domain().is_some_and(|host| {
            host.ends_with('.') && host.trim_end_matches('.').eq_ignore_ascii_case("localhost")
        }) {
            return Err("本机地址必须使用不带尾点的 localhost");
        }
        let local = local_host(url);
        if !(url.scheme() == "https"
            || (self == Self::PublicHttpsOrLocalService && local && url.scheme() == "http"))
        {
            return Err("此地址必须使用 HTTPS");
        }
        if local && self == Self::PublicHttps {
            return Err("下载目标必须为公网地址");
        }
        let literal = match url.host() {
            Some(Host::Ipv4(ip)) => Some(IpAddr::V4(ip)),
            Some(Host::Ipv6(ip)) => Some(IpAddr::V6(ip)),
            _ => None,
        };
        if literal.is_some_and(|ip| !self.allows(local, ip)) {
            return Err("禁止访问此网络地址");
        }
        Ok(())
    }

    fn allows(self, local: bool, ip: IpAddr) -> bool {
        if local {
            self == Self::PublicHttpsOrLocalService
                && match ip {
                    IpAddr::V4(v4) => v4 == Ipv4Addr::LOCALHOST,
                    IpAddr::V6(v6) => v6.is_loopback(),
                }
        } else {
            is_public_ip(ip)
        }
    }

    fn allows_resolved(self, url: &Url, ip: IpAddr) -> bool {
        let local = local_host(url);
        if self.allows(local, ip) {
            return true;
        }
        // Permit desktop TUN Fake-IP DNS answers (`198.18.0.0/15`) only for validated public
        // HTTPS domain names (never for IP literals, never for HTTP, never for LAN/loopback/metadata).
        !local
            && url.scheme() == "https"
            && matches!(url.host(), Some(Host::Domain(_)))
            && matches!(ip, IpAddr::V4(v4) if is_tun_fake_ip_v4(v4))
    }
}

pub fn same_https_origin(first: &Url, next: &Url) -> bool {
    first.scheme() == "https" && first.origin() == next.origin()
}

pub fn redirect_target(response: &Response) -> Option<Url> {
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    response
        .url()
        .join(
            response
                .headers()
                .get(reqwest::header::LOCATION)?
                .to_str()
                .ok()?,
        )
        .ok()
}

fn normalize_http_proxy_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let parsed = Url::parse(&with_scheme).ok()?;
    // Workspace reqwest uses rustls HTTP CONNECT proxies (no socks feature enabled).
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host().is_none() {
        return None;
    }
    Some(parsed.to_string())
}

#[cfg(any(windows, test))]
fn parse_windows_proxy_server(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if !trimmed.contains('=') {
        return normalize_http_proxy_url(trimmed);
    }
    let mut http_fallback = None;
    for entry in trimmed.split(';') {
        let Some((scheme, addr)) = entry.split_once('=') else {
            continue;
        };
        let scheme = scheme.trim();
        let addr = addr.trim();
        if scheme.eq_ignore_ascii_case("https") {
            if let Some(url) = normalize_http_proxy_url(addr) {
                return Some(url);
            }
        } else if scheme.eq_ignore_ascii_case("http") && http_fallback.is_none() {
            http_fallback = normalize_http_proxy_url(addr);
        }
    }
    http_fallback
}

fn host_matches_bypass_pattern(host: &str, pattern: &str) -> bool {
    let p = pattern.trim().trim_end_matches('.');
    if p.is_empty() {
        return false;
    }
    if p == "*" {
        return true;
    }
    if p.eq_ignore_ascii_case("<local>") {
        return !host.contains('.');
    }
    let p_no_port = p.split(':').next().unwrap_or(p);
    if let Some(suffix) = p_no_port.strip_prefix("*.") {
        let lower_host = host.to_ascii_lowercase();
        let lower_suffix = suffix.to_ascii_lowercase();
        return lower_host == lower_suffix || lower_host.ends_with(&format!(".{lower_suffix}"));
    }
    if let Some(suffix) = p_no_port.strip_prefix('.') {
        let lower_host = host.to_ascii_lowercase();
        let lower_suffix = suffix.to_ascii_lowercase();
        return lower_host == lower_suffix || lower_host.ends_with(&format!(".{lower_suffix}"));
    }
    host.eq_ignore_ascii_case(p_no_port)
}

fn host_is_bypassed(host: &str, list: &str) -> bool {
    list.split([',', ';'])
        .any(|item| host_matches_bypass_pattern(host, item))
}

#[cfg(windows)]
fn read_windows_system_proxy(target_host: &str) -> Option<String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;

    type Hkey = isize;
    const HKEY_CURRENT_USER: Hkey = -2147483647isize; // 0x80000001
    const KEY_READ: u32 = 0x20019;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const REG_DWORD: u32 = 4;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: Hkey,
            subkey: *const u16,
            options: u32,
            sam_desired: u32,
            result: *mut Hkey,
        ) -> i32;
        fn RegQueryValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: *mut u32,
            val_type: *mut u32,
            data: *mut u8,
            data_len: *mut u32,
        ) -> i32;
        fn RegCloseKey(hkey: Hkey) -> i32;
    }

    struct KeyGuard(Hkey);
    impl Drop for KeyGuard {
        fn drop(&mut self) {
            unsafe {
                RegCloseKey(self.0);
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    fn query_dword(hkey: Hkey, name: &str) -> Option<u32> {
        let wide = to_wide(name);
        let mut ty: u32 = 0;
        let mut val: u32 = 0;
        let mut len: u32 = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                wide.as_ptr(),
                ptr::null_mut(),
                &mut ty,
                (&mut val as *mut u32).cast::<u8>(),
                &mut len,
            )
        };
        (status == 0 && ty == REG_DWORD && len == 4).then_some(val)
    }

    fn query_string(hkey: Hkey, name: &str) -> Option<String> {
        let wide = to_wide(name);
        let mut ty: u32 = 0;
        let mut len: u32 = 0;
        let status = unsafe {
            RegQueryValueExW(
                hkey,
                wide.as_ptr(),
                ptr::null_mut(),
                &mut ty,
                ptr::null_mut(),
                &mut len,
            )
        };
        if status != 0 || !(ty == REG_SZ || ty == REG_EXPAND_SZ) || len == 0 || len > 8192 {
            return None;
        }
        let mut buf = vec![0u8; len as usize];
        let status2 = unsafe {
            RegQueryValueExW(
                hkey,
                wide.as_ptr(),
                ptr::null_mut(),
                &mut ty,
                buf.as_mut_ptr(),
                &mut len,
            )
        };
        if status2 != 0 {
            return None;
        }
        let u16s: Vec<u16> = buf[..len as usize]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        let end = u16s.iter().position(|&c| c == 0).unwrap_or(u16s.len());
        String::from_utf16(&u16s[..end]).ok()
    }

    let subkey = to_wide("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");
    let mut hkey: Hkey = 0;
    let open_status =
        unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey) };
    if open_status != 0 {
        return None;
    }
    let _guard = KeyGuard(hkey);
    if query_dword(hkey, "ProxyEnable") != Some(1) {
        return None;
    }
    if let Some(override_list) = query_string(hkey, "ProxyOverride") {
        if host_is_bypassed(target_host, &override_list) {
            return None;
        }
    }
    let server = query_string(hkey, "ProxyServer")?;
    parse_windows_proxy_server(&server)
}

#[cfg(not(windows))]
fn read_windows_system_proxy(_target_host: &str) -> Option<String> {
    None
}

fn resolve_system_https_proxy(url: &Url) -> Option<String> {
    if url.scheme() != "https" || local_host(url) {
        return None;
    }
    let host = url.host_str()?;
    for var in ["NO_PROXY", "no_proxy"] {
        if let Ok(list) = std::env::var(var) {
            if host_is_bypassed(host, &list) {
                return None;
            }
        }
    }
    for var in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
        if let Ok(raw) = std::env::var(var) {
            if let Some(proxy_url) = normalize_http_proxy_url(&raw) {
                return Some(proxy_url);
            }
        }
    }
    read_windows_system_proxy(host)
}

// The connector cannot fall back to a second system DNS lookup.
#[derive(Debug)]
struct PinnedDns {
    host: String,
    addresses: Vec<SocketAddr>,
}

impl Resolve for PinnedDns {
    fn resolve(&self, name: Name) -> Resolving {
        let matches = name.as_str().eq_ignore_ascii_case(&self.host);
        let addresses = self.addresses.clone();
        Box::pin(async move {
            if !matches {
                return Err(io::Error::other("unexpected DNS name for pinned connection").into());
            }
            Ok(Box::new(addresses.into_iter()) as Addrs)
        })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error("{0}")]
    Policy(&'static str),
    #[error("主机解析失败")]
    Dns,
    #[error("HTTP 请求失败：{0}")]
    Http(reqwest::Error),
}

#[derive(PartialEq, Eq)]
enum PoolKey {
    Direct {
        host: String,
        addresses: Vec<SocketAddr>,
        read_timeout: Duration,
        single_attempt: bool,
    },
    Proxy {
        proxy_url: String,
        read_timeout: Duration,
        single_attempt: bool,
    },
}

#[derive(Default)]
pub struct PinnedClients {
    entries: Mutex<VecDeque<(PoolKey, Client)>>,
    #[cfg(feature = "test-tls")]
    test_root: Option<reqwest::Certificate>,
}

impl PinnedClients {
    #[cfg(feature = "test-tls")]
    pub fn trusting_fixture_certificate(root: reqwest::Certificate) -> Self {
        Self {
            test_root: Some(root),
            ..Self::default()
        }
    }

    pub fn shared() -> &'static Self {
        static POOL: OnceLock<PinnedClients> = OnceLock::new();
        POOL.get_or_init(Self::default)
    }

    pub async fn get(
        &self,
        policy: AddressPolicy,
        url: &Url,
        headers: HeaderMap,
        read_timeout: Duration,
    ) -> Result<Response, TransportError> {
        self.client_for_url(policy, url, read_timeout, false)
            .await?
            .get(url.clone())
            .headers(headers)
            .send()
            .await
            .map_err(|e| TransportError::Http(e.without_url()))
    }

    /// JSON calls use exactly the same address checks and do not follow redirects.
    pub async fn post_json(
        &self,
        policy: AddressPolicy,
        url: &Url,
        headers: HeaderMap,
        body: Vec<u8>,
        read_timeout: Duration,
    ) -> Result<Response, TransportError> {
        self.client_for_url(policy, url, read_timeout, true)
            .await?
            .post(url.clone())
            .headers(headers)
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| TransportError::Http(e.without_url()))
    }

    async fn client_for_url(
        &self,
        policy: AddressPolicy,
        url: &Url,
        read_timeout: Duration,
        single_attempt: bool,
    ) -> Result<Client, TransportError> {
        policy.validate(url).map_err(TransportError::Policy)?;
        // When the user has configured an OS/env HTTPS proxy (e.g. Clash/Mihomo/v2rayN system proxy)
        // for a validated public HTTPS domain, tunnel via CONNECT through that proxy so remote DNS
        // resolution succeeds even when local ISP DNS poisons GitHub domains. End-to-end TLS
        // certificate verification by rustls still binds to the target domain name.
        if matches!(url.host(), Some(Host::Domain(_))) {
            if let Some(proxy_url) = resolve_system_https_proxy(url) {
                return self.for_proxy(proxy_url, read_timeout, single_attempt);
            }
        }
        let port = url
            .port_or_known_default()
            .ok_or(TransportError::Policy("缺少有效端口"))?;
        let addresses = match url.host().unwrap() {
            Host::Ipv4(ip) => vec![SocketAddr::new(ip.into(), port)],
            Host::Ipv6(ip) => vec![SocketAddr::new(ip.into(), port)],
            Host::Domain(host) => {
                tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::lookup_host((host, port)))
                    .await
                    .map_err(|_| TransportError::Dns)?
                    .map_err(|_| TransportError::Dns)?
                    .collect()
            }
        };
        self.for_answers(policy, url, addresses, read_timeout, single_attempt)
    }

    fn for_proxy(
        &self,
        proxy_url: String,
        read_timeout: Duration,
        single_attempt: bool,
    ) -> Result<Client, TransportError> {
        let key = PoolKey::Proxy {
            proxy_url: proxy_url.clone(),
            read_timeout,
            single_attempt,
        };
        let mut clients = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = clients.iter().position(|(k, _)| *k == key) {
            let cached = clients.remove(index).unwrap();
            let client = cached.1.clone();
            clients.push_back(cached);
            return Ok(client);
        }
        let proxy = Proxy::https(&proxy_url).map_err(|e| TransportError::Http(e.without_url()))?;
        let builder = Client::builder()
            .proxy(proxy)
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .user_agent(concat!("CCA-App-Manager/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(read_timeout);
        let builder = if single_attempt {
            builder.retry(reqwest::retry::never())
        } else {
            builder
        };
        #[cfg(feature = "test-tls")]
        let builder = match &self.test_root {
            Some(cert) => builder.add_root_certificate(cert.clone()),
            None => builder,
        };
        let client = builder
            .build()
            .map_err(|e| TransportError::Http(e.without_url()))?;
        if clients.len() >= 16 {
            clients.pop_front();
        }
        clients.push_back((key, client.clone()));
        Ok(client)
    }

    fn for_answers(
        &self,
        policy: AddressPolicy,
        url: &Url,
        mut addresses: Vec<SocketAddr>,
        read_timeout: Duration,
        single_attempt: bool,
    ) -> Result<Client, TransportError> {
        if policy == AddressPolicy::PublicHttpsOrLocalService
            && url
                .domain()
                .is_some_and(|host| host.eq_ignore_ascii_case("localhost"))
        {
            // macOS /etc/hosts includes fe80::1%lo0 next to ::1. Never dial
            // it. A different link-local, public or LAN answer still fails.
            addresses.retain(|addr| {
                !matches!(addr, SocketAddr::V6(v6)
                if v6.ip().segments() == [0xfe80, 0, 0, 0, 0, 0, 0, 1])
            });
        }
        addresses.sort_unstable();
        addresses.dedup();
        // Some TUN resolvers pair the supported Fake-IP A with a benchmarking
        // AAAA (2001:2::/48). Never dial that AAAA. Only discard it for this
        // exact pair, then apply the usual domain and HTTPS checks to the A.
        if let [SocketAddr::V4(v4), SocketAddr::V6(v6)] = addresses.as_slice() {
            if is_tun_fake_ip_v4(*v4.ip()) && v6.ip().segments()[..3] == [0x2001, 2, 0] {
                addresses.pop();
            }
        }
        if addresses.is_empty()
            || addresses
                .iter()
                .any(|a| !policy.allows_resolved(url, a.ip()))
        {
            return Err(TransportError::Policy("主机解析结果包含禁止访问的网络地址"));
        }
        let host = url.host_str().unwrap().to_owned();
        let key = PoolKey::Direct {
            host: host.clone(),
            addresses: addresses.clone(),
            read_timeout,
            single_attempt,
        };
        let mut clients = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = clients.iter().position(|(k, _)| *k == key) {
            let cached = clients.remove(index).unwrap();
            let client = cached.1.clone();
            clients.push_back(cached);
            return Ok(client);
        }
        let builder = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .user_agent(concat!("CCA-App-Manager/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(read_timeout)
            .dns_resolver(Arc::new(PinnedDns { host, addresses }));
        let builder = if single_attempt {
            builder.retry(reqwest::retry::never())
        } else {
            builder
        };
        #[cfg(feature = "test-tls")]
        let builder = match &self.test_root {
            Some(cert) => builder.add_root_certificate(cert.clone()),
            None => builder,
        };
        let client = builder
            .build()
            .map_err(|e| TransportError::Http(e.without_url()))?;
        if clients.len() >= 16 {
            clients.pop_front();
        }
        clients.push_back((key, client.clone()));
        Ok(client)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn localhost_is_case_insensitive_but_not_a_dotted_alias() {
        let policy = AddressPolicy::PublicHttpsOrLocalService;
        let pool = PinnedClients::default();
        let url = Url::parse("http://LOCALHOST/").unwrap();
        assert!(policy.validate(&url).is_ok());
        assert!(pool
            .for_answers(
                policy,
                &url,
                vec![
                    "[fe80::1%1]:80".parse().unwrap(),
                    "127.0.0.1:80".parse().unwrap()
                ],
                READ_TIMEOUT,
                false
            )
            .is_ok());
        for input in [
            "http://localhost./",
            "http://LOCALHOST../",
            "https://localhost./",
        ] {
            let url = Url::parse(input).unwrap();
            assert!(policy.validate(&url).is_err(), "{url}");
            assert!(AddressPolicy::PublicHttps.validate(&url).is_err(), "{url}");
        }
    }

    #[tokio::test]
    async fn dual_stack_tun_answers_pin_only_the_supported_ipv4_address() {
        let pool = PinnedClients::default();
        let url = Url::parse("https://example.test/artifact").unwrap();
        let v4 = "198.18.1.49:443".parse().unwrap();
        let v6 = "[2001:2::2b]:443".parse().unwrap();
        let public = "93.184.216.34:443".parse().unwrap();
        let connect = |answers| {
            pool.for_answers(
                AddressPolicy::PublicHttps,
                &url,
                answers,
                READ_TIMEOUT,
                false,
            )
        };
        connect(vec![v6, v4]).unwrap();
        connect(vec![v4, v6, v4]).unwrap();
        {
            let entries = pool.entries.lock().unwrap();
            assert_eq!(entries.len(), 1);
            let PoolKey::Direct { addresses, .. } = &entries[0].0 else {
                panic!("expected pinned DNS");
            };
            assert_eq!(addresses, &[v4]);
        }
        // Neither a standalone benchmark AAAA nor an unexpected mixed response
        // may use a cached client, even if the IPv4 answer was seen before.
        for answers in [
            vec![v6],
            vec![public, v6],
            vec![v4, v6, public],
            vec![v4, "[2001:2:1::1]:443".parse().unwrap()],
            vec![v4, v6, "[::1]:443".parse().unwrap()],
            vec![v4, v6, "192.168.1.2:443".parse().unwrap()],
            vec![v4, v6, "169.254.169.254:443".parse().unwrap()],
        ] {
            assert!(connect(answers).is_err());
        }
        assert_eq!(pool.entries.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn each_resolution_is_filtered_before_pool_reuse_and_pinned_dns_cannot_fallback() {
        let pool = PinnedClients::default();
        let public = AddressPolicy::PublicHttps;
        let url = Url::parse("https://example.test/artifact").unwrap();
        let good = "93.184.216.34:443".parse().unwrap();
        let rebound = "127.0.0.1:443".parse().unwrap();
        let fake_ip = "198.18.0.26:443".parse().unwrap();
        pool.for_answers(public, &url, vec![good], READ_TIMEOUT, false)
            .unwrap();
        // Desktop TUN Fake-IP DNS answers (`198.18.0.0/15`) are allowed for public HTTPS domains
        pool.for_answers(public, &url, vec![fake_ip], READ_TIMEOUT, false)
            .unwrap();
        // Real loopback/LAN/metadata rebinding remains strictly blocked
        for batch in [
            vec![],
            vec![rebound],
            vec![good, rebound],
            vec!["169.254.169.254:443".parse().unwrap()],
            vec!["192.168.1.1:443".parse().unwrap()],
        ] {
            assert!(pool
                .for_answers(public, &url, batch, READ_TIMEOUT, false)
                .is_err());
        }
        assert_eq!(pool.entries.lock().unwrap().len(), 2);
        let pinned = PinnedDns {
            host: "example.test".into(),
            addresses: vec![good],
        };
        assert_eq!(
            pinned
                .resolve("example.test".parse().unwrap())
                .await
                .unwrap()
                .collect::<Vec<_>>(),
            [good]
        );
        assert!(pinned.resolve("other.test".parse().unwrap()).await.is_err());
        let local = AddressPolicy::PublicHttpsOrLocalService;
        assert!(pool
            .for_answers(local, &url, vec![rebound], READ_TIMEOUT, false)
            .is_err());
        let localhost = Url::parse("http://localhost:443/").unwrap();
        assert!(pool
            .for_answers(local, &localhost, vec![rebound], READ_TIMEOUT, false)
            .is_ok());
        assert!(pool
            .for_answers(local, &localhost, vec![good], READ_TIMEOUT, false)
            .is_err());
    }

    #[test]
    fn localhost_filters_only_macos_link_local_and_rejects_rebinding() {
        let pool = PinnedClients::default();
        let localhost = Url::parse("http://localhost:80/").unwrap();
        let connect = |answers| {
            pool.for_answers(
                AddressPolicy::PublicHttpsOrLocalService,
                &localhost,
                answers,
                READ_TIMEOUT,
                false,
            )
        };
        let scoped = "[fe80::1%1]:80".parse().unwrap();
        let v4 = "127.0.0.1:80".parse().unwrap();
        let v6 = "[::1]:80".parse().unwrap();
        assert!(connect(vec![v4, v6, scoped]).is_ok());
        assert!(connect(vec![scoped]).is_err());
        for other in [
            "127.0.0.2:80",
            "[fe80::2%1]:80",
            "10.0.0.1:80",
            "8.8.8.8:80",
        ] {
            assert!(
                connect(vec![v4, other.parse().unwrap()]).is_err(),
                "{other}"
            );
        }
    }

    #[test]
    fn address_spaces_are_checked_for_literals_and_resolved_answers() {
        for raw in [
            "0.0.0.0",
            "10.0.0.1",
            "100.100.100.200",
            "127.0.0.1",
            "169.254.169.254",
            "172.20.0.1",
            "168.63.129.16",
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "::ffff:8.8.8.8",
            "fc00::a",
            "fe80::1",
            "64:ff9b::1",
            "ff02::1",
            "2001:2::2b",
            "2001:db8::1",
            "2002::1",
            "3fff::a",
        ] {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(!is_public_ip(ip), "{raw}");
            let formatted = match ip {
                IpAddr::V4(_) => raw.to_string(),
                IpAddr::V6(_) => format!("[{raw}]"),
            };
            let url = Url::parse(&format!("https://{formatted}/")).unwrap();
            assert!(AddressPolicy::PublicHttps.validate(&url).is_err());
            assert_eq!(
                AddressPolicy::PublicHttpsOrLocalService
                    .validate(&url)
                    .is_ok(),
                ip.is_loopback(),
                "{raw}"
            );
        }
        for raw in ["1.1.1.1", "2606:4700:4700::1111"] {
            assert!(is_public_ip(raw.parse().unwrap()));
        }
    }

    #[test]
    fn windows_proxy_server_and_bypass_parsing_handles_common_formats() {
        assert_eq!(
            parse_windows_proxy_server("127.0.0.1:7897").as_deref(),
            Some("http://127.0.0.1:7897/")
        );
        assert_eq!(
            parse_windows_proxy_server("http=127.0.0.1:8080;https=127.0.0.1:7897").as_deref(),
            Some("http://127.0.0.1:7897/")
        );
        assert_eq!(parse_windows_proxy_server("socks=127.0.0.1:7891"), None);
        assert!(host_is_bypassed(
            "localhost",
            "localhost;127.*;*.local;<local>"
        ));
        assert!(host_is_bypassed("intranet", "<local>"));
        assert!(host_is_bypassed("api.corp.local", "*.local"));
        assert!(!host_is_bypassed(
            "raw.githubusercontent.com",
            "localhost;*.local;<local>"
        ));
    }
}
