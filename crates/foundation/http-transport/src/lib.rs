//! Direct, DNS-pinned connections. Callers own their redirect and credential rules.
use std::collections::VecDeque;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use reqwest::{header::HeaderMap, Client, Response};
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

fn is_public(ip: IpAddr) -> bool {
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

fn local_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Domain(h)) => h.trim_end_matches('.').eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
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
            self == Self::PublicHttpsOrLocalService && ip.is_loopback()
        } else {
            is_public(ip)
        }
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
struct PoolKey {
    host: String,
    addresses: Vec<SocketAddr>,
    read_timeout: Duration,
    single_attempt: bool,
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

    fn for_answers(
        &self,
        policy: AddressPolicy,
        url: &Url,
        mut addresses: Vec<SocketAddr>,
        read_timeout: Duration,
        single_attempt: bool,
    ) -> Result<Client, TransportError> {
        let local = local_host(url);
        if addresses.is_empty() || addresses.iter().any(|a| !policy.allows(local, a.ip())) {
            return Err(TransportError::Policy("主机解析结果包含禁止访问的网络地址"));
        }
        addresses.sort_unstable();
        addresses.dedup();
        let key = PoolKey {
            host: url.host_str().unwrap().to_owned(),
            addresses,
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
            .user_agent("CCA-App-Manager/0.1.0")
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(read_timeout)
            .dns_resolver(Arc::new(PinnedDns {
                host: key.host.clone(),
                addresses: key.addresses.clone(),
            }));
        let builder = if key.single_attempt {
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

    #[tokio::test]
    async fn each_resolution_is_filtered_before_pool_reuse_and_pinned_dns_cannot_fallback() {
        let pool = PinnedClients::default();
        let public = AddressPolicy::PublicHttps;
        let url = Url::parse("https://example.test/artifact").unwrap();
        let good = "93.184.216.34:443".parse().unwrap();
        let rebound = "127.0.0.1:443".parse().unwrap();
        pool.for_answers(public, &url, vec![good], READ_TIMEOUT, false)
            .unwrap();
        for batch in [vec![], vec![rebound], vec![good, rebound]] {
            assert!(pool
                .for_answers(public, &url, batch, READ_TIMEOUT, false)
                .is_err());
        }
        assert_eq!(pool.entries.lock().unwrap().len(), 1);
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
            "2001:db8::1",
            "2002::1",
            "3fff::a",
        ] {
            let ip: IpAddr = raw.parse().unwrap();
            assert!(!is_public(ip), "{raw}");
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
            assert!(is_public(raw.parse().unwrap()));
        }
    }
}
