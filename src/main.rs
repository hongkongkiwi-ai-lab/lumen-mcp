use clap::{Parser, Subcommand};
use lumen_mcp::client::LumenClient;
use lumen_mcp::config::{
    non_empty, resolve_backend, BackendChoice, Config, ResolvedBackend, DEFAULT_LUMEN_URL,
};
use lumen_mcp::mcp::{
    call_tool as call_e2ee_tool, handle_jsonrpc_with_client, read_bounded_line,
    tool_definitions as e2ee_tool_definitions, BoundedReadError, MAX_STDIO_LINE_BYTES,
};
use lumen_mcp::uselumen::config::VaultConfig;
use lumen_mcp::uselumen::mcp::server::LumenMcpServer;
use lumen_mcp::uselumen::storage::github::GitHubVaultClient;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::io::{AsyncWriteExt, BufReader};
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "lumen-mcp",
    version,
    about = "Pure Rust stdio MCP server for Lumen E2EE Notes and uselumen.com GitHub vaults"
)]
struct Cli {
    /// Backend mode: auto (default), e2ee, or uselumen (alias: github)
    #[arg(long, global = true, env = "LUMEN_BACKEND", value_enum, default_value_t = BackendChoice::Auto)]
    backend: BackendChoice,

    /// Lumen server/app URL (e2ee default: https://lumen.coachmax.workers.dev; uselumen: optional deep-link base URL)
    #[arg(long, global = true, env = "LUMEN_URL")]
    lumen_url: Option<String>,

    /// Outbound proxy URL (http/https/socks4/socks4a/socks5/socks5h); overrides all proxy env vars
    #[arg(long, alias = "upstream-proxy-url", global = true, value_name = "URL")]
    proxy: Option<String>,

    /// Comma-separated host/CIDR list bypassing proxy; overrides NO_PROXY/no_proxy env vars
    #[arg(long, global = true, value_name = "LIST")]
    no_proxy: Option<String>,

    // --- E2EE backend options ---
    /// 52-char Crockford base32 recovery key (E2EE backend)
    #[arg(long, global = true, env = "LUMEN_RECOVERY_KEY")]
    recovery_key: Option<String>,

    /// Vault passphrase (E2EE backend)
    #[arg(long, global = true, env = "LUMEN_PASSPHRASE")]
    passphrase: Option<String>,

    /// Cloudflare Access service token client ID (E2EE backend)
    #[arg(long, global = true, env = "CF_ACCESS_CLIENT_ID")]
    cf_access_client_id: Option<String>,

    /// Cloudflare Access service token client secret (E2EE backend)
    #[arg(long, global = true, env = "CF_ACCESS_CLIENT_SECRET")]
    cf_access_client_secret: Option<String>,

    /// Cloudflare Access JWT assertion (E2EE backend)
    #[arg(long, global = true, env = "CF_ACCESS_JWT")]
    cf_access_jwt: Option<String>,

    /// Cloudflare Access CF_Authorization cookie value (E2EE backend)
    #[arg(long, global = true, env = "CF_AUTHORIZATION")]
    cf_authorization: Option<String>,

    // --- uselumen.com GitHub vault backend options ---
    /// GitHub Personal Access Token or installation token with repo contents read/write (uselumen backend)
    #[arg(long, global = true, env = "GITHUB_TOKEN")]
    github_token: Option<String>,

    /// GitHub repository in "owner/repo" format (uselumen backend)
    #[arg(long, global = true, env = "GITHUB_REPO")]
    github_repo: Option<String>,

    /// Git branch containing the Lumen vault (uselumen backend)
    #[arg(long, global = true, env = "GITHUB_BRANCH", default_value = "main")]
    github_branch: String,

    /// Optional subdirectory inside the repo containing notes (uselumen backend)
    #[arg(long, global = true, env = "GITHUB_PATH_PREFIX", default_value = "")]
    github_path_prefix: String,

    /// In-memory vault cache TTL in seconds (uselumen backend)
    #[arg(long, global = true, env = "CACHE_TTL_SECONDS", default_value_t = 30)]
    cache_ttl_seconds: u64,

    /// Optional subcommand (stdio is the default transport)
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Run MCP server over stdio (default)
    Stdio,
    /// List available MCP tools for the selected backend
    Tools {
        /// Output full MCP tool JSON schemas
        #[arg(long)]
        json: bool,
    },
    /// Invoke a single MCP tool directly from the CLI
    Call {
        /// Tool name (see `lumen-mcp tools`)
        tool: String,
        /// Tool arguments as a JSON object
        #[arg(long, default_value = "{}")]
        args: String,
    },
}

