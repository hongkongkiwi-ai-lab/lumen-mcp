use crate::config::{Config, DEFAULT_LUMEN_URL};
use crate::mcp::handle_jsonrpc;
use serde_json::json;
use worker::*;

fn read_secret_or_var(env: &Env, name: &str) -> Option<String> {
    env.secret(name)
        .ok()
        .map(|s| s.to_string())
        .or_else(|| env.var(name).ok().map(|v| v.to_string()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn load_config(env: &Env) -> Config {
    Config {
        lumen_url: read_secret_or_var(env, "LUMEN_URL")
            .unwrap_or_else(|| DEFAULT_LUMEN_URL.to_string()),
        recovery_key: read_secret_or_var(env, "LUMEN_RECOVERY_KEY"),
        passphrase: read_secret_or_var(env, "LUMEN_PASSPHRASE"),
        mcp_api_key: read_secret_or_var(env, "MCP_API_KEY"),
        cf_access_client_id: read_secret_or_var(env, "CF_ACCESS_CLIENT_ID"),
        cf_access_client_secret: read_secret_or_var(env, "CF_ACCESS_CLIENT_SECRET"),
        cf_access_jwt: read_secret_or_var(env, "CF_ACCESS_JWT"),
        cf_authorization: read_secret_or_var(env, "CF_AUTHORIZATION"),
    }
}

fn with_cors(mut resp: Response) -> Result<Response> {
    let h = resp.headers_mut();
    h.set("Access-Control-Allow-Origin", "*")?;
    h.set("Access-Control-Allow-Methods", "GET, POST, OPTIONS")?;
    h.set(
        "Access-Control-Allow-Headers",
        "Content-Type, Authorization, MCP-Session-Id, MCP-Protocol-Version",
    )?;
    Ok(resp)
}

#[event(fetch)]
pub async fn fetch(mut req: Request, env: Env, _ctx: Context) -> Result<Response> {
    console_error_panic_hook::set_once();

    let url = req.url()?;
    let path = url.path();
    let method = req.method();
    let config = load_config(&env);

    if method == Method::Options {
        return with_cors(Response::empty()?.with_status(204));
    }

    if path == "/" || path == "/health" {
        let body = json!({
            "name": "lumen-mcp",
            "status": "ok",
            "endpoint": "/mcp",
            "lumen_url": config.normalized_url(),
            "secret_configured": config.has_secret(),
            "secret_mode": config.secret_summary(),
            "auth_required": config.mcp_api_key.is_some(),
        });
        return with_cors(Response::from_json(&body)?);
    }

    if path != "/mcp" {
        return with_cors(
            Response::from_json(&json!({ "error": "Not found. Use POST /mcp." }))?.with_status(404),
        );
    }

    if method != Method::Post {
        return with_cors(
            Response::from_json(&json!({ "error": "Method not allowed. Use POST /mcp." }))?
                .with_status(405),
        );
    }

    let auth_header = req.headers().get("authorization")?;
    if !config.is_authorized(auth_header.as_deref()) {
        return with_cors(
            Response::from_json(&json!({ "error": "Unauthorized" }))?.with_status(401),
        );
    }

    let raw = req.text().await?;
    match handle_jsonrpc(&config, &raw).await {
        Some(out) => {
            let mut resp = Response::ok(out)?;
            resp.headers_mut()
                .set("Content-Type", "application/json; charset=utf-8")?;
            with_cors(resp)
        }
        None => with_cors(Response::empty()?.with_status(202)),
    }
}
