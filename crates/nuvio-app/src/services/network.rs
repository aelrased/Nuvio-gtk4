//! Settings → Network: the app-wide encrypted-DNS choice.
//!
//! The value lives in the NextGen store (`dns.json`), not in a profile: it changes how this device
//! resolves every host the app talks to. `nuvio-core` applies it to new requests immediately; the
//! clients that already exist rebuild their DNS client on the next lookup.

pub use nuvio_core::net::DnsConfig;
use nuvio_store::nextgen::AppStore;

const STORE_NAME: &str = "dns";

pub fn settings(store: &AppStore) -> DnsConfig {
    store
        .read::<DnsConfig>(STORE_NAME)
        .ok()
        .flatten()
        .unwrap_or_default()
        .sanitized()
}

/// Saves the choice and applies it to the running app.
pub fn set(store: &AppStore, config: DnsConfig) -> Result<(), String> {
    let config = config.sanitized();
    store
        .write(STORE_NAME, &config)
        .map_err(|error| error.to_string())?;
    nuvio_core::net::set_dns_config(config);
    Ok(())
}

/// A custom DNS JSON endpoint must be HTTPS and name a host.
pub fn valid_custom_url(value: &str) -> bool {
    let value = value.trim();
    if !value.starts_with("https://") {
        return false;
    }
    value[8..]
        .split(['/', '?', '#'])
        .next()
        .is_some_and(|host| !host.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_endpoint_must_be_https_with_a_host() {
        assert!(valid_custom_url("https://dns.example.test/dns-query"));
        assert!(valid_custom_url("https://1.1.1.1/dns-query"));
        assert!(!valid_custom_url("http://dns.example.test/dns-query"));
        assert!(!valid_custom_url("https://"));
        assert!(!valid_custom_url(""));
    }
}
