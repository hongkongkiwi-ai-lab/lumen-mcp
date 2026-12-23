# lumen-mcp (Rust)

MCP server for [Lumen](https://lumen.coachmax.workers.dev) end-to-end encrypted notes, built in **Rust** to run either as:
- **Cloudflare Worker** (`POST /mcp`, Streamable HTTP via `worker` + `worker-build`)
- **CLI binary** with **`stdio`** (default) or **Streamable HTTP** (`lumen-mcp http --bind 127.0.0.1:8788`)

All encryption/decryption happens client-side inside `lumen-mcp` using pure Rust (`aes-gcm` + `pbkdf2` + `sha2`), matching Lumen's exact `e1:` AES-256-GCM + AAD format.

## Default Lumen Target

- Hardcoded default URL: `https://lumen.coachmax.workers.dev`
- Overridable via `LUMEN_URL` (env/var) or `--lumen-url` (CLI)

## Configuration

| Variable | CLI flag | Description |
| --- | --- | --- |
| `LUMEN_URL` | `--lumen-url` | Lumen server URL (default: `https://lumen.coachmax.workers.dev`) |
| `LUMEN_RECOVERY_KEY` | `--recovery-key` | 52-char Crockford base32 recovery key (**recommended on Workers**, <1 ms unlock) |
| `LUMEN_PASSPHRASE` | `--passphrase` | Vault passphrase (PBKDF2-HMAC-SHA256, NFKC normalized) |
| `MCP_API_KEY` | `--mcp-api-key` | Optional Bearer token required on incoming `/mcp` HTTP requests |
| `CF_ACCESS_CLIENT_ID` | `--cf-access-client-id` | Optional Cloudflare Access service token ID |
| `CF_ACCESS_CLIENT_SECRET` | `--cf-access-client-secret` | Optional Cloudflare Access service token secret |
| `CF_ACCESS_JWT` | `--cf-access-jwt` | Optional `cf-access-jwt-assertion` JWT |
| `CF_AUTHORIZATION` | `--cf-authorization` | Optional `CF_Authorization` cookie value |

> **Note on Cloudflare Access + `ACCESS_ALLOWED_EMAILS`:** If Lumen has `ACCESS_ALLOWED_EMAILS` configured, service-token JWTs without an allowed `email` claim are rejected with `403 not_allowed` by Lumen's `worker/auth.ts`. Use either a user JWT (`CF_ACCESS_JWT` / `CF_AUTHORIZATION`) or update Lumen's auth policy if you want service-token access.

## Usage

### CLI (`stdio`)
```bash
LUMEN_RECOVERY_KEY="XXXX-..." lumen-mcp stdio
```

### CLI (Streamable HTTP)
```bash
LUMEN_RECOVERY_KEY="XXXX-..." MCP_API_KEY="secret" lumen-mcp http --bind 127.0.0.1:8788
```

### Cloudflare Worker
```bash
npx wrangler deploy
```

## Tools
`get_stats`, `list_notes`, `search_notes`, `get_note`, `create_note`, `update_note`, `trash_note`, `restore_note`, `delete_note`, `empty_trash`, `list_versions`, `get_version`, `get_backlinks`, `list_folders`, `create_folder`, `update_folder`, `delete_folder`, `list_tags`, `rename_or_delete_tag`, `search_tasks`, `manage_task`, `list_files`, `delete_file`, `get_settings`, `update_settings`.

## Resources
`lumen://stats`, `lumen://folders`, `lumen://tags`, `lumen://notes/{id}`.
