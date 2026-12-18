//! Egress guard for webhook deliveries: scheme, host allowlist, resolved-IP
//! checks and a pinned, redirect-free client.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

use reqwest::Url;

#[derive(Debug, Clone, PartialEq, Eq)]
enum HostRule {
    Exact(String),
    /// Stored with the leading dot (`.example.com`); matches subdomains only.
    Suffix(String),
}

#[derive(Debug, Clone)]
pub struct GuardConfig {
    allowlist: Vec<HostRule>,
    /// Dev-profile receivers: for these host names (still subject to the
    /// allowlist) http and private, loopback and link-local addresses pass.
    dev_receiver_hosts: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Scheme,
    HostNotAllowed,
    Resolve(String),
    ForbiddenAddress(IpAddr),
    BadUrl,
}

fn normalize(host: &str) -> String {
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}

impl GuardConfig {
    /// Parse a comma-separated list of exact hosts or `*.suffix` wildcards.
    /// An empty list allows nothing.
    pub fn from_allowlist(s: &str) -> Self {
        let allowlist = s
            .split(',')
            .map(normalize)
            .filter(|e| !e.is_empty())
            .filter_map(|e| match e.strip_prefix("*.") {
                Some("") => None,
                Some(suffix) => Some(HostRule::Suffix(format!(".{suffix}"))),
                None => Some(HostRule::Exact(e)),
            })
            .collect();
        Self {
            allowlist,
            dev_receiver_hosts: Vec::new(),
        }
    }

    /// Name dev receiver hosts from a comma-separated list. Callers must only
    /// pass a non-empty list in the dev profile.
    #[must_use]
    pub fn with_dev_receiver_hosts(mut self, hosts: &str) -> Self {
        self.dev_receiver_hosts = hosts
            .split(',')
            .map(normalize)
            .filter(|h| !h.is_empty())
            .collect();
        self
    }

    /// Test-only constructor; never reachable from env or config.
    #[doc(hidden)]
    pub fn for_tests_allow_loopback(allowlist: &str) -> Self {
        Self::from_allowlist(allowlist).with_dev_receiver_hosts("127.0.0.1")
    }

    fn is_dev_receiver(&self, host: &str) -> bool {
        self.dev_receiver_hosts.iter().any(|h| h == host)
    }

    fn host_allowed(&self, host: &str, is_ip: bool) -> bool {
        self.allowlist.iter().any(|r| match r {
            HostRule::Exact(h) => h == host,
            // Wildcards never apply to IP literals.
            HostRule::Suffix(s) => !is_ip && host.len() > s.len() && host.ends_with(s.as_str()),
        })
    }
}

/// Validate scheme, userinfo and allowlist. Returns the normalised host and
/// port. Callers must connect using this host, not the raw URL host.
pub fn check_url(cfg: &GuardConfig, url: &Url) -> Result<(String, u16), Refusal> {
    let raw = url.host_str().unwrap_or("");
    let raw = raw.trim_start_matches('[').trim_end_matches(']');
    let (host, is_ip) = match raw.parse::<IpAddr>() {
        Ok(ip) => (ip.to_string(), true),
        Err(_) => (normalize(raw), false),
    };
    match url.scheme() {
        "https" => {}
        "http" if cfg.is_dev_receiver(&host) => {}
        _ => return Err(Refusal::Scheme),
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(Refusal::BadUrl);
    }
    if url.host_str().is_none() {
        return Err(Refusal::BadUrl);
    }
    let port = url.port_or_known_default().ok_or(Refusal::BadUrl)?;
    if host.is_empty() || !cfg.host_allowed(&host, is_ip) {
        return Err(Refusal::HostNotAllowed);
    }
    Ok((host, port))
}

fn forbidden_v4(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    a == 0
        || a == 10
        || a == 127
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && b == 168)
        || a >= 224 // multicast, reserved 240/4, broadcast
}

/// True for every address class the guard refuses to connect to.
pub fn is_forbidden(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => forbidden_v4(v4),
        IpAddr::V6(v6) => forbidden_v6(v6),
    }
}

fn forbidden_v6(ip: Ipv6Addr) -> bool {
    let s = ip.segments();
    let embedded = |hi: u16, lo: u16| {
        let [a, b] = hi.to_be_bytes();
        let [c, d] = lo.to_be_bytes();
        forbidden_v4(Ipv4Addr::new(a, b, c, d))
    };
    if ip.is_unspecified() || ip.is_loopback() {
        return true;
    }
    if s[..6] == [0, 0, 0, 0, 0, 0xffff] // IPv4-mapped
        || s[..6] == [0, 0, 0, 0, 0, 0] // IPv4-compatible
        || s[..6] == [0x64, 0xff9b, 0, 0, 0, 0]
    // NAT64 well-known prefix
    {
        return embedded(s[6], s[7]);
    }
    if s[0] == 0x2002 {
        return embedded(s[1], s[2]); // 6to4 embeds a v4 address
    }
    (s[0] & 0xfe00) == 0xfc00 // fc00::/7
        || (s[0] & 0xffc0) == 0xfe80 // fe80::/10
        || (s[0] & 0xffc0) == 0xfec0 // fec0::/10 site-local
        || (s[0] & 0xff00) == 0xff00 // ff00::/8
}

