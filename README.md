# lumen-mcp (Rust)

MCP server for [Lumen](https://lumen.coachmax.workers.dev) end-to-end encrypted notes, built in **Rust** to run either as:
- **Cloudflare Worker** (`POST /mcp`, Streamable HTTP via `worker` + `worker-build`, pure V8 Worker — no Cloudflare Containers)
- **CLI binary** with **stdio** (default) or **Streamable HTTP** (`lumen-mcp http --host 127.0.0.1 --port 8788`)
- **OCI container** via **Docker** or **Apple Container** (`container build` / `container run`)

All encryption/decryption happens client-side inside `lumen-mcp` using pure Rust (`aes-gcm` + `pbkdf2` + `sha2`), matching Lumen's exact `e1` AES-256-GCM + AAD format.

## Default Lumen Target

Hardcoded default URL: `https://lumen.coachmax.workers.dev`
Overridable via `LUMEN_URL` (env/var) or `--lumen-url` (CLI).

## Configuration

| Variable | CLI flag | Description |
| --- | --- | --- |
| `LUMEN_URL` | `--lumen-url` | Lumen server URL (default: `https://lumen.coachmax.workers.dev`) |
| `LUMEN_RECOVERY_KEY` | `--recovery-key` | Lumen 128-bit recovery key (recommended, `<1ms` unlock) |
| `LUMEN_PASSPHRASE` | `--passphrase` | Lumen passphrase (PBKDF2-HMAC-SHA256, NFKC normalized, 600k iterations) |
| `MCP_API_KEY` | `--api-key` / `--mcp-api-key` | Optional Bearer token protecting `/mcp` |
| `HOST` | `--host` | HTTP bind host (default: `127.0.0.1`, container default: `0.0.0.0`) |
| `PORT` | `--port` | HTTP bind port (default: `8788`) |
| `BIND` | `--bind` | Explicit `host:port` bind address (overrides `--host`/`--port`) |
| `CF_ACCESS_CLIENT_ID` | `--cf-access-client-id` | Optional Cloudflare Access service token ID |
| `CF_ACCESS_CLIENT_SECRET` | `--cf-access-client-secret` | Optional Cloudflare Access service token secret |
| `CF_ACCESS_JWT` | `--cf-access-jwt` | Optional `Cf-Access-Jwt-Assertion` JWT |
| `CF_AUTHORIZATION` | `--cf-authorization` | Optional `CF_Authorization` cookie value |
| `MCP_PROXY` | `--proxy` | Outbound proxy URL (`http://`, `https://`, `socks4://`, `socks4a://`, `socks5://`, `socks5h://`) |
| `NO_PROXY` / `no_proxy` | `--no-proxy` | Comma-separated host/CIDR list bypassing proxy |
| `MCP_PROXY_INSECURE` | — | Set to `1`/`true`/`yes` to disable TLS cert verification (for MITM proxies) |

> **Note on Cloudflare Access + `ACCESS_ALLOWED_EMAILS`**: If Lumen has `ACCESS_ALLOWED_EMAILS` configured, service-token JWTs without an allowed `email` claim are rejected with `403 not_allowed` by Lumen's `worker/auth.ts`. Use either a user JWT (`CF_ACCESS_JWT` / `CF_AUTHORIZATION`) or update Lumen's auth policy if you want service-token access.

## Outbound Proxy Support (Native CLI / stdio / HTTP / Container)

Native builds support HTTP, HTTPS, SOCKS4, SOCKS4a, SOCKS5, and SOCKS5h outbound proxies with optional `user:pass@host:port` credentials.

Precedence (highest to lowest):
1. Global CLI flags `--proxy <URL>` and `--no-proxy <LIST>` (override **all** proxy env vars)
2. `MCP_PROXY` (single proxy URL for all schemes)
3. Standard env vars: `HTTP_PROXY`/`http_proxy`, `HTTPS_PROXY`/`https_proxy`, `ALL_PROXY`/`all_proxy`, `SOCKS_PROXY`/`socks_proxy`, and `NO_PROXY`/`no_proxy`

If both `--proxy` and any proxy environment variable are set, or both `--no-proxy` and `NO_PROXY`/`no_proxy` are set, `lumen-mcp` prints a warning to **`stderr`** (never `stdout`, preserving MCP stdio JSON-RPC framing) with credentials redacted (`scheme://***@host:port`).

```bash
# Override env vars with an explicit SOCKS5 proxy
LUMEN_RECOVERY_KEY="XXXX-..." lumen-mcp --proxy socks5h://127.0.0.1:1080 --no-proxy localhost,127.0.0.1 stdio

# Or via environment variables
MCP_PROXY="http://user:pass@proxy.internal:8080" LUMEN_RECOVERY_KEY="XXXX-..." lumen-mcp http --host 127.0.0.1 --port 8788
```

## Hosting Modes

### 1. MCP stdio (default)

```bash
LUMEN_RECOVERY_KEY="XXXX-..." lumen-mcp stdio
# or simply:
LUMEN_RECOVERY_KEY="XXXX-..." lumen-mcp
```

### 2. MCP Streamable HTTP (`/mcp` + `/health`)

```bash
LUMEN_RECOVERY_KEY="XXXX-..." MCP_API_KEY="secret" lumen-mcp http --host 127.0.0.1 --port 8788
# or with --api-key:
LUMEN_RECOVERY_KEY="XXXX-..." lumen-mcp http --host 0.0.0.0 --port 8788 --api-key "secret"
```

Health check: `GET http://127.0.0.1:8788/health` (or `/`). MCP endpoint: `POST http://127.0.0.1:8788/mcp`.

### 3. Docker (multi-arch OCI)

```bash
docker build -t lumen-mcp .

# Streamable HTTP (default)
docker run --rm -p 8788:8788 \
  -e LUMEN_RECOVERY_KEY="XXXX-..." \
  -e MCP_API_KEY="secret" \
  lumen-mcp

# stdio mode
docker run -i --rm \
  -e LUMEN_RECOVERY_KEY="XXXX-..." \
  lumen-mcp stdio
```

### 4. Apple Container (`container`)

```bash
container build -t lumen-mcp .

# Streamable HTTP (default)
container run --rm -p 8788:8788 \
  -e LUMEN_RECOVERY_KEY="XXXX-..." \
  -e MCP_API_KEY="secret" \
  lumen-mcp

# stdio mode
container run -i --rm \
  -e LUMEN_RECOVERY_KEY="XXXX-..." \
  lumen-mcp stdio
```

### 5. Cloudflare Worker (pure V8 Worker)

`wrangler.toml` builds the pure V8 wasm32 Worker (`worker-build --release`) with zero container overhead:

```bash
wrangler secret put LUMEN_RECOVERY_KEY
wrangler secret put MCP_API_KEY
wrangler deploy
```

## Tools

`get_stats`, `list_notes`, `search_notes`, `get_note`, `create_note`, `update_note`, `trash_note`, `restore_note`, `delete_note`, `empty_trash`, `list_note_versions`, `get_note_version`, `list_folders`, `create_folder`, `update_folder`, `delete_folder`, `list_tags`, `rename_or_delete_tag`, `search_tasks`, `manage_task`, `list_files`, `delete_file`, `get_settings`, `update_settings`.

## Resources

`lumen://stats`, `lumen://folders`, `lumen://tags`, `lumen://notes/{id}`.
