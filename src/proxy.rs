//! Unified outbound proxy configuration for CLI, stdio MCP, HTTP MCP, and Docker/Apple Container.
//!
//! Precedence:
//! 1. Explicit CLI flags (`--proxy`, `--no-proxy`) override all proxy env vars.
//!    When both a CLI flag and any proxy env var are set, a warning is printed
//!    to `stderr` (never `stdout`, preserving MCP stdio JSON-RPC framing) with
//!    credentials redacted.
//! 2. `MCP_PROXY` (single proxy URL for all schemes)
//! 3. Standard proxy env vars: `HTTP_PROXY` / `http_proxy`,
//!    `HTTPS_PROXY` / `https_proxy`, `ALL_PROXY` / `all_proxy`,
//!    `SOCKS_PROXY` / `socks_proxy` / `SOCKS5_PROXY` / `socks5_proxy`, `NO_PROXY` / `no_proxy`
//! 4. `MCP_PROXY_INSECURE=1|true|yes` (optional TLS verification disable for MITM proxies)
//!
//! Supported proxy URL schemes: `http://`, `https://`, `socks5://`, `socks5h://`,
//! `socks4://`, `socks4a://` (with optional `user:pass@host:port` credentials).
//! Credentials are always redacted before logging or returning errors.

use std::sync::OnceLock;

const PROXY_ENV_VARS: &[&str] = &[
    "MCP_PROXY",
    "UPSTREAM_PROXY_URL",
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
    "SOCKS_PROXY",
    "socks_proxy",
    "SOCKS5_PROXY",
    "socks5_proxy",
];

const NO_PROXY_ENV_VARS: &[&str] = &["NO_PROXY", "no_proxy"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CliProxyOverrides {
    pub proxy: Option<String>,
    pub no_proxy: Option<String>,
}

static CLI_OVERRIDES: OnceLock<CliProxyOverrides> = OnceLock::new();

/// Register process-wide CLI proxy overrides (`--proxy` / `--no-proxy`).
///
/// If both a CLI flag and corresponding environment variable(s) are set,
/// prints a warning to `stderr` listing the overridden env var names and
/// the credential-redacted CLI proxy URL.
pub fn set_cli_overrides(proxy: Option<String>, no_proxy: Option<String>) {
    if let Some(warning) = detect_override_warning(proxy.as_deref(), no_proxy.as_deref(), |key| {
        std::env::var(key).ok()
    }) {
        eprintln!("{warning}");
    }
    let _ = CLI_OVERRIDES.set(CliProxyOverrides { proxy, no_proxy });
}

fn cli_overrides() -> CliProxyOverrides {
    CLI_OVERRIDES.get().cloned().unwrap_or_default()
}

fn normalize_opt(val: Option<String>) -> Option<String> {
    val.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn env_first<F>(keys: &[&str], lookup: &F) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    for key in keys {
        if let Some(val) = normalize_opt(lookup(key)) {
            return Some(val);
        }
    }
    None
}

/// Returns a human-readable warning message if CLI flags override one or more
/// set proxy environment variables.
pub fn detect_override_warning<F>(
    cli_proxy: Option<&str>,
    cli_no_proxy: Option<&str>,
    lookup: F,
) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    let mut warnings = Vec::new();

    if let Some(proxy_url) = cli_proxy.map(str::trim).filter(|s| !s.is_empty()) {
        let active_env: Vec<&str> = PROXY_ENV_VARS
            .iter()
            .copied()
            .filter(|k| normalize_opt(lookup(k)).is_some())
            .collect();
        if !active_env.is_empty() {
            warnings.push(format!(
                "Warning: --proxy ({}) overrides proxy environment variable(s): {}",
                redact_proxy_url(proxy_url),
                active_env.join(", ")
            ));
        }
    }

    if let Some(no_proxy_val) = cli_no_proxy.map(str::trim).filter(|s| !s.is_empty()) {
        let active_no_proxy: Vec<&str> = NO_PROXY_ENV_VARS
            .iter()
            .copied()
            .filter(|k| normalize_opt(lookup(k)).is_some())
            .collect();
        if !active_no_proxy.is_empty() {
            warnings.push(format!(
                "Warning: --no-proxy ({no_proxy_val}) overrides environment variable(s): {}",
                active_no_proxy.join(", ")
            ));
        }
    }

    if warnings.is_empty() {
        None
    } else {
        Some(warnings.join("\n"))
    }
}

/// Returns `true` if `val` is a sentinel requesting a direct connection
/// (`"direct"` or `"none"`, case-insensitive), bypassing all proxy env vars.
pub fn is_direct_proxy(val: &str) -> bool {
    matches!(val.trim().to_ascii_lowercase().as_str(), "direct" | "none")
}

