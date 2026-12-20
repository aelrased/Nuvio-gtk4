//! HTTP client with DNS-over-HTTPS chosen in Settings → Network.
//!
//! Some networks answer DNS lookups with a dead address instead of refusing them, so the usual
//! "resolution failed" retry never happens. When a provider is selected, [`DohResolver`] asks it
//! over HTTPS first (DNS JSON API) and uses the addresses it returns; system DNS is the fallback.
//! TLS still sees the original hostname, so certificates and SNI are unchanged. Local names
//! (`localhost`, `*.local`, single-label hosts) always keep the system resolver.
//!
//! Environment (advanced overrides, all optional):
//! - `NUVIO_DOH_URL` — use this DNS JSON endpoint as the custom provider.
//! - `NUVIO_DOH_OFF` — start with encrypted DNS off (otherwise Cloudflare is the default).
//! - `NUVIO_DOH_POISONED` — comma-separated extra IPs that count as poisoned answers.

use crate::CoreError;
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::str::FromStr;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

pub const DEFAULT_DOH: &str = "https://cloudflare-dns.com/dns-query";
pub const GOOGLE_DOH: &str = "https://dns.google/resolve";
pub const QUAD9_DOH: &str = "https://dns.quad9.net:5053/dns-query";
const CACHE_TTL: Duration = Duration::from_secs(10 * 60);

/// The user's choice from Settings → Network. Saved app-wide, not per profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DnsConfig {
    /// `off`, `cloudflare`, `google`, `quad9` or `custom`.
    pub mode: String,
    /// DNS JSON endpoint used when `mode` is `custom`.
    pub custom_url: String,
}

impl Default for DnsConfig {
    fn default() -> Self {
        // Keep the previous always-on fallback behaviour unless the user picks something else.
        Self {
            mode: "cloudflare".into(),
            custom_url: String::new(),
        }
    }
}

impl DnsConfig {
    /// `None` for `off` (or a custom provider with no URL): use only the network's DNS.
    pub fn endpoint(&self) -> Option<String> {
        match self.mode.trim().to_ascii_lowercase().as_str() {
            "cloudflare" => Some(DEFAULT_DOH.into()),
            "google" => Some(GOOGLE_DOH.into()),
            "quad9" => Some(QUAD9_DOH.into()),
            "custom" => {
                let url = self.custom_url.trim();
                (!url.is_empty()).then(|| url.to_string())
            }
            _ => None,
        }
    }

    pub fn sanitized(mut self) -> Self {
        let mode = self.mode.trim().to_ascii_lowercase();
        self.mode = if ["off", "cloudflare", "google", "quad9", "custom"].contains(&mode.as_str()) {
            mode
        } else {
            "cloudflare".into()
        };
        self.custom_url = self.custom_url.trim().to_string();
        self
    }

    fn from_env() -> Self {
        if let Ok(url) = std::env::var("NUVIO_DOH_URL") {
            if !url.trim().is_empty() {
                return Self {
                    mode: "custom".into(),
                    custom_url: url,
                }
                .sanitized();
            }
        }
        if std::env::var("NUVIO_DOH_OFF").is_ok_and(|value| !value.trim().is_empty()) {
            return Self {
                mode: "off".into(),
                custom_url: String::new(),
            };
        }
        Self::default()
    }
}

static DNS_CONFIG: OnceLock<RwLock<DnsConfig>> = OnceLock::new();

fn dns_config() -> &'static RwLock<DnsConfig> {
    DNS_CONFIG.get_or_init(|| RwLock::new(DnsConfig::from_env()))
}

/// Replaces the process-wide choice. Called when settings load and on every UI change.
pub fn set_dns_config(config: DnsConfig) {
    *dns_config().write().expect("dns config lock") = config.sanitized();
}

/// Current choice (for diagnostics and the settings screen).
pub fn current_dns_config() -> DnsConfig {
    dns_config().read().expect("dns config lock").clone()
}

fn endpoint() -> Option<String> {
    current_dns_config().endpoint()
}

/// A local name (no dot, `.local`, `.localhost`) must keep using the system resolver.
fn is_local(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    !host.contains('.') || host.ends_with(".local") || host.ends_with(".localhost")
}

fn known_poison(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            v4.is_unspecified()
                || v4.is_loopback()
                || v4.is_broadcast()
                || v4 == Ipv4Addr::new(127, 0, 0, 53) // systemd's stub answers every name
                || v4 == Ipv4Addr::new(0, 0, 0, 0)
        }
        IpAddr::V6(v6) => v6.is_unspecified() || v6.is_loopback() || v6 == Ipv6Addr::UNSPECIFIED,
    }
}

fn poison_extra(ip: IpAddr) -> bool {
    std::env::var("NUVIO_DOH_POISONED")
        .map(|list| {
            list.split(',')
                .filter_map(|s| s.trim().parse::<IpAddr>().ok())
                .any(|p| p == ip)
        })
        .unwrap_or(false)
}

fn bad_answer(addrs: &[SocketAddr], host: &str) -> bool {
    addrs.is_empty()
        || (!is_local(host)
            && addrs
                .iter()
                .any(|a| known_poison(a.ip()) || poison_extra(a.ip())))
}