fn print_tools(defs: Value, as_json: bool) {
    if as_json {
        println!(
            "{}",
            serde_json::to_string_pretty(&defs).unwrap_or_default()
        );
    } else if let Some(arr) = defs.as_array() {
        for t in arr {
            let name = t["name"].as_str().unwrap_or("");
            let desc = t["description"].as_str().unwrap_or("");
            println!("{name}\t{desc}");
        }
    }
}

async fn run_e2ee_stdio(config: Config) -> Result<(), Box<dyn std::error::Error>> {
    // Validate transport security + proxy URL / HTTP client up front and reuse
    // a single LumenClient across all requests so derived MasterKeys are cached.
    let mut client = LumenClient::try_new(config)
        .map_err(|e| format!("Failed to initialize E2EE client: {e}"))?;

    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut reader = BufReader::new(stdin);

    loop {
        let line = match read_bounded_line(&mut reader, MAX_STDIO_LINE_BYTES).await {
            Ok(Some(line)) => line,
            Ok(None) => break,
            Err(BoundedReadError::LineTooLong { max_bytes }) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32600,
                        "message": format!("Invalid Request: message exceeds maximum line size of {max_bytes} bytes")
                    }
                })
                .to_string();
                stdout.write_all(err.as_bytes()).await?;
                stdout.write_all(b"\n").await?;
                stdout.flush().await?;
                continue;
            }
            Err(BoundedReadError::InvalidUtf8(e)) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": {
                        "code": -32700,
                        "message": format!("Parse error: invalid UTF-8: {e}")
                    }
                })
                .to_string();
                stdout.write_all(err.as_bytes()).await?;
                stdout.write_all(b"\n").await?;
                stdout.flush().await?;
                continue;
            }
            Err(BoundedReadError::Io(e)) => return Err(e.into()),
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(resp) = handle_jsonrpc_with_client(&mut client, trimmed).await {
            stdout.write_all(resp.as_bytes()).await?;
            stdout.write_all(b"\n").await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Cli::parse();
    lumen_mcp::proxy::set_cli_overrides(cli.proxy.clone(), cli.no_proxy.clone());

    let has_e2ee_creds =
        non_empty(&cli.recovery_key).is_some() || non_empty(&cli.passphrase).is_some();
    let has_github_creds =
        non_empty(&cli.github_token).is_some() && non_empty(&cli.github_repo).is_some();

    let backend = resolve_backend(cli.backend, has_e2ee_creds, has_github_creds)?;

    match cli.command {
        Some(Commands::Tools { json }) => {
            let defs = match backend {
                ResolvedBackend::E2ee => e2ee_tool_definitions(),
                ResolvedBackend::Uselumen => {
                    LumenMcpServer::<GitHubVaultClient>::tool_definitions()
                }
            };
            print_tools(defs, json);
            return Ok(());
        }
        Some(Commands::Call { tool, args }) => {
            let parsed_args: Value =
                serde_json::from_str(&args).map_err(|e| format!("Invalid --args JSON: {e}"))?;
            if !parsed_args.is_object() {
                return Err("--args must be a JSON object".into());
            }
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
                        upstream_proxy_url: None,
                    };
                    let mut client = LumenClient::try_new(config)
                        .map_err(|e| format!("Failed to initialize E2EE client: {e}"))?;
                    let result = call_e2ee_tool(&mut client, &tool, &parsed_args)
                        .await
                        .map_err(|e| format!("Tool {tool} failed: {e}"))?;
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&result).unwrap_or_default()
                    );
                    return Ok(());
                }
                ResolvedBackend::Uselumen => {
                    let vault_config = VaultConfig::from_params(
                        cli.github_token.as_deref(),
                        cli.github_repo.as_deref(),
                        &cli.github_branch,
                        &cli.github_path_prefix,
                        cli.lumen_url.as_deref(),
                        cli.cache_ttl_seconds,
                        None,
                    )?;
                    let vault =
                        Arc::new(GitHubVaultClient::new(vault_config).map_err(|e| {
                            format!("Failed to initialize GitHub vault client: {e}")
                        })?);
                    let server = LumenMcpServer::new(vault);
                    let result = server.call_tool(&tool, &parsed_args).await;
                    let is_error = result
                        .get("isError")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    if let Some(text) = result
                        .get("content")
                        .and_then(Value::as_array)
                        .and_then(|arr| arr.first())
                        .and_then(|item| item.get("text"))
                        .and_then(Value::as_str)
                    {
                        if is_error {
                            return Err(text.to_string().into());
                        }
                        println!("{text}");
                    } else {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&result).unwrap_or_default()
                        );
                        if is_error {
                            return Err(format!("Tool {tool} returned an error").into());
                        }
                    }
                    return Ok(());
                }
            }
        }
        None | Some(Commands::Stdio) => {}
    }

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
                upstream_proxy_url: None,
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
                None,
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