/// Resolve once and require every returned address to be permitted. Returns
/// the first address, to be pinned for the connection.
pub async fn resolve_checked(
    cfg: &GuardConfig,
    host: &str,
    port: u16,
) -> Result<SocketAddr, Refusal> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host, port))
        .await
        .map_err(|e| Refusal::Resolve(e.to_string()))?
        .collect();
    for a in &addrs {
        let ip = a.ip();
        if is_forbidden(ip) && !cfg.is_dev_receiver(&normalize(host)) {
            return Err(Refusal::ForbiddenAddress(ip));
        }
    }
    addrs
        .first()
        .copied()
        .ok_or_else(|| Refusal::Resolve("no addresses".into()))
}

/// Client pinned to `addr` for `host`: no redirects, no proxy, 5 s timeout.
pub fn pinned_client(host: &str, addr: SocketAddr) -> reqwest::Client {
    reqwest::Client::builder()
        .resolve(host, addr)
        // A trailing-dot form of the host must not fall back to fresh DNS.
        .resolve(&format!("{}.", host.trim_end_matches('.')), addr)
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(5))
        .no_proxy()
        .build()
        .expect("static reqwest client configuration is valid")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().expect("ip")
    }

    fn url(s: &str) -> Url {
        Url::parse(s).expect("url")
    }

    #[test]
    fn forbidden_table() {
        let refused = [
            "0.0.0.0",
            "0.1.2.3",
            "10.0.0.1",
            "10.255.255.255",
            "127.0.0.1",
            "127.255.255.254",
            "100.64.0.0",
            "100.127.255.255",
            "169.254.0.1",
            "169.254.169.254",
            "172.16.0.0",
            "172.31.255.255",
            "192.168.0.1",
            "192.168.255.255",
            "224.0.0.1",
            "239.255.255.255",
            "240.0.0.1",
            "255.255.255.255",
            "::",
            "::1",
            "fc00::1",
            "fd12:3456::1",
            "fe80::1",
            "febf::1",
            "ff02::1",
            "::ffff:127.0.0.1",
            "::ffff:10.1.2.3",
            "::ffff:169.254.169.254",
            "::127.0.0.1",
            "::10.0.0.1",
            "64:ff9b::a00:1",
            "64:ff9b::7f00:1",
            "2002:a00:1::1",
            "fec0::1",
        ];
        for s in refused {
            assert!(is_forbidden(ip(s)), "{s} should be refused");
        }
        let allowed = [
            "8.8.8.8",
            "1.1.1.1",
            "172.15.255.255",
            "172.32.0.0",
            "100.63.255.255",
            "100.128.0.0",
            "169.253.255.255",
            "169.255.0.0",
            "192.167.255.255",
            "192.169.0.0",
            "223.255.255.255",
            "9.255.255.255",
            "11.0.0.0",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2606:4700:4700::1111",
            "2001:4860:4860::8888",
            "2002:808:808::1",
        ];
        for s in allowed {
            assert!(!is_forbidden(ip(s)), "{s} should be allowed");
        }
    }

    #[test]
    fn allowlist_matching() {
        let cfg = GuardConfig::from_allowlist(" Example.com. , *.Hooks.Example.org,, *. ,*");
        let ok = |u: &str| check_url(&cfg, &url(u));
        assert_eq!(ok("https://example.com/x"), Ok(("example.com".into(), 443)));
        assert_eq!(
            ok("https://EXAMPLE.COM./x"),
            Ok(("example.com".into(), 443))
        );
        assert_eq!(
            ok("https://a.hooks.example.org:8443/"),
            Ok(("a.hooks.example.org".into(), 8443))
        );
        assert_eq!(ok("https://x.y.hooks.example.org/").map(|r| r.1), Ok(443));
        for bad in [
            "https://hooks.example.org/",
            "https://evil-example.com/",
            "https://example.com.evil.net/",
            "https://sub.example.com/",
            "https://evilhooks.example.org/",
            "https://other.test/",
        ] {
            assert_eq!(ok(bad), Err(Refusal::HostNotAllowed), "{bad}");
        }
    }

    #[test]
    fn wildcard_suffix_trick() {
        let cfg = GuardConfig::from_allowlist("*.example.com");
        assert!(check_url(&cfg, &url("https://a.example.com/")).is_ok());
        assert!(check_url(&cfg, &url("https://evil-example.com/")).is_err());
        assert!(check_url(&cfg, &url("https://example.com/")).is_err());
    }

    #[test]
    fn empty_allowlist_allows_nothing() {
        let cfg = GuardConfig::from_allowlist("");
        assert_eq!(
            check_url(&cfg, &url("https://example.com/")),
            Err(Refusal::HostNotAllowed)
        );
    }

    #[test]
    fn scheme_and_userinfo_refused() {
        let cfg = GuardConfig::from_allowlist("example.com");
        assert_eq!(
            check_url(&cfg, &url("http://example.com/")),
            Err(Refusal::Scheme)
        );
        assert_eq!(
            check_url(&cfg, &url("ftp://example.com/")),
            Err(Refusal::Scheme)
        );
        assert_eq!(
            check_url(&cfg, &url("https://u@example.com/")),
            Err(Refusal::BadUrl)
        );
        assert_eq!(
            check_url(&cfg, &url("https://u:p@example.com/")),
            Err(Refusal::BadUrl)
        );
        assert_eq!(
            check_url(&cfg, &url("https://:p@example.com/")),
            Err(Refusal::BadUrl)
        );
    }

    #[test]
    fn ip_literals_need_exact_allowlisting() {
        let cfg = GuardConfig::from_allowlist("*.0.0.1,8.8.8.8,[::1]");
        assert!(check_url(&cfg, &url("https://127.0.0.1/")).is_err());
        assert!(check_url(&cfg, &url("https://8.8.4.4/")).is_err());
        assert_eq!(
            check_url(&cfg, &url("https://8.8.8.8/")),
            Ok(("8.8.8.8".into(), 443))
        );
    }

    #[test]
    fn loopback_http_only_with_test_flag() {
        let prod = GuardConfig::from_allowlist("127.0.0.1");
        assert_eq!(
            check_url(&prod, &url("http://127.0.0.1:9/")),
            Err(Refusal::Scheme)
        );
        let t = GuardConfig::for_tests_allow_loopback("127.0.0.1");
        assert_eq!(
            check_url(&t, &url("http://127.0.0.1:9/")),
            Ok(("127.0.0.1".into(), 9))
        );
        assert_eq!(
            check_url(&t, &url("ftp://127.0.0.1/")),
            Err(Refusal::Scheme)
        );
    }

    #[tokio::test]
    async fn resolve_refuses_loopback_unless_test_flag() {
        let prod = GuardConfig::from_allowlist("127.0.0.1");
        assert_eq!(
            resolve_checked(&prod, "127.0.0.1", 80).await,
            Err(Refusal::ForbiddenAddress(ip("127.0.0.1")))
        );
        assert_eq!(
            resolve_checked(&prod, "169.254.169.254", 80).await,
            Err(Refusal::ForbiddenAddress(ip("169.254.169.254")))
        );
        let t = GuardConfig::for_tests_allow_loopback("127.0.0.1");
        assert_eq!(
            resolve_checked(&t, "127.0.0.1", 80).await,
            Ok("127.0.0.1:80".parse().expect("addr"))
        );
        // Hosts not named as dev receivers stay refused.
        assert!(resolve_checked(&t, "10.0.0.1", 80).await.is_err());
    }

    #[tokio::test]
    async fn named_dev_host_gets_http_and_private_ip_others_do_not() {
        let cfg = GuardConfig::from_allowlist("10.0.0.5,192.168.1.9")
            .with_dev_receiver_hosts(" 10.0.0.5 ,");
        assert_eq!(
            check_url(&cfg, &url("http://10.0.0.5:9/")),
            Ok(("10.0.0.5".into(), 9))
        );
        assert_eq!(
            resolve_checked(&cfg, "10.0.0.5", 9).await,
            Ok("10.0.0.5:9".parse().expect("addr"))
        );
        // Allowlisted but not named: http and the private address stay refused.
        assert_eq!(
            check_url(&cfg, &url("http://192.168.1.9/")),
            Err(Refusal::Scheme)
        );
        assert_eq!(
            resolve_checked(&cfg, "192.168.1.9", 443).await,
            Err(Refusal::ForbiddenAddress(ip("192.168.1.9")))
        );
        // Named but not allowlisted: still refused.
        let cfg = GuardConfig::from_allowlist("example.com").with_dev_receiver_hosts("10.0.0.5");
        assert_eq!(
            check_url(&cfg, &url("http://10.0.0.5/")),
            Err(Refusal::HostNotAllowed)
        );
    }

    #[tokio::test]
    async fn resolve_public_literal_ok() {
        let cfg = GuardConfig::from_allowlist("8.8.8.8");
        assert_eq!(
            resolve_checked(&cfg, "8.8.8.8", 443).await,
            Ok("8.8.8.8:443".parse().expect("addr"))
        );
    }

    #[test]
    fn pinned_client_builds() {
        let _ = pinned_client("example.com", "8.8.8.8:443".parse().expect("addr"));
    }
}