/// The built-in providers are pinned to their public IPs: the encrypted lookup itself must not
/// depend on the (possibly poisoned) DNS it is meant to replace. Custom endpoints use system DNS.
fn pinned(endpoint: &str) -> Option<(&'static str, u16, &'static [&'static str])> {
    match endpoint {
        DEFAULT_DOH => Some(("cloudflare-dns.com", 443, &["1.1.1.1", "1.0.0.1"])),
        GOOGLE_DOH => Some(("dns.google", 443, &["8.8.8.8", "8.8.4.4"])),
        QUAD9_DOH => Some(("dns.quad9.net", 5053, &["9.9.9.9", "149.112.112.112"])),
        _ => None,
    }
}

/// Parses the `Answer` array of a DNS JSON response into IP addresses.
pub fn parse_doh_json(body: &str) -> Vec<IpAddr> {
    let Ok(json) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    let Some(answers) = json.get("Answer").and_then(Value::as_array) else {
        return Vec::new();
    };
    answers
        .iter()
        .filter_map(|answer| {
            let kind = answer.get("type").and_then(Value::as_i64).unwrap_or(0);
            let data = answer.get("data").and_then(Value::as_str)?;
            match kind {
                1 | 28 => data.trim().parse::<IpAddr>().ok(),
                _ => None,
            }
        })
        .collect()
}

#[derive(Clone)]
pub struct DohResolver {
    inner: Arc<DohInner>,
}

struct DohInner {
    cache: Mutex<HashMap<String, (Instant, Vec<IpAddr>)>>,
    /// `(endpoint, client)`: rebuilt when the user changes provider in Settings.
    http: RwLock<Option<(String, reqwest::Client)>>,
}

impl DohResolver {
    pub fn new() -> Result<Self, CoreError> {
        Ok(Self {
            inner: Arc::new(DohInner {
                cache: Mutex::new(HashMap::new()),
                http: RwLock::new(None),
            }),
        })
    }

    fn http(&self) -> Option<reqwest::Client> {
        let endpoint = endpoint()?;
        {
            let guard = self.inner.http.read().expect("doh client lock");
            if let Some((cached, client)) = guard.as_ref() {
                if cached == &endpoint {
                    return Some(client.clone());
                }
            }
        }
        let mut builder = reqwest::Client::builder()
            .user_agent(concat!("NuvioAstra/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(6));
        if let Some((host, port, ips)) = pinned(&endpoint) {
            for ip in ips {
                if let Ok(addr) = format!("{ip}:{port}").parse() {
                    builder = builder.resolve(host, addr);
                }
            }
        }
        let client = builder.build().ok()?;
        let mut guard = self.inner.http.write().expect("doh client lock");
        let changed = guard
            .as_ref()
            .map(|(cached, _)| cached != &endpoint)
            .unwrap_or(true);
        if changed {
            *guard = Some((endpoint.clone(), client.clone()));
        }
        drop(guard);
        // Answers from the previous provider must not survive the change.
        if changed {
            self.inner.cache.lock().expect("doh cache").clear();
        }
        Some(client)
    }

    async fn query(&self, endpoint: &str, host: &str) -> Vec<IpAddr> {
        let Some(client) = self.http() else {
            return Vec::new();
        };
        let run = |kind: &'static str| {
            let url = endpoint.to_string();
            let http = client.clone();
            let host = host.to_string();
            async move {
                let response = http
                    .get(&url)
                    .query(&[("name", host.as_str()), ("type", kind)])
                    .header("Accept", "application/dns-json")
                    .send()
                    .await
                    .ok()?;
                let body = response.text().await.ok()?;
                Some(parse_doh_json(&body))
            }
        };
        let (a, aaaa) = tokio::join!(run("A"), run("AAAA"));
        let mut ips = a.unwrap_or_default();
        if ips.is_empty() {
            ips = aaaa.unwrap_or_default();
        }
        ips
    }

    async fn resolve_over_https(&self, endpoint: &str, host: &str) -> Vec<IpAddr> {
        {
            let cache = self.inner.cache.lock().expect("doh cache");
            if let Some((at, ips)) = cache.get(host) {
                if at.elapsed() < CACHE_TTL {
                    return ips.clone();
                }
            }
        }
        let ips = self.query(endpoint, host).await;
        if !ips.is_empty() {
            let mut cache = self.inner.cache.lock().expect("doh cache");
            cache.insert(host.to_string(), (Instant::now(), ips.clone()));
        }
        ips
    }
}

async fn system_addrs(host: &str) -> Vec<SocketAddr> {
    tokio::net::lookup_host((host, 0))
        .await
        .map(|found| found.collect())
        .unwrap_or_default()
}

impl Resolve for DohResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_string();
        let resolver = self.clone();
        Box::pin(async move {
            if is_local(&host) {
                let addrs = system_addrs(&host).await;
                return if addrs.is_empty() {
                    Err("no DNS answer".into())
                } else {
                    Ok(Box::new(addrs.into_iter()) as Addrs)
                };
            }
            if let Some(endpoint) = endpoint() {
                let from_doh: Vec<SocketAddr> = resolver
                    .resolve_over_https(&endpoint, &host)
                    .await
                    .into_iter()
                    .map(|ip| SocketAddr::new(ip, 0))
                    .filter(|address| !bad_answer(&[*address], &host))
                    .collect();
                if !from_doh.is_empty() {
                    return Ok(Box::new(from_doh.into_iter()) as Addrs);
                }
            }
            let addrs = system_addrs(&host).await;
            if addrs.is_empty() {
                return Err("no DNS answer".into());
            }
            Ok(Box::new(addrs.into_iter()) as Addrs)
        })
    }
}

