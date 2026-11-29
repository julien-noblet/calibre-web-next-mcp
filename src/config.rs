use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use clap::{Parser, ValueEnum};
use thiserror::Error;

/// Supported MCP transport modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TransportMode {
    /// Standard input/output (local IDE and agent integration).
    Stdio,
    /// Streamable HTTP transport (K3s / remote deployment).
    Http,
}

/// Default loopback hosts permitted by `rmcp`'s DNS rebinding protection.
pub const DEFAULT_LOOPBACK_HOSTS: [&str; 3] = ["localhost", "127.0.0.1", "::1"];

/// Errors returned when parsing `MCP_ALLOWED_HOSTS` / `--allowed-hosts`.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AllowedHostsError {
    #[error("invalid CIDR entry `{entry}` in MCP_ALLOWED_HOSTS: {reason}")]
    InvalidCidr { entry: String, reason: String },
    #[error("invalid host entry `{entry}` in MCP_ALLOWED_HOSTS")]
    InvalidHost { entry: String },
}

/// An IPv4 or IPv6 CIDR network (e.g. `192.168.1.0/24` or `fd00::/8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpNetwork {
    V4 {
        network: u32,
        mask: u32,
        prefix_len: u8,
    },
    V6 {
        network: u128,
        mask: u128,
        prefix_len: u8,
    },
}

impl IpNetwork {
    /// Parses an IPv4 (`prefix <= 32`) or IPv6 (`prefix <= 128`) CIDR string.
    pub fn parse(raw: &str) -> Result<Self, AllowedHostsError> {
        let entry = raw.trim();
        let Some((ip_part, prefix_part)) = entry.split_once('/') else {
            return Err(AllowedHostsError::InvalidCidr {
                entry: entry.to_owned(),
                reason: "missing '/' prefix separator".to_owned(),
            });
        };

        if prefix_part.is_empty() {
            return Err(AllowedHostsError::InvalidCidr {
                entry: entry.to_owned(),
                reason: "missing prefix length".to_owned(),
            });
        }

        let prefix_len: u8 = prefix_part
            .parse()
            .map_err(|_| AllowedHostsError::InvalidCidr {
                entry: entry.to_owned(),
                reason: format!("invalid prefix length `{prefix_part}`"),
            })?;

        let ip: IpAddr = ip_part
            .parse()
            .map_err(|_| AllowedHostsError::InvalidCidr {
                entry: entry.to_owned(),
                reason: format!("invalid IP address `{ip_part}`"),
            })?;

        match ip {
            IpAddr::V4(v4) => Self::new_v4(v4, prefix_len, entry),
            IpAddr::V6(v6) => Self::new_v6(v6, prefix_len, entry),
        }
    }

    fn new_v4(addr: Ipv4Addr, prefix_len: u8, entry: &str) -> Result<Self, AllowedHostsError> {
        if prefix_len > 32 {
            return Err(AllowedHostsError::InvalidCidr {
                entry: entry.to_owned(),
                reason: format!("IPv4 prefix length {prefix_len} exceeds 32"),
            });
        }
        let mask = if prefix_len == 0 {
            0u32
        } else {
            !0u32 << (32 - prefix_len)
        };
        let network = u32::from(addr) & mask;
        Ok(Self::V4 {
            network,
            mask,
            prefix_len,
        })
    }

    fn new_v6(addr: Ipv6Addr, prefix_len: u8, entry: &str) -> Result<Self, AllowedHostsError> {
        if prefix_len > 128 {
            return Err(AllowedHostsError::InvalidCidr {
                entry: entry.to_owned(),
                reason: format!("IPv6 prefix length {prefix_len} exceeds 128"),
            });
        }
        let mask = if prefix_len == 0 {
            0u128
        } else {
            !0u128 << (128 - prefix_len)
        };
        let network = u128::from(addr) & mask;
        Ok(Self::V6 {
            network,
            mask,
            prefix_len,
        })
    }

    /// Returns `true` if `ip` falls inside this CIDR network.
    #[must_use]
    pub fn contains(&self, ip: IpAddr) -> bool {
        match (*self, ip) {
            (Self::V4 { network, mask, .. }, IpAddr::V4(v4)) => (u32::from(v4) & mask) == network,
            (Self::V6 { network, mask, .. }, IpAddr::V6(v6)) => (u128::from(v6) & mask) == network,
            _ => false,
        }
    }
}

