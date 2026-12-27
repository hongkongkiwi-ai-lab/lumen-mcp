//! Configuration and backend selection for the unified Lumen MCP server.

use clap::ValueEnum;
use std::str::FromStr;

/// Hardcoded default deployed Lumen E2EE server URL.
pub const DEFAULT_LUMEN_URL: &str = "https://lumen.coachmax.workers.dev";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, ValueEnum)]
pub enum BackendChoice {
    #[default]
    Auto,
    E2ee,
    #[value(alias = "github")]
    Uselumen,
}

impl FromStr for BackendChoice {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" => Ok(Self::Auto),
            "e2ee" => Ok(Self::E2ee),
            "uselumen" | "github" => Ok(Self::Uselumen),
            other => Err(format!(
                "Invalid backend \"{other}\". Expected one of: auto, e2ee, uselumen (alias: github)."
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedBackend {
    E2ee,
    Uselumen,
}

/// Resolve the active backend from explicit choice and available credentials.
pub fn resolve_backend(
    choice: BackendChoice,
    has_e2ee_creds: bool,
    has_github_creds: bool,
) -> Result<ResolvedBackend, String> {
    match choice {
        BackendChoice::E2ee => Ok(ResolvedBackend::E2ee),
        BackendChoice::Uselumen => Ok(ResolvedBackend::Uselumen),
        BackendChoice::Auto => match (has_e2ee_creds, has_github_creds) {
            (false, true) => Ok(ResolvedBackend::Uselumen),
            (true, false) => Ok(ResolvedBackend::E2ee),
            (true, true) => Err(
                "Ambiguous backend configuration: both E2EE credentials (LUMEN_RECOVERY_KEY/LUMEN_PASSPHRASE) and GitHub vault credentials (GITHUB_TOKEN/GITHUB_REPO) are set. Specify --backend e2ee or --backend uselumen (or set LUMEN_BACKEND)."
                    .to_string(),
            ),
            (false, false) => Ok(ResolvedBackend::E2ee),
        },
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub lumen_url: String,
    pub recovery_key: Option<String>,
    pub passphrase: Option<String>,
    pub cf_access_client_id: Option<String>,
    pub cf_access_client_secret: Option<String>,
    pub cf_access_jwt: Option<String>,
    pub cf_authorization: Option<String>,
    pub upstream_proxy_url: Option<String>,
}

impl Config {
    pub fn normalized_url(&self) -> String {
        self.lumen_url.trim().trim_end_matches('/').to_string()
    }

    pub fn auth_headers(&self) -> Vec<(String, String)> {
        let mut h = Vec::new();
        if let (Some(id), Some(secret)) = (
            non_empty(&self.cf_access_client_id),
            non_empty(&self.cf_access_client_secret),
        ) {
            h.push(("CF-Access-Client-Id".to_string(), id.to_string()));
            h.push(("CF-Access-Client-Secret".to_string(), secret.to_string()));
        }
        if let Some(jwt) = non_empty(&self.cf_access_jwt) {
            h.push(("cf-access-jwt-assertion".to_string(), jwt.to_string()));
        }
        if let Some(cookie) = non_empty(&self.cf_authorization) {
            h.push(("Cookie".to_string(), format!("CF_Authorization={cookie}")));
        }
        h
    }

    pub fn secret_summary(&self) -> &'static str {
        if non_empty(&self.recovery_key).is_some() {
            "recovery_key"
        } else if non_empty(&self.passphrase).is_some() {
            "passphrase"
        } else {
            "none"
        }
    }

    pub fn has_secret(&self) -> bool {
        non_empty(&self.recovery_key).is_some() || non_empty(&self.passphrase).is_some()
    }

    pub fn has_cf_auth_secrets(&self) -> bool {
        non_empty(&self.cf_access_client_secret).is_some()
            || non_empty(&self.cf_authorization).is_some()
            || non_empty(&self.cf_access_jwt).is_some()
    }

    /// Enforce HTTPS on `lumen_url` whenever Cloudflare Access credentials are
    /// configured, except for loopback hosts (`localhost`, `127.0.0.1`, `::1`).
    pub fn validate_transport_security(&self) -> Result<(), String> {
        if !self.has_cf_auth_secrets() {
            return Ok(());
        }
        let url_str = self.normalized_url();
        let parsed = reqwest::Url::parse(&url_str)
            .map_err(|e| format!("Invalid LUMEN_URL \"{url_str}\": {e}"))?;
        match parsed.scheme() {
            "https" => Ok(()),
            "http" => {
                let is_loopback = parsed.host_str().is_some_and(|host| {
                    let bare = host.trim_start_matches('[').trim_end_matches(']');
                    bare.eq_ignore_ascii_case("localhost")
                        || bare
                            .parse::<std::net::IpAddr>()
                            .is_ok_and(|ip| ip.is_loopback())
                });
                if is_loopback {
                    Ok(())
                } else {
                    Err(format!(
                        "Refusing to send Cloudflare Access credentials over plaintext HTTP to \"{url_str}\"; use https:// (plaintext http:// is only allowed for loopback hosts localhost, 127.0.0.1, or ::1)."
                    ))
                }
            }
            other => Err(format!(
                "Unsupported LUMEN_URL scheme \"{other}\" when Cloudflare Access credentials are configured; use https://."
            )),
        }
    }
}

pub fn non_empty(opt: &Option<String>) -> Option<&str> {
    opt.as_deref().map(str::trim).filter(|s| !s.is_empty())
}
