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

#[cfg(not(target_arch = "wasm32"))]
pub async fn http_request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Result<HttpResponse, String> {
    let builder = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none());
    let client = crate::proxy::apply_proxy(builder)
        .map_err(|e| format!("Proxy configuration error: {e}"))?
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;

    let method = reqwest::Method::from_bytes(method.as_bytes())
        .map_err(|e| format!("Invalid HTTP method: {e}"))?;
    let mut req = client.request(method, url);
    for (k, v) in headers {
        req = req.header(k.as_str(), v.as_str());
    }
    if let Some(b) = body {
        req = req.body(b.to_string());
    }

    let res = req.send().await.map_err(|e| format!("Request failed: {e}"))?;
    let status = res.status().as_u16();
    let resp_headers = res
        .headers()
        .iter()
        .filter_map(|(k, v)| v.to_str().ok().map(|s| (k.as_str().to_string(), s.to_string())))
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

#[cfg(target_arch = "wasm32")]
pub async fn http_request(
    method: &str,
    url: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Result<HttpResponse, String> {
    use worker::{Fetch, Headers, Method, Request, RequestInit, RequestRedirect};

    let m = match method {
        "GET" => Method::Get,
        "POST" => Method::Post,
        "PATCH" => Method::Patch,
        "PUT" => Method::Put,
        "DELETE" => Method::Delete,
        other => return Err(format!("Unsupported HTTP method: {other}")),
    };

    let hdrs = Headers::new();
    for (k, v) in headers {
        hdrs.set(k, v).map_err(|e| format!("Invalid header {k}: {e}"))?;
    }

    let mut init = RequestInit::new();
    init.with_method(m)
        .with_headers(hdrs)
        .with_redirect(RequestRedirect::Manual);
    if let Some(b) = body {
        init.with_body(Some(worker::wasm_bindgen::JsValue::from_str(b)));
    }

    let req = Request::new_with_init(url, &init).map_err(|e| format!("Request init failed: {e}"))?;
    let mut res = Fetch::Request(req)
        .send()
        .await
        .map_err(|e| format!("Fetch failed: {e}"))?;

    let status = res.status_code();
    let resp_headers = res
        .headers()
        .entries()
        .collect::<Vec<(String, String)>>();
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