impl fmt::Display for IpNetwork {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::V4 {
                network,
                prefix_len,
                ..
            } => write!(f, "{}/{prefix_len}", Ipv4Addr::from(network)),
            Self::V6 {
                network,
                prefix_len,
                ..
            } => write!(f, "{}/{prefix_len}", Ipv6Addr::from(network)),
        }
    }
}

/// A single entry in `MCP_ALLOWED_HOSTS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowedHostEntry {
    /// Exact hostname or IP literal (normalized lowercase, brackets stripped),
    /// optionally pinned to a specific port.
    Authority { host: String, port: Option<u16> },
    /// IPv4 or IPv6 CIDR network (matches any port).
    Cidr(IpNetwork),
}

impl AllowedHostEntry {
    /// Parses a single trimmed non-empty entry (CIDR if it contains `/`, otherwise host or `host:port`).
    pub fn parse(raw: &str) -> Result<Self, AllowedHostsError> {
        let trimmed = raw.trim();
        if trimmed.contains('/') {
            return IpNetwork::parse(trimmed).map(Self::Cidr);
        }
        let (host, port) =
            parse_host_authority(trimmed).ok_or_else(|| AllowedHostsError::InvalidHost {
                entry: trimmed.to_owned(),
            })?;
        Ok(Self::Authority { host, port })
    }

    /// Returns `true` if a parsed inbound `(host, port)` matches this entry.
    #[must_use]
    pub fn matches(&self, host: &str, port: Option<u16>) -> bool {
        match self {
            Self::Authority {
                host: allowed_host,
                port: allowed_port,
            } => {
                allowed_host.eq_ignore_ascii_case(host)
                    && match allowed_port {
                        Some(expected) => port == Some(*expected),
                        None => true,
                    }
            }
            Self::Cidr(net) => host.parse::<IpAddr>().is_ok_and(|ip| net.contains(ip)),
        }
    }
}

/// Parses an HTTP `Host` header or config authority into `(normalized_host, optional_port)`.
///
/// Accepts:
/// - bare hostname (`calibre-mcp.local`) and `hostname:port` (`calibre-mcp.local:80`)
/// - IPv4 (`192.168.1.150`) and `ipv4:port` (`192.168.1.150:8080`)
/// - bracketed IPv6 (`[fd12::1]`, `[fd12::1]:8080`) and bare IPv6 (`::1`)
///
/// Hostnames are lowercased and IP literals are canonicalized via `IpAddr::to_string()`.
#[must_use]
pub fn parse_host_authority(raw: &str) -> Option<(String, Option<u16>)> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_whitespace() || matches!(b, b'/' | b'@' | b'?' | b'#'))
    {
        return None;
    }

    if let Some(rest) = trimmed.strip_prefix('[') {
        let (addr_str, after_bracket) = rest.split_once(']')?;
        let v6: Ipv6Addr = addr_str.parse().ok()?;
        let port = if after_bracket.is_empty() {
            None
        } else {
            let port_str = after_bracket.strip_prefix(':')?;
            if port_str.is_empty() {
                return None;
            }
            Some(port_str.parse::<u16>().ok()?)
        };
        return Some((v6.to_string(), port));
    }

    // Bare IPv6 literal without brackets (e.g. `::1` in config).
    if let Ok(v6) = trimmed.parse::<Ipv6Addr>() {
        return Some((v6.to_string(), None));
    }

    if let Some((host_part, port_part)) = trimmed.rsplit_once(':') {
        if host_part.is_empty() || host_part.contains(':') || port_part.is_empty() {
            return None;
        }
        let port = port_part.parse::<u16>().ok()?;
        let normalized = normalize_non_ipv6_host(host_part);
        return Some((normalized, Some(port)));
    }

    Some((normalize_non_ipv6_host(trimmed), None))
}

fn normalize_non_ipv6_host(host: &str) -> String {
    host.parse::<IpAddr>()
        .map_or_else(|_| host.to_ascii_lowercase(), |ip| ip.to_string())
}

/// Policy for validating inbound HTTP `Host` headers (DNS rebinding protection).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AllowedHosts {
    /// Default `rmcp` loopback-only protection (`localhost`, `127.0.0.1`, `::1`).
    DefaultLoopback,
    /// Allow the configured hostnames, `host:port` authorities, IPs, and CIDRs
    /// (plus loopback hosts so local probes/port-forwarding keep working).
    AllowList(Vec<AllowedHostEntry>),
    /// Disable `Host` allow-list checking (`*`), permitting any valid `Host` header.
    Any,
}