/// Redact `user:pass@` credentials from a proxy URL before logging or returning errors.
pub fn redact_proxy_url(raw: &str) -> String {
    let trimmed = raw.trim();
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return trimmed.to_string();
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(authority_end);
    if let Some((_, host_port)) = authority.rsplit_once('@') {
        format!("{scheme}://***@{host_port}{tail}")
    } else {
        trimmed.to_string()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProxyConfig {
    /// Explicit single proxy (`--proxy` or `MCP_PROXY`) that overrides all schemes.
    pub explicit_all: Option<String>,
    pub http_proxy: Option<String>,
    pub https_proxy: Option<String>,
    pub all_proxy: Option<String>,
    pub socks_proxy: Option<String>,
    pub no_proxy: Option<String>,
    pub insecure_tls: bool,
}

impl ProxyConfig {
    /// Load configuration from process CLI overrides + environment variables.
    pub fn from_env() -> Self {
        let overrides = cli_overrides();
        Self::from_sources(overrides.proxy, overrides.no_proxy, |key| {
            std::env::var(key).ok()
        })
    }

    /// Deterministic constructor for unit tests and custom env lookups.
    pub fn from_sources<F>(
        cli_proxy: Option<String>,
        cli_no_proxy: Option<String>,
        lookup: F,
    ) -> Self
    where
        F: Fn(&str) -> Option<String>,
    {
        let cli_proxy = normalize_opt(cli_proxy);
        let cli_no_proxy = normalize_opt(cli_no_proxy);

        let no_proxy = cli_no_proxy.or_else(|| env_first(NO_PROXY_ENV_VARS, &lookup));
        let insecure_tls = env_first(&["MCP_PROXY_INSECURE"], &lookup)
            .map(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);

        if let Some(explicit) = cli_proxy {
            return Self {
                explicit_all: if is_direct_proxy(&explicit) {
                    None
                } else {
                    Some(explicit)
                },
                http_proxy: None,
                https_proxy: None,
                all_proxy: None,
                socks_proxy: None,
                no_proxy,
                insecure_tls,
            };
        }

        if let Some(mcp_proxy) = env_first(&["MCP_PROXY", "UPSTREAM_PROXY_URL"], &lookup) {
            return Self {
                explicit_all: if is_direct_proxy(&mcp_proxy) {
                    None
                } else {
                    Some(mcp_proxy)
                },
                http_proxy: None,
                https_proxy: None,
                all_proxy: None,
                socks_proxy: None,
                no_proxy,
                insecure_tls,
            };
        }

        Self {
            explicit_all: None,
            http_proxy: env_first(&["HTTP_PROXY", "http_proxy"], &lookup),
            https_proxy: env_first(&["HTTPS_PROXY", "https_proxy"], &lookup),
            all_proxy: env_first(&["ALL_PROXY", "all_proxy"], &lookup),
            socks_proxy: env_first(
                &["SOCKS_PROXY", "socks_proxy", "SOCKS5_PROXY", "socks5_proxy"],
                &lookup,
            ),
            no_proxy,
            insecure_tls,
        }
    }

    /// Apply this proxy configuration to a `reqwest::ClientBuilder`.
    pub fn apply(
        &self,
        mut builder: reqwest::ClientBuilder,
    ) -> Result<reqwest::ClientBuilder, String> {
        // Always disable reqwest's implicit env reader so our precedence
        // (CLI > MCP_PROXY > HTTP/HTTPS/ALL/SOCKS_PROXY + NO_PROXY) is exact.
        builder = builder.no_proxy();

        let no_proxy = self
            .no_proxy
            .as_deref()
            .and_then(reqwest::NoProxy::from_string);

        if let Some(url) = self.explicit_all.as_deref().filter(|u| !is_direct_proxy(u)) {
            let mut proxy = reqwest::Proxy::all(url)
                .map_err(|e| format!("Invalid proxy {}: {e}", redact_proxy_url(url)))?;
            if let Some(np) = no_proxy.clone() {
                proxy = proxy.no_proxy(Some(np));
            }
            builder = builder.proxy(proxy);
        } else if self.explicit_all.is_none() {
            if let Some(url) = &self.https_proxy {
                let mut proxy = reqwest::Proxy::https(url)
                    .map_err(|e| format!("Invalid HTTPS_PROXY {}: {e}", redact_proxy_url(url)))?;
                if let Some(np) = no_proxy.clone() {
                    proxy = proxy.no_proxy(Some(np));
                }
                builder = builder.proxy(proxy);
            }
            if let Some(url) = &self.http_proxy {
                let mut proxy = reqwest::Proxy::http(url)
                    .map_err(|e| format!("Invalid HTTP_PROXY {}: {e}", redact_proxy_url(url)))?;
                if let Some(np) = no_proxy.clone() {
                    proxy = proxy.no_proxy(Some(np));
                }
                builder = builder.proxy(proxy);
            }
            if let Some(url) = self.all_proxy.as_ref().or(self.socks_proxy.as_ref()) {
                let mut proxy = reqwest::Proxy::all(url).map_err(|e| {
                    format!("Invalid ALL/SOCKS_PROXY {}: {e}", redact_proxy_url(url))
                })?;
                if let Some(np) = no_proxy.clone() {
                    proxy = proxy.no_proxy(Some(np));
                }
                builder = builder.proxy(proxy);
            }
        }

        if self.insecure_tls {
            eprintln!(
                "lumen-mcp WARNING: MCP_PROXY_INSECURE is enabled — TLS certificate verification is disabled."
            );
            builder = builder.danger_accept_invalid_certs(true);
        }

        Ok(builder)
    }
}

/// Apply the active process proxy configuration (CLI overrides + env vars) to
/// a `reqwest::ClientBuilder`.
pub fn apply_proxy(builder: reqwest::ClientBuilder) -> Result<reqwest::ClientBuilder, String> {
    ProxyConfig::from_env().apply(builder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn env_map(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn redacts_credentials_in_proxy_urls() {
        assert_eq!(
            redact_proxy_url("http://alice:s3cr3t@proxy.example:8080"),
            "http://***@proxy.example:8080"
        );
        assert_eq!(
            redact_proxy_url("socks5h://user:p@ss@127.0.0.1:1080"),
            "socks5h://***@127.0.0.1:1080"
        );
        assert_eq!(
            redact_proxy_url("http://127.0.0.1:8080"),
            "http://127.0.0.1:8080"
        );
    }

    #[test]
    fn cli_proxy_overrides_all_env_vars_and_emits_redacted_warning() {
        let env = env_map(&[
            ("HTTPS_PROXY", "http://env-user:env-pass@env-proxy:8080"),
            ("SOCKS_PROXY", "socks5h://127.0.0.1:1080"),
            ("NO_PROXY", "example.com"),
        ]);

        let cfg = ProxyConfig::from_sources(
            Some("socks5h://cli-user:cli-pass@127.0.0.1:9050".into()),
            Some("127.0.0.1,localhost".into()),
            |k| env.get(k).cloned(),
        );
        assert_eq!(
            cfg.explicit_all.as_deref(),
            Some("socks5h://cli-user:cli-pass@127.0.0.1:9050")
        );
        assert!(cfg.http_proxy.is_none());
        assert!(cfg.https_proxy.is_none());
        assert!(cfg.socks_proxy.is_none());
        assert_eq!(cfg.no_proxy.as_deref(), Some("127.0.0.1,localhost"));

        let warning = detect_override_warning(
            Some("socks5h://cli-user:cli-pass@127.0.0.1:9050"),
            Some("127.0.0.1,localhost"),
            |k| env.get(k).cloned(),
        )
        .expect("expected override warning");
        assert!(warning.contains("HTTPS_PROXY"));
        assert!(warning.contains("SOCKS_PROXY"));
        assert!(warning.contains("NO_PROXY"));
        assert!(warning.contains("socks5h://***@127.0.0.1:9050"));
        assert!(!warning.contains("cli-pass"));
        assert!(!warning.contains("env-pass"));
    }

    #[test]
    fn no_warning_when_only_cli_or_only_env_is_set() {
        let empty = env_map(&[]);
        assert!(
            detect_override_warning(Some("http://127.0.0.1:8080"), None, |k| empty
                .get(k)
                .cloned(),)
            .is_none()
        );

        let env = env_map(&[("HTTPS_PROXY", "http://127.0.0.1:8080")]);
        assert!(detect_override_warning(None, None, |k| env.get(k).cloned()).is_none());
    }

    #[test]
    fn reads_socks_proxy_and_case_insensitive_env_vars() {
        let env = env_map(&[
            ("http_proxy", "http://127.0.0.1:8081"),
            ("socks_proxy", "socks5h://127.0.0.1:1080"),
            ("no_proxy", "localhost,.internal"),
        ]);
        let cfg = ProxyConfig::from_sources(None, None, |k| env.get(k).cloned());
        assert_eq!(cfg.http_proxy.as_deref(), Some("http://127.0.0.1:8081"));
        assert_eq!(cfg.socks_proxy.as_deref(), Some("socks5h://127.0.0.1:1080"));
        assert_eq!(cfg.no_proxy.as_deref(), Some("localhost,.internal"));
        assert!(cfg.apply(reqwest::Client::builder()).is_ok());
    }

    #[test]
    fn reads_socks5_proxy_env_vars_and_warns_on_override() {
        let env = env_map(&[("SOCKS5_PROXY", "socks5h://127.0.0.1:1080")]);
        let cfg = ProxyConfig::from_sources(None, None, |k| env.get(k).cloned());
        assert_eq!(cfg.socks_proxy.as_deref(), Some("socks5h://127.0.0.1:1080"));
        assert!(cfg.apply(reqwest::Client::builder()).is_ok());

        let env_lower = env_map(&[("socks5_proxy", "socks5://127.0.0.1:1081")]);
        let cfg_lower = ProxyConfig::from_sources(None, None, |k| env_lower.get(k).cloned());
        assert_eq!(
            cfg_lower.socks_proxy.as_deref(),
            Some("socks5://127.0.0.1:1081")
        );

        let warning =
            detect_override_warning(Some("http://override:8080"), None, |k| env.get(k).cloned())
                .expect("expected override warning for SOCKS5_PROXY");
        assert!(warning.contains("SOCKS5_PROXY"));
    }

    #[tokio::test]
    async fn routes_http_request_through_configured_proxy() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = sock.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let resp = "HTTP/1.1 200 OK\r\nContent-Length: 7\r\nConnection: close\r\n\r\nproxied";
            sock.write_all(resp.as_bytes()).await.unwrap();
            req
        });

        let cfg = ProxyConfig {
            explicit_all: Some(format!("http://{addr}")),
            ..Default::default()
        };
        let client = cfg
            .apply(reqwest::Client::builder())
            .unwrap()
            .build()
            .unwrap();
        let body = client
            .get("http://example.test/hello")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();

        let captured = server.await.unwrap();
        assert_eq!(body, "proxied");
        assert!(
            captured.starts_with("GET http://example.test/hello HTTP/1.1"),
            "expected proxy request line, got: {captured}"
        );
    }

    #[test]
    fn is_direct_proxy_matches_direct_and_none_case_insensitively() {
        for val in ["direct", "DIRECT", " Direct ", "none", "NONE", " None "] {
            assert!(is_direct_proxy(val), "expected direct for {val:?}");
        }
        for val in [
            "",
            "   ",
            "http://127.0.0.1:8080",
            "socks5://127.0.0.1:1080",
        ] {
            assert!(!is_direct_proxy(val), "expected non-direct for {val:?}");
        }
    }

    #[test]
    fn cli_direct_and_none_bypass_all_env_proxies() {
        let env = env_map(&[
            ("HTTP_PROXY", "http://127.0.0.1:8080"),
            ("HTTPS_PROXY", "http://127.0.0.1:8081"),
            ("ALL_PROXY", "http://127.0.0.1:8082"),
            ("SOCKS_PROXY", "socks5://127.0.0.1:1080"),
        ]);

        for sentinel in ["direct", "DIRECT", "none", "None"] {
            let cfg =
                ProxyConfig::from_sources(Some(sentinel.into()), None, |k| env.get(k).cloned());
            assert!(cfg.explicit_all.is_none());
            assert!(cfg.http_proxy.is_none());
            assert!(cfg.https_proxy.is_none());
            assert!(cfg.all_proxy.is_none());
            assert!(cfg.socks_proxy.is_none());
            assert!(
                cfg.apply(reqwest::Client::builder()).is_ok(),
                "expected apply to succeed for CLI --proxy {sentinel}"
            );
        }
    }

    #[test]
    fn mcp_proxy_direct_and_none_bypass_all_env_proxies() {
        for sentinel in ["direct", "DIRECT", "none", "None"] {
            let env = env_map(&[
                ("MCP_PROXY", sentinel),
                ("HTTP_PROXY", "http://127.0.0.1:8080"),
                ("HTTPS_PROXY", "http://127.0.0.1:8081"),
                ("ALL_PROXY", "http://127.0.0.1:8082"),
                ("SOCKS_PROXY", "socks5://127.0.0.1:1080"),
            ]);
            let cfg = ProxyConfig::from_sources(None, None, |k| env.get(k).cloned());
            assert!(cfg.explicit_all.is_none());
            assert!(cfg.http_proxy.is_none());
            assert!(cfg.https_proxy.is_none());
            assert!(cfg.all_proxy.is_none());
            assert!(cfg.socks_proxy.is_none());
            assert!(
                cfg.apply(reqwest::Client::builder()).is_ok(),
                "expected apply to succeed for MCP_PROXY={sentinel}"
            );
        }
    }
}
