![Notes / MCP · Encrypted notes](.github/readme.svg)

# Lumen MCP

**Search and edit encrypted notes or a GitHub-backed Markdown vault through one Rust MCP server.**

[Build](#build) · [Choose a backend](#backend-selection---backend--lumen_backend) · [Client setup](#example-mcp-client-configuration) · [Tools](#tools--resources)

The server runs over stdio. Set `--backend e2ee` for an encrypted Lumen account or `--backend uselumen` for a GitHub vault. Choose explicitly when both sets of credentials are available.

1. **E2EE backend (`e2ee`)**: Client-side end-to-end encrypted Lumen Notes server (`AES-256-GCM` + `PBKDF2-HMAC-SHA256` + `AAD`, matching Lumen's `e1` format). All encryption and decryption happens locally inside `lumen-mcp`.
2. **uselumen.com GitHub vault backend (`uselumen`, alias `github`)**: Direct GitHub-backed Markdown note vault for [uselumen.com](https://uselumen.com), with atomic Git commits, frontmatter/task/wikilink/template helpers, and an in-memory vault cache.

Communicates exclusively via newline-delimited JSON-RPC 2.0 over `stdin`/`stdout` (diagnostics and logs go to `stderr`). Supports MCP protocol versions `2025-06-18`, `2025-03-26`, and `2024-11-05`.

## Build

```bash
cargo build --release
```

The compiled binary is at `target/release/lumen-mcp`.

## Backend Selection (`--backend` / `LUMEN_BACKEND`)

| Value | Behavior |
|---|---|
| `auto` *(default)* | Auto-detects from credentials:<br>- `GITHUB_TOKEN` + `GITHUB_REPO` set (and no E2EE secret) -> `uselumen`<br>- `LUMEN_RECOVERY_KEY` or `LUMEN_PASSPHRASE` set (and no GitHub creds) -> `e2ee`<br>- Both credential sets present -> exits with an ambiguity error asking you to set `--backend e2ee` or `--backend uselumen`<br>- Neither set -> defaults to `e2ee` |
| `e2ee` | Forces the Lumen E2EE Notes server backend |
| `uselumen` (or `github`) | Forces the uselumen.com GitHub vault backend |

## Configuration (CLI Flags & Environment Variables)

You can invoke `lumen-mcp` directly (or `lumen-mcp stdio`) to run the MCP server, or use the CLI subcommands `tools [--json]` and `call <tool> --args '<json>'` to list or invoke tools directly:

```bash
lumen-mcp --backend e2ee tools [--json]
lumen-mcp --backend uselumen tools [--json]
lumen-mcp --backend e2ee call list_notes --args '{"limit":10}'
lumen-mcp --backend uselumen call vault_stats --args '{}'
```

### Common Options

| CLI Flag | Environment Variable | Default | Description |
|---|---|---|---|
| `--backend` | `LUMEN_BACKEND` | `auto` | Backend mode: `auto`, `e2ee`, `uselumen` (alias: `github`) |
| `--lumen-url` | `LUMEN_URL` | `e2ee`: `https://lumen.coachmax.workers.dev`<br>`uselumen`: *(none)* | For `e2ee`: target Lumen server URL. For `uselumen`: optional web app base URL used only to generate deep links (`https://.../notes/{id}`) |
| `--proxy` / `--upstream-proxy-url` | `MCP_PROXY` / `UPSTREAM_PROXY_URL` | *(none)* | Outbound proxy URL (`http://`, `https://`, `socks4://`, `socks4a://`, `socks5://`, `socks5h://`) applied on **both** backends |
| `--no-proxy` | `NO_PROXY` / `no_proxy` | *(none)* | Comma-separated host/CIDR list bypassing proxy |
| — | `MCP_PROXY_INSECURE` | *(none)* | Set to `1`/`true`/`yes` to disable TLS cert verification (for MITM proxies) |

### Outbound Proxy Precedence

1. Global CLI flags `--proxy` (alias `--upstream-proxy-url`) and `--no-proxy` (override all proxy env vars; prints a credential-redacted warning to `stderr` if env vars are also set)
2. `MCP_PROXY` / `UPSTREAM_PROXY_URL` (single proxy URL for all schemes)
3. Standard env vars: `HTTP_PROXY`/`http_proxy`, `HTTPS_PROXY`/`https_proxy`, `ALL_PROXY`/`all_proxy`, `SOCKS_PROXY`/`socks_proxy`, `NO_PROXY`/`no_proxy`

### E2EE Backend Options (`--backend e2ee`)

| CLI Flag | Environment Variable | Description |
|---|---|---|
| `--recovery-key` | `LUMEN_RECOVERY_KEY` | 52-char Crockford base32 recovery key |
| `--passphrase` | `LUMEN_PASSPHRASE` | Vault passphrase (fallback if recovery key is not set) |
| `--cf-access-client-id` | `CF_ACCESS_CLIENT_ID` | Optional Cloudflare Access service token client ID |
| `--cf-access-client-secret` | `CF_ACCESS_CLIENT_SECRET` | Optional Cloudflare Access service token client secret |
| `--cf-access-jwt` | `CF_ACCESS_JWT` | Optional Cloudflare Access JWT assertion (`Cf-Access-Jwt-Assertion`) |
| `--cf-authorization` | `CF_AUTHORIZATION` | Optional `CF_Authorization` cookie value |

### uselumen.com GitHub Vault Options (`--backend uselumen`)

| CLI Flag | Environment Variable | Default | Description |
|---|---|---|---|
| `--github-token` | `GITHUB_TOKEN` | *(required)* | GitHub PAT or installation token with repository contents read/write |
| `--github-repo` | `GITHUB_REPO` | *(required)* | GitHub repository in `owner/repo` format (also accepts full GitHub URLs) |
| `--github-branch` | `GITHUB_BRANCH` | `main` | Git branch containing the Lumen vault |
| `--github-path-prefix` | `GITHUB_PATH_PREFIX` | `""` | Optional subdirectory inside the repo containing notes |
| `--cache-ttl-seconds` | `CACHE_TTL_SECONDS` | `30` | In-memory vault cache TTL in seconds |

## Example MCP Client Configuration

### E2EE Backend

```json
{
  "mcpServers": {
    "lumen-e2ee": {
      "command": "/path/to/lumen-mcp",
      "args": ["--backend", "e2ee"],
      "env": {
        "LUMEN_URL": "https://lumen.coachmax.workers.dev",
        "LUMEN_RECOVERY_KEY": "XXXX-XXXX-...",
        "UPSTREAM_PROXY_URL": "http://127.0.0.1:8080"
      }
    }
  }
}
```

### uselumen.com GitHub Vault Backend

```json
{
  "mcpServers": {
    "lumen-vault": {
      "command": "/path/to/lumen-mcp",
      "args": ["--backend", "uselumen", "--github-repo", "owner/lumen-vault"],
      "env": {
        "GITHUB_TOKEN": "ghp_...",
        "LUMEN_URL": "https://notes.example.com",
        "UPSTREAM_PROXY_URL": "http://127.0.0.1:8080"
      }
    }
  }
}
```

### Docker / Apple Container (stdio)

```bash
docker build -t lumen-mcp .
docker run -i --rm -e LUMEN_RECOVERY_KEY="XXXX-..." lumen-mcp stdio
# or with uselumen backend:
docker run -i --rm -e GITHUB_TOKEN="ghp_..." -e GITHUB_REPO="owner/lumen-vault" lumen-mcp --backend uselumen
```

## Tools & Resources

### E2EE Backend (25 Tools, 4 Resources)

- **Notes & Links**: `list_notes`, `search_notes`, `get_note`, `create_note`, `update_note`, `trash_note`, `restore_note`, `delete_note`, `empty_trash`, `list_versions`, `get_version`, `get_backlinks`
- **Folders**: `list_folders`, `create_folder`, `update_folder`, `delete_folder`
- **Tags**: `list_tags`, `rename_or_delete_tag`
- **Tasks**: `search_tasks`, `manage_task`
- **Files & Settings**: `list_files`, `delete_file`, `get_settings`, `update_settings`
- **Stats**: `get_stats`
- **Resources**: `lumen://stats`, `lumen://folders`, `lumen://tags`, `lumen://notes/{id}`

### uselumen.com GitHub Vault Backend (23 Tools, 3 Static Resources + 1 Resource Template)

- **Notes & Refactoring**: `get_note`, `create_note`, `update_note`, `delete_note`, `rename_note`, `list_notes`, `search_notes`, `get_vault_stats`
- **Frontmatter**: `update_frontmatter`
- **Tasks**: `search_tasks`, `manage_task`
- **Daily & Weekly Notes**: `get_or_create_daily_note`, `get_or_create_weekly_note`
- **Tags & Graph**: `list_tags`, `rename_or_delete_tag`, `get_note_graph`
- **Templates, Embeds & Footnotes**: `list_templates`, `create_note_from_template`, `resolve_note_embeds`, `get_note_footnotes`
- **Attachments & Git**: `list_attachments`, `upload_attachment`, `commit_changes`
- **Static Resources**: `lumen://stats`, `lumen://tags`, `lumen://syntax-guide`
- **Resource Template**: `lumen://notes/{+id}`

## Development & Testing

```bash
RUSTFLAGS="-D warnings" cargo test
RUSTFLAGS="-D warnings" cargo build --release
```