impl AllowedHosts {
    /// Returns `true` if a raw HTTP `Host` header value is permitted by this policy.
    #[must_use]
    pub fn is_host_allowed(&self, raw_host: &str) -> bool {
        let Some((host, port)) = parse_host_authority(raw_host) else {
            return false;
        };
        match self {
            Self::Any => true,
            Self::DefaultLoopback => DEFAULT_LOOPBACK_HOSTS
                .iter()
                .any(|lb| host.eq_ignore_ascii_case(lb)),
            Self::AllowList(entries) => entries.iter().any(|entry| entry.matches(&host, port)),
        }
    }
}

/// CLI and environment configuration for `calibre-web-next-mcp`.
#[derive(Clone, Parser)]
#[command(name = "calibre-web-next-mcp", version, about)]
pub struct Config {
    /// MCP transport mode.
    #[arg(long, value_enum, env = "MCP_TRANSPORT", default_value_t = TransportMode::Stdio)]
    pub transport: TransportMode,

    /// Bind address when running in `http` transport mode.
    #[arg(long, env = "MCP_HTTP_BIND", default_value = "0.0.0.0:8080")]
    pub http_bind: String,

    /// Comma-separated list of allowed HTTP `Host` headers and/or IPv4/IPv6 CIDRs for DNS
    /// rebinding protection in `http` mode (e.g.
    /// `calibre-mcp.local,calibre-web-next-mcp.calibre.svc.cluster.local,192.168.1.0/24,10.42.0.0/16`).
    /// Bare hostnames/IPs and CIDRs match any port; `host:port` entries match only that exact port.
    /// Loopback hosts (`localhost`, `127.0.0.1`, `::1`) remain allowed alongside explicit entries.
    /// Leave unset/empty for loopback-only default, or pass `*` to allow any valid `Host` header.
    #[arg(long, env = "MCP_ALLOWED_HOSTS", value_delimiter = ',')]
    pub allowed_hosts: Vec<String>,

    /// Optional bearer token protecting the Streamable HTTP `/mcp` endpoint.
    #[arg(long, env = "MCP_AUTH_TOKEN")]
    pub auth_token: Option<String>,

    /// Legacy alias for `--auth-token` (`MCP_HTTP_BEARER_TOKEN`).
    #[arg(long, env = "MCP_HTTP_BEARER_TOKEN", hide = true)]
    pub http_bearer_token: Option<String>,

    /// HTTP request timeout in seconds for upstream service calls.
    #[arg(long, env = "MCP_HTTP_TIMEOUT_SECS", default_value_t = 30)]
    pub http_timeout_secs: u64,

    /// Base URL for Calibre-Web-NextGen (optional; leave unset to disable CWNG tools).
    #[arg(long, env = "CWNG_URL")]
    pub cwng_url: Option<String>,

    /// Username for Calibre-Web-NextGen authentication.
    #[arg(long, env = "CWNG_USERNAME")]
    pub cwng_username: Option<String>,

    /// Password or app password for Calibre-Web-NextGen authentication.
    #[arg(long, env = "CWNG_PASSWORD")]
    pub cwng_password: Option<String>,

    /// Use HTTP Basic Auth instead of Session Cookie + CSRF for Calibre-Web-NextGen.
    /// Note: Basic Auth is only accepted on CWNG's allow-listed endpoints and OPDS.
    #[arg(long, env = "CWNG_BASIC_AUTH", default_value_t = false)]
    pub cwng_basic_auth: bool,

    /// Base URL for Shelfmark (optional; leave unset to disable Shelfmark tools).
    #[arg(long, env = "SHELFMARK_URL")]
    pub shelfmark_url: Option<String>,

    /// API key for Shelfmark (`Authorization: Bearer` / `X-Api-Key`).
    #[arg(long, env = "SHELFMARK_API_KEY")]
    pub shelfmark_api_key: Option<String>,

    /// Optional username for Shelfmark session authentication fallback.
    #[arg(long, env = "SHELFMARK_USERNAME")]
    pub shelfmark_username: Option<String>,

    /// Optional password for Shelfmark session authentication fallback.
    #[arg(long, env = "SHELFMARK_PASSWORD")]
    pub shelfmark_password: Option<String>,
}

