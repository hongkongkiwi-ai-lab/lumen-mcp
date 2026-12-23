/// Hardcoded deployed Lumen server URL.
pub const DEFAULT_LUMEN_URL: &str = "https://lumen.coachmax.workers.dev";

#[derive(Clone, Debug)]
pub struct Config {
    pub lumen_url: String,
    pub recovery_key: Option<String>,
    pub passphrase: Option<String>,
    pub mcp_api_key: Option<String>,
    pub cf_access_client_id: Option<String>,
    pub cf_access_client_secret: Option<String>,
    pub cf_access_jwt: Option<String>,
    pub cf_authorization: Option<String>,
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
            h.push((
                "Cookie".to_string(),
                format!("CF_Authorization={cookie}"),
            ));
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

    pub fn is_authorized(&self, auth_header: Option<&str>) -> bool {
        let Some(expected) = non_empty(&self.mcp_api_key) else {
            return true;
        };
        let Some(hdr) = auth_header else {
            return false;
        };
        let presented = hdr
            .strip_prefix("Bearer ")
            .or_else(|| hdr.strip_prefix("bearer "))
            .map(str::trim)
            .unwrap_or("");
        constant_time_eq(expected.as_bytes(), presented.as_bytes())
    }
}

pub fn non_empty(opt: &Option<String>) -> Option<&str> {
    opt.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}
