//! Native async HTTP client with optional explicit upstream proxy support.

use std::time::Duration;

const HTTP_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const HTTP_REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
    pub headers: Vec<(String, String)>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// Build a reusable `reqwest::Client` that preserves manual redirect detection
/// (for Cloudflare Access redirects) and applies an optional explicit
/// `UPSTREAM_PROXY_URL` via `reqwest::Proxy::all(...)` in addition to standard
/// `HTTP_PROXY`/`HTTPS_PROXY`/`ALL_PROXY`/`NO_PROXY` environment variables.
pub fn build_http_client(upstream_proxy_url: Option<&str>) -> Result<reqwest::Client, String> {
    let builder = reqwest::Client::builder()
        .connect_timeout(HTTP_CONNECT_TIMEOUT)
        .timeout(HTTP_REQUEST_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none());
    let builder = if upstream_proxy_url.is_some_and(crate::proxy::is_direct_proxy) {
        builder.no_proxy()
    } else {
        let mut builder = crate::proxy::apply_proxy(builder)
            .map_err(|e| format!("Proxy configuration error: {e}"))?;

        if let Some(proxy_url) = upstream_proxy_url.map(str::trim).filter(|s| !s.is_empty()) {
            let proxy = reqwest::Proxy::all(proxy_url).map_err(|e| {
                format!(
                    "Invalid upstream proxy URL \"{}\": {e}",
                    crate::proxy::redact_proxy_url(proxy_url)
                )
            })?;
            builder = builder.proxy(proxy);
        }
        builder
    };

    builder
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

pub async fn http_request_with_client(
    client: &reqwest::Client,
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Result<HttpResponse, String> {
    let method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|e| format!("Invalid HTTP method: {e}"))?;
    let mut req = client.request(method, url);
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    if let Some(b) = body {
        req = req.body(b.to_string());
    }
    let res = req
        .send()
        .await
        .map_err(|e| format!("Request failed: {e}"))?;
    let status = res.status().as_u16();
    let resp_headers = res
        .headers()
        .iter()
        .filter_map(|(k, v)| {
            v.to_str()
                .ok()
                .map(|s| (k.as_str().to_string(), s.to_string()))
        })
        .collect();
    let resp_body = res
        .text()
        .await
        .map_err(|e| format!("Failed reading response body: {e}"))?;
    Ok(HttpResponse {
        status,
        body: resp_body,
        headers: resp_headers,
    })
}

pub async fn http_request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
    upstream_proxy_url: Option<&str>,
) -> Result<HttpResponse, String> {
    let client = build_http_client(upstream_proxy_url)?;
    http_request_with_client(&client, method, url, headers, body).await
}
