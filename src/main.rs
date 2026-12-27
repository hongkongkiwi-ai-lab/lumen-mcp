use clap::{Parser, Subcommand};
use lumen_mcp::config::{
    non_empty, resolve_backend, BackendChoice, Config, ResolvedBackend, DEFAULT_LUMEN_URL,
};
use lumen_mcp::http::build_http_client;
use lumen_mcp::mcp::handle_jsonrpc;
use lumen_mcp::uselumen::config::VaultConfig;
use lumen_mcp::uselumen::mcp::server::LumenMcpServer;
use lumen_mcp::uselumen::storage::github::GitHubVaultClient;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "lumen-mcp",
    version,
    about = "Pure Rust stdio MCP server for Lumen E2EE Notes and uselumen.com GitHub vaults"
)]
struct Cli {
    /// Backend mode: auto (default), e2ee, or uselumen (alias: github)
    #[arg(long, env = "LUMEN_BACKEND", value_enum, default_value_t = BackendChoice::Auto)]
    backend: BackendChoice,

    /// Lumen server/app URL (e2ee default: https://lumen.coachmax.workers.dev; uselumen: optional deep-link base URL)
    #[arg(long, env = "LUMEN_URL")]
    lumen_url: Option<String>,

    /// Explicit upstream proxy URL applied to outbound HTTP requests (in addition to HTTP_PROXY/HTTPS_PROXY/ALL_PROXY/NO_PROXY)
    #[arg(long, env = "UPSTREAM_PROXY_URL")]
    upstream_proxy_url: Option<String>,

    // --- E2EE backend options ---
    /// 52-char Crockford base32 recovery key (E2EE backend)
    #[arg(long, env = "LUMEN_RECOVERY_KEY")]
    recovery_key: Option<String>,

    /// Vault passphrase (E2EE backend)
    #[arg(long, env = "LUMEN_PASSPHRASE")]
    passphrase: Option<String>,

    /// Cloudflare Access service token client ID (E2EE backend)
    #[arg(long, env = "CF_ACCESS_CLIENT_ID")]
    cf_access_client_id: Option<String>,

    /// Cloudflare Access service token client secret (E2EE backend)
    #[arg(long, env = "CF_ACCESS_CLIENT_SECRET")]
    cf_access_client_secret: Option<String>,

    /// Cloudflare Access JWT assertion (E2EE backend)
    #[arg(long, env = "CF_ACCESS_JWT")]
    cf_access_jwt: Option<String>,

    /// Cloudflare Access CF_Authorization cookie value (E2EE backend)
    #[arg(long, env = "CF_AUTHORIZATION")]
    cf_authorization: Option<String>,

    // --- uselumen.com GitHub vault backend options ---
    /// GitHub Personal Access Token or installation token with repo contents read/write (uselumen backend)
    #[arg(long, env = "GITHUB_TOKEN")]
    github_token: Option<String>,

    /// GitHub repository in "owner/repo" format (uselumen backend)
    #[arg(long, env = "GITHUB_REPO")]
    github_repo: Option<String>,

    /// Git branch containing the Lumen vault (uselumen backend)
    #[arg(long, env = "GITHUB_BRANCH", default_value = "main")]
    github_branch: String,

    /// Optional subdirectory inside the repo containing notes (uselumen backend)
    #[arg(long, env = "GITHUB_PATH_PREFIX", default_value = "")]
    github_path_prefix: String,

    /// In-memory vault cache TTL in seconds (uselumen backend)
    #[arg(long, env = "CACHE_TTL_SECONDS", default_value_t = 30)]
    cache_ttl_seconds: u64,

    /// Optional subcommand (stdio is the default transport)
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Run MCP server over stdio (default)
    Stdio,
}

async fn run_e2ee_stdio(config: Config) -> Result<(), Box<dyn std::error::Error>> {
    // Validate proxy URL / HTTP client configuration up front.
    build_http_client(config.upstream_proxy_url.as_deref())
        .map_err(|e| format!("Failed to initialize E2EE HTTP client: {e}"))?;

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

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    let _ = cli.command; // Only Stdio (or None) exists; always runs stdio.

    let has_e2ee_creds =
        non_empty(&cli.recovery_key).is_some() || non_empty(&cli.passphrase).is_some();
    let has_github_creds =
        non_empty(&cli.github_token).is_some() && non_empty(&cli.github_repo).is_some();

    let backend = resolve_backend(cli.backend, has_e2ee_creds, has_github_creds)?;

    match backend {
        ResolvedBackend::E2ee => {
            let lumen_url = non_empty(&cli.lumen_url)
                .unwrap_or(DEFAULT_LUMEN_URL)
                .to_string();
            let config = Config {
                lumen_url,
                recovery_key: cli.recovery_key,
                passphrase: cli.passphrase,
                cf_access_client_id: cli.cf_access_client_id,
                cf_access_client_secret: cli.cf_access_client_secret,
                cf_access_jwt: cli.cf_access_jwt,
                cf_authorization: cli.cf_authorization,
                upstream_proxy_url: non_empty(&cli.upstream_proxy_url).map(ToString::to_string),
            };
            run_e2ee_stdio(config).await
        }
        ResolvedBackend::Uselumen => {
            let vault_config = VaultConfig::from_params(
                cli.github_token.as_deref(),
                cli.github_repo.as_deref(),
                &cli.github_branch,
                &cli.github_path_prefix,
                cli.lumen_url.as_deref(),
                cli.cache_ttl_seconds,
                cli.upstream_proxy_url.as_deref(),
            )?;
            let vault = Arc::new(
                GitHubVaultClient::new(vault_config)
                    .map_err(|e| format!("Failed to initialize GitHub vault client: {e}"))?,
            );
            let server = LumenMcpServer::new(vault);
            server
                .run_stdio()
                .await
                .map_err(|e| format!("MCP server error: {e}").into())
        }
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .init();

    if let Err(e) = run().await {
        eprintln!("lumen-mcp error: {e}");
        std::process::exit(1);
    }
}