impl Config {
    /// Returns the effective HTTP `Host` validation policy.
    ///
    /// - Empty / unset: [`AllowedHosts::DefaultLoopback`] (preserves `rmcp`'s loopback-only default).
    /// - Contains `*`: [`AllowedHosts::Any`] (disables `rmcp`'s `Host` allow-list).
    /// - Explicit entries (hostnames, `host:port`, IPs, IPv4/IPv6 CIDRs):
    ///   [`AllowedHosts::AllowList`] with trimmed, non-empty parsed entries plus loopback hosts
    ///   (`localhost`, `127.0.0.1`, `::1`) so local probes and `port-forward` keep working.
    ///
    /// Returns [`AllowedHostsError`] if any CIDR or host entry is malformed.
    pub fn effective_allowed_hosts(&self) -> Result<AllowedHosts, AllowedHostsError> {
        let mut entries = Vec::new();
        for raw in &self.allowed_hosts {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            if trimmed == "*" {
                return Ok(AllowedHosts::Any);
            }
            let entry = AllowedHostEntry::parse(trimmed)?;
            if !entries.contains(&entry) {
                entries.push(entry);
            }
        }

        if entries.is_empty() {
            return Ok(AllowedHosts::DefaultLoopback);
        }

        for loopback in DEFAULT_LOOPBACK_HOSTS {
            let loopback_entry = AllowedHostEntry::Authority {
                host: loopback.to_owned(),
                port: None,
            };
            if !entries.contains(&loopback_entry) {
                entries.push(loopback_entry);
            }
        }

        Ok(AllowedHosts::AllowList(entries))
    }

    /// Returns the effective HTTP bearer token (`MCP_AUTH_TOKEN` takes precedence over
    /// `MCP_HTTP_BEARER_TOKEN`), ignoring empty/whitespace-only values.
    #[must_use]
    pub fn effective_auth_token(&self) -> Option<&str> {
        non_empty(self.auth_token.as_deref())
            .or_else(|| non_empty(self.http_bearer_token.as_deref()))
    }

    /// Returns the configured CWNG base URL if present and non-empty.
    #[must_use]
    pub fn effective_cwng_url(&self) -> Option<&str> {
        non_empty(self.cwng_url.as_deref())
    }

    /// Returns the configured Shelfmark base URL if present and non-empty.
    #[must_use]
    pub fn effective_shelfmark_url(&self) -> Option<&str> {
        non_empty(self.shelfmark_url.as_deref())
    }

    /// Returns the configured upstream HTTP timeout duration.
    #[must_use]
    pub fn http_timeout(&self) -> Duration {
        Duration::from_secs(self.http_timeout_secs.max(1))
    }
}

impl fmt::Debug for Config {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Config")
            .field("transport", &self.transport)
            .field("http_bind", &self.http_bind)
            .field("allowed_hosts", &self.allowed_hosts)
            .field("auth_token", &redacted(self.effective_auth_token()))
            .field("http_timeout_secs", &self.http_timeout_secs)
            .field("cwng_url", &self.effective_cwng_url())
            .field("cwng_username", &self.cwng_username)
            .field("cwng_password", &redacted(self.cwng_password.as_deref()))
            .field("cwng_basic_auth", &self.cwng_basic_auth)
            .field("shelfmark_url", &self.effective_shelfmark_url())
            .field(
                "shelfmark_api_key",
                &redacted(self.shelfmark_api_key.as_deref()),
            )
            .field("shelfmark_username", &self.shelfmark_username)
            .field(
                "shelfmark_password",
                &redacted(self.shelfmark_password.as_deref()),
            )
            .finish()
    }
}

pub(crate) fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

