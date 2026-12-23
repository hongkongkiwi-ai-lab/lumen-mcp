#[cfg(not(target_arch = "wasm32"))]
mod cli {
    use axum::{
        body::Bytes,
        extract::State,
        http::{header, HeaderMap, Method, StatusCode},
        response::{IntoResponse, Response},
        routing::{get, options, post},
        Json, Router,
    };
    use clap::{Parser, Subcommand};
    use lumen_mcp::{handle_jsonrpc, Config, DEFAULT_LUMEN_URL};
    use serde_json::json;
    use std::sync::Arc;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    #[derive(Parser, Debug)]
    #[command(
        name = "lumen-mcp",
        version,
        about = "Lumen E2EE Notes MCP server (stdio + Streamable HTTP)"
    )]
    struct Cli {
        #[arg(long, env = "LUMEN_URL", default_value = DEFAULT_LUMEN_URL)]
        lumen_url: String,

        #[arg(long, env = "LUMEN_RECOVERY_KEY")]
        recovery_key: Option<String>,

        #[arg(long, env = "LUMEN_PASSPHRASE")]
        passphrase: Option<String>,

        #[arg(long, env = "MCP_API_KEY")]
        mcp_api_key: Option<String>,

        #[arg(long, env = "CF_ACCESS_CLIENT_ID")]
        cf_access_client_id: Option<String>,

        #[arg(long, env = "CF_ACCESS_CLIENT_SECRET")]
        cf_access_client_secret: Option<String>,

        #[arg(long, env = "CF_ACCESS_JWT")]
        cf_access_jwt: Option<String>,

        #[arg(long, env = "CF_AUTHORIZATION")]
        cf_authorization: Option<String>,

        #[command(subcommand)]
        command: Option<Commands>,
    }

    #[derive(Subcommand, Debug)]
    enum Commands {
        /// Run MCP server over stdio (default)
        Stdio,
        /// Run MCP server over Streamable HTTP
        Http {
            /// Socket address to bind
            #[arg(long, env = "BIND", default_value = "127.0.0.1:8788")]
            bind: String,
        },
    }

    pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
        let cli = Cli::parse();
        let config = Config {
            lumen_url: cli.lumen_url,
            recovery_key: cli.recovery_key,
            passphrase: cli.passphrase,
            mcp_api_key: cli.mcp_api_key,
            cf_access_client_id: cli.cf_access_client_id,
            cf_access_client_secret: cli.cf_access_client_secret,
            cf_access_jwt: cli.cf_access_jwt,
            cf_authorization: cli.cf_authorization,
        };

        match cli.command.unwrap_or(Commands::Stdio) {
            Commands::Stdio => run_stdio(config).await?,
            Commands::Http { bind } => run_http(config, &bind).await?,
        }
        Ok(())
    }

    async fn run_stdio(config: Config) -> Result<(), Box<dyn std::error::Error>> {
        let stdin = tokio::io::stdin();
        let mut stdout = tokio::io::stdout();
        let mut lines = BufReader::new(stdin).lines();

        while let Some(line) = lines.next_line().await? {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(resp) = handle_jsonrpc(&config, trimmed).await {
                stdout.write_all(resp.as_bytes()).await?;
                stdout.write_all(b"\n").await?;
                stdout.flush().await?;
            }
        }
        Ok(())
    }

    async fn run_http(config: Config, bind: &str) -> Result<(), Box<dyn std::error::Error>> {
        let state = Arc::new(config);
        let app = Router::new()
            .route("/", get(health))
            .route("/health", get(health))
            .route("/mcp", post(mcp_post))
            .route("/mcp", options(mcp_options))
            .with_state(state.clone());

        let listener = tokio::net::TcpListener::bind(bind).await?;
        eprintln!(
            "lumen-mcp HTTP listening on http://{bind}/mcp (Lumen: {}, secret: {})",
            state.normalized_url(),
            state.secret_summary()
        );
        axum::serve(listener, app).await?;
        Ok(())
    }

    async fn health(State(cfg): State<Arc<Config>>) -> impl IntoResponse {
        Json(json!({
            "name": "lumen-mcp",
            "status": "ok",
            "endpoint": "/mcp",
            "lumen_url": cfg.normalized_url(),
            "secret_configured": cfg.has_secret(),
            "secret_mode": cfg.secret_summary(),
            "auth_required": cfg.mcp_api_key.as_deref().map(|s| !s.trim().is_empty()).unwrap_or(false),
        }))
    }

    fn cors_headers() -> [(header::HeaderName, &'static str); 3] {
        [
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
            (header::ACCESS_CONTROL_ALLOW_METHODS, "GET, POST, OPTIONS"),
            (
                header::ACCESS_CONTROL_ALLOW_HEADERS,
                "Content-Type, Authorization, MCP-Session-Id, MCP-Protocol-Version",
            ),
        ]
    }

    async fn mcp_options() -> Response {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        for (k, v) in cors_headers() {
            resp.headers_mut().insert(k, v.parse().unwrap());
        }
        resp
    }

    async fn mcp_post(
        State(cfg): State<Arc<Config>>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response {
        let auth = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok());
        if !cfg.is_authorized(auth) {
            let mut resp = (
                StatusCode::UNAUTHORIZED,
                Json(json!({ "error": "Unauthorized" })),
            )
                .into_response();
            for (k, v) in cors_headers() {
                resp.headers_mut().insert(k, v.parse().unwrap());
            }
            return resp;
        }

        let raw = match std::str::from_utf8(&body) {
            Ok(s) => s,
            Err(_) => {
                let mut resp = (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": "Invalid UTF-8 body" })),
                )
                    .into_response();
                for (k, v) in cors_headers() {
                    resp.headers_mut().insert(k, v.parse().unwrap());
                }
                return resp;
            }
        };

        let _ = Method::POST;
        let mut resp = match handle_jsonrpc(&cfg, raw).await {
            Some(out) => (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
                out,
            )
                .into_response(),
            None => StatusCode::ACCEPTED.into_response(),
        };
        for (k, v) in cors_headers() {
            resp.headers_mut().insert(k, v.parse().unwrap());
        }
        resp
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[tokio::main]
async fn main() {
    if let Err(e) = cli::run().await {
        eprintln!("lumen-mcp error: {e}");
        std::process::exit(1);
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {}