fn client_builder() -> Result<reqwest::ClientBuilder, CoreError> {
    Ok(reqwest::Client::builder()
        .dns_resolver(DohResolver::new()?)
        .connect_timeout(Duration::from_secs(60))
        .read_timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::limited(10))
        .user_agent(concat!("NuvioAstra/", env!("CARGO_PKG_VERSION"))))
}

/// Shared client for addons, debrid APIs and the local relay.
pub fn http_client() -> Result<reqwest::Client, CoreError> {
    Ok(client_builder()?.build()?)
}

/// A builder with the same DoH resolver, for callers that need per-request settings such as
/// pinned addresses (the plugin sandbox pins the IP it validated before connecting).
pub fn http_client_builder() -> Result<reqwest::ClientBuilder, CoreError> {
    client_builder()
}

/// Resolves a host with the selected provider (or the system resolver when DNS is off).
pub async fn resolve_host(host: &str) -> Result<Vec<SocketAddr>, CoreError> {
    let resolver = DohResolver::new()?;
    let name =
        Name::from_str(host).map_err(|_| CoreError::InvalidPayload("invalid hostname".into()))?;
    let addrs = resolver
        .resolve(name)
        .await
        .map_err(|_| CoreError::InvalidPayload("no DNS answer".into()))?;
    Ok(addrs.collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dns_json_answers_are_parsed() {
        let body = r#"{"Status":0,"Answer":[
            {"name":"a.test.","type":1,"data":"1.2.3.4"},
            {"name":"a.test.","type":28,"data":"2606:4700::1"},
            {"name":"a.test.","type":5,"data":"cname.test."}
        ]}"#;
        let ips = parse_doh_json(body);
        assert_eq!(ips.len(), 2);
        assert!(ips.contains(&"1.2.3.4".parse::<IpAddr>().unwrap()));
        assert!(ips.contains(&"2606:4700::1".parse::<IpAddr>().unwrap()));
        assert!(parse_doh_json("{}").is_empty());
    }

    #[test]
    fn local_names_keep_the_system_resolver() {
        assert!(is_local("localhost"));
        assert!(is_local("printer.local"));
        assert!(!is_local("api.torbox.app"));
    }

    #[test]
    fn poisoned_answers_trigger_the_fallback() {
        let good: Vec<SocketAddr> = vec!["1.1.1.1:443".parse().unwrap()];
        let poisoned: Vec<SocketAddr> = vec!["0.0.0.0:443".parse().unwrap()];
        assert!(!bad_answer(&good, "api.torbox.app"));
        assert!(bad_answer(&poisoned, "api.torbox.app"));
        assert!(bad_answer(&[], "api.torbox.app"));
        assert!(
            !bad_answer(&poisoned, "printer.local"),
            "local names are never sent to DoH"
        );
    }

    #[test]
    fn dns_modes_map_to_endpoints() {
        assert_eq!(
            DnsConfig::default().endpoint().as_deref(),
            Some(DEFAULT_DOH)
        );
        assert_eq!(
            DnsConfig {
                mode: "google".into(),
                custom_url: String::new()
            }
            .endpoint()
            .as_deref(),
            Some(GOOGLE_DOH)
        );
        assert_eq!(
            DnsConfig {
                mode: "quad9".into(),
                custom_url: String::new()
            }
            .endpoint()
            .as_deref(),
            Some(QUAD9_DOH)
        );
        assert_eq!(
            DnsConfig {
                mode: "off".into(),
                custom_url: "https://x.test/dns-query".into()
            }
            .endpoint(),
            None
        );
        assert_eq!(
            DnsConfig {
                mode: "custom".into(),
                custom_url: " https://x.test/dns-query ".into()
            }
            .endpoint()
            .as_deref(),
            Some("https://x.test/dns-query")
        );
        assert_eq!(
            DnsConfig {
                mode: "bogus".into(),
                custom_url: String::new()
            }
            .sanitized()
            .mode,
            "cloudflare"
        );
    }

    #[test]
    fn built_in_providers_are_pinned() {
        assert_eq!(
            pinned(DEFAULT_DOH).map(|(host, _, _)| host),
            Some("cloudflare-dns.com")
        );
        assert_eq!(
            pinned(GOOGLE_DOH).map(|(host, _, _)| host),
            Some("dns.google")
        );
        assert_eq!(pinned("https://x.test/dns-query"), None);
    }
}