fn redacted(value: Option<&str>) -> Option<&'static str> {
    non_empty(value).map(|_| "[REDACTED]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_defaults() {
        let cfg = Config::parse_from(["calibre-web-next-mcp"]);
        assert_eq!(cfg.transport, TransportMode::Stdio);
        assert_eq!(cfg.http_bind, "0.0.0.0:8080");
        assert_eq!(
            cfg.effective_allowed_hosts().unwrap(),
            AllowedHosts::DefaultLoopback
        );
        assert_eq!(cfg.http_timeout_secs, 30);
        assert!(cfg.effective_auth_token().is_none());
        assert!(cfg.effective_cwng_url().is_none());
        assert!(cfg.effective_shelfmark_url().is_none());
        assert!(!cfg.cwng_basic_auth);
    }

    #[test]
    fn parses_http_transport_and_urls() {
        let cfg = Config::parse_from([
            "calibre-web-next-mcp",
            "--transport",
            "http",
            "--http-bind",
            "127.0.0.1:9090",
            "--auth-token",
            "secret-token",
            "--cwng-url",
            "http://localhost:8083",
            "--cwng-basic-auth",
            "--shelfmark-url",
            "http://localhost:8084",
        ]);
        assert_eq!(cfg.transport, TransportMode::Http);
        assert_eq!(cfg.http_bind, "127.0.0.1:9090");
        assert_eq!(cfg.effective_auth_token(), Some("secret-token"));
        assert_eq!(cfg.effective_cwng_url(), Some("http://localhost:8083"));
        assert!(cfg.cwng_basic_auth);
        assert_eq!(cfg.effective_shelfmark_url(), Some("http://localhost:8084"));
    }

    #[test]
    fn allowed_hosts_parses_comma_separated_trims_and_preserves_loopback() {
        let cfg = Config::parse_from([
            "calibre-web-next-mcp",
            "--allowed-hosts",
            " calibre-mcp.local , , calibre-web-next-mcp.calibre.svc.cluster.local:8080 , CALIBRE-MCP.LOCAL ",
        ]);
        assert_eq!(
            cfg.effective_allowed_hosts().unwrap(),
            AllowedHosts::AllowList(vec![
                AllowedHostEntry::Authority {
                    host: "calibre-mcp.local".to_owned(),
                    port: None,
                },
                AllowedHostEntry::Authority {
                    host: "calibre-web-next-mcp.calibre.svc.cluster.local".to_owned(),
                    port: Some(8080),
                },
                AllowedHostEntry::Authority {
                    host: "localhost".to_owned(),
                    port: None,
                },
                AllowedHostEntry::Authority {
                    host: "127.0.0.1".to_owned(),
                    port: None,
                },
                AllowedHostEntry::Authority {
                    host: "::1".to_owned(),
                    port: None,
                },
            ])
        );
    }

    #[test]
    fn allowed_hosts_empty_or_whitespace_stays_default_loopback() {
        let cfg = Config::parse_from(["calibre-web-next-mcp", "--allowed-hosts", " ,  , "]);
        assert_eq!(
            cfg.effective_allowed_hosts().unwrap(),
            AllowedHosts::DefaultLoopback
        );
    }

    #[test]
    fn allowed_hosts_wildcard_disables_allowlist() {
        let cfg = Config::parse_from(["calibre-web-next-mcp", "--allowed-hosts", "*"]);
        assert_eq!(cfg.effective_allowed_hosts().unwrap(), AllowedHosts::Any);

        let cfg_mixed = Config::parse_from([
            "calibre-web-next-mcp",
            "--allowed-hosts",
            "calibre-mcp.local, * ",
        ]);
        assert_eq!(
            cfg_mixed.effective_allowed_hosts().unwrap(),
            AllowedHosts::Any
        );
    }

    #[test]
    fn allowed_hosts_deduplicates_explicit_loopback_entries() {
        let cfg = Config::parse_from([
            "calibre-web-next-mcp",
            "--allowed-hosts",
            "calibre-mcp.local, [::1], LOCALHOST",
        ]);
        assert_eq!(
            cfg.effective_allowed_hosts().unwrap(),
            AllowedHosts::AllowList(vec![
                AllowedHostEntry::Authority {
                    host: "calibre-mcp.local".to_owned(),
                    port: None,
                },
                AllowedHostEntry::Authority {
                    host: "::1".to_owned(),
                    port: None,
                },
                AllowedHostEntry::Authority {
                    host: "localhost".to_owned(),
                    port: None,
                },
                AllowedHostEntry::Authority {
                    host: "127.0.0.1".to_owned(),
                    port: None,
                },
            ])
        );
    }

    #[test]
    fn allowed_hosts_parses_multiple_ipv4_and_ipv6_cidrs_with_hostnames() {
        let cfg = Config::parse_from([
            "calibre-web-next-mcp",
            "--allowed-hosts",
            "calibre-mcp.local,192.168.1.0/24,10.42.0.0/16,10.43.0.0/16,10.44.0.0/16,fd00::/8",
        ]);
        let policy = cfg.effective_allowed_hosts().unwrap();

        assert!(policy.is_host_allowed("calibre-mcp.local"));
        assert!(policy.is_host_allowed("CALIBRE-MCP.LOCAL:80"));
        assert!(policy.is_host_allowed("192.168.1.150"));
        assert!(policy.is_host_allowed("192.168.1.150:8080"));
        assert!(policy.is_host_allowed("10.42.1.2:8080"));
        assert!(policy.is_host_allowed("10.43.15.27:8080"));
        assert!(policy.is_host_allowed("10.44.3.47:8080"));
        assert!(policy.is_host_allowed("[fd12::1]:8080"));
        assert!(policy.is_host_allowed("[fdff::42]"));
        assert!(policy.is_host_allowed("localhost:8080"));
        assert!(policy.is_host_allowed("[::1]:8080"));

        assert!(!policy.is_host_allowed("192.168.2.10"));
        assert!(!policy.is_host_allowed("10.45.0.1"));
        assert!(!policy.is_host_allowed("[fe80::1]:8080"));
        assert!(!policy.is_host_allowed("evil.example"));
        assert!(!policy.is_host_allowed(""));
        assert!(!policy.is_host_allowed("bad host"));
    }

    #[test]
    fn cidr_zero_prefix_matches_entire_address_family_without_overflow() {
        let v4_all = IpNetwork::parse("0.0.0.0/0").unwrap();
        assert!(v4_all.contains(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1))));
        assert!(v4_all.contains(IpAddr::V4(Ipv4Addr::new(255, 255, 255, 255))));
        assert!(!v4_all.contains(IpAddr::V6(Ipv6Addr::LOCALHOST)));

        let v6_all = IpNetwork::parse("::/0").unwrap();
        assert!(v6_all.contains(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(v6_all.contains(IpAddr::V6("fe80::1".parse().unwrap())));
        assert!(!v6_all.contains(IpAddr::V4(Ipv4Addr::LOCALHOST)));

        let v4_host = IpNetwork::parse("192.168.1.50/32").unwrap();
        assert!(v4_host.contains(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50))));
        assert!(!v4_host.contains(IpAddr::V4(Ipv4Addr::new(192, 168, 1, 51))));

        let v6_host = IpNetwork::parse("fd00::1/128").unwrap();
        assert!(v6_host.contains(IpAddr::V6("fd00::1".parse().unwrap())));
        assert!(!v6_host.contains(IpAddr::V6("fd00::2".parse().unwrap())));
    }

    #[test]
    fn invalid_cidr_and_host_entries_return_clear_errors() {
        for bad in [
            "192.168.1.0/33",
            "not-an-ip/24",
            "10.0.0.0/",
            "10.0.0.0/abc",
            "10.0.0.0/8/16",
            "fd00::/129",
            "foo/24",
        ] {
            let cfg = Config::parse_from(["calibre-web-next-mcp", "--allowed-hosts", bad]);
            let err = cfg
                .effective_allowed_hosts()
                .expect_err(&format!("expected error for `{bad}`"));
            assert!(
                matches!(err, AllowedHostsError::InvalidCidr { .. }),
                "expected InvalidCidr for `{bad}`, got {err:?}"
            );
        }

        let bad_host_cfg =
            Config::parse_from(["calibre-web-next-mcp", "--allowed-hosts", "example.com:abc"]);
        let err = bad_host_cfg
            .effective_allowed_hosts()
            .expect_err("expected error for invalid port");
        assert!(matches!(err, AllowedHostsError::InvalidHost { .. }));
    }

    #[test]
    fn debug_redacts_secrets_and_includes_allowed_hosts() {
        let cfg = Config::parse_from([
            "calibre-web-next-mcp",
            "--allowed-hosts",
            "calibre-mcp.local",
            "--auth-token",
            "top-secret-mcp",
            "--cwng-password",
            "cwng-pass",
            "--shelfmark-api-key",
            "sm-key",
            "--shelfmark-password",
            "sm-pass",
        ]);
        let dbg = format!("{cfg:?}");
        assert!(!dbg.contains("top-secret-mcp"));
        assert!(!dbg.contains("cwng-pass"));
        assert!(!dbg.contains("sm-key"));
        assert!(!dbg.contains("sm-pass"));
        assert!(dbg.contains("[REDACTED]"));
        assert!(dbg.contains("calibre-mcp.local"));
    }

    #[test]
    fn legacy_bearer_token_flag_works() {
        let cfg = Config::parse_from(["calibre-web-next-mcp", "--http-bearer-token", "legacy-tok"]);
        assert_eq!(cfg.effective_auth_token(), Some("legacy-tok"));
    }
}
