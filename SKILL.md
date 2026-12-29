---
name: lumen-mcp
description: Pure-Rust stdio MCP server for Lumen E2EE Notes and uselumen.com GitHub Markdown vaults. Use when reading, searching, creating, or organizing notes, tasks, tags, folders, templates, daily/weekly notes, or backlinks in a Lumen vault.
license: MIT
---

# lumen-mcp

`lumen-mcp` is a pure-Rust, stdio-only Model Context Protocol (MCP) server supporting two Lumen note backends:

1. **E2EE backend (`e2ee`)**: Client-side end-to-end encrypted Lumen Notes server (`AES-256-GCM` + `PBKDF2-HMAC-SHA256` + `AAD`). All encryption and decryption happen locally.
2. **uselumen.com GitHub vault (`uselumen`, alias `github`)**: Direct GitHub-backed Markdown note vault with atomic commits, frontmatter/task/wikilink/template helpers, and an in-memory cache.

## Install

Build or install the binary from source:

```bash
cargo install --git https://github.com/hongkongkiwi-ai-lab/lumen-mcp
# or from a local checkout:
cargo build --release
# binary at ./target/release/lumen-mcp
```

## CLI & Backend Selection

Invoke `lumen-mcp` directly (or `lumen-mcp stdio`) to run the MCP server over `stdin`/`stdout` (newline-delimited JSON-RPC 2.0; logs go to `stderr`), or use the direct CLI subcommands:

```bash
lumen-mcp                                                        # stdio MCP server (default)
lumen-mcp --backend e2ee tools [--json]                          # list all 25 E2EE tools (or JSON schemas)
lumen-mcp --backend uselumen tools [--json]                      # list all 23 GitHub vault tools
lumen-mcp --backend e2ee call list_notes --args '{"limit":10}'   # call a single tool directly
lumen-mcp --backend uselumen call vault_stats --args '{}'        # call a GitHub vault tool directly
```

`--backend` / `LUMEN_BACKEND` accepts:
- `auto` *(default)*: Picks `uselumen` if `GITHUB_TOKEN` + `GITHUB_REPO` are set, `e2ee` if `LUMEN_RECOVERY_KEY` or `LUMEN_PASSPHRASE` is set, or exits with an ambiguity error if both credential sets are present.
- `e2ee`: Forces the Lumen E2EE Notes server backend.
- `uselumen` (alias `github`): Forces the uselumen.com GitHub vault backend.

## Configuration & Environment Variables

### Common Options

| CLI Flag | Environment Variable | Default | Purpose |
|---|---|---|---|
| `--backend` | `LUMEN_BACKEND` | `auto` | `auto`, `e2ee`, or `uselumen` (`github`) |
| `--lumen-url` | `LUMEN_URL` | `https://lumen.coachmax.workers.dev` (`e2ee`) | Target Lumen server URL (`e2ee`) or optional deep-link base URL (`uselumen`) |
| `--proxy` / `--upstream-proxy-url` | `MCP_PROXY` / `UPSTREAM_PROXY_URL` | *(none)* | Outbound HTTP/HTTPS/SOCKS4/5 proxy URL (overrides standard proxy env vars) |
| `--no-proxy` | `NO_PROXY` / `no_proxy` | *(none)* | Comma-separated host/CIDR bypass list |
| — | `MCP_PROXY_INSECURE` | *(none)* | Set `1` / `true` / `yes` to skip TLS verification for intercepting proxies |

### E2EE Backend (`--backend e2ee`)

| CLI Flag | Environment Variable | Purpose |
|---|---|---|
| `--recovery-key` | `LUMEN_RECOVERY_KEY` | 52-char Crockford base32 recovery key |
| `--passphrase` | `LUMEN_PASSPHRASE` | Vault passphrase (fallback if recovery key is unset) |
| `--cf-access-client-id` | `CF_ACCESS_CLIENT_ID` | Optional Cloudflare Access service token client ID |
| `--cf-access-client-secret` | `CF_ACCESS_CLIENT_SECRET` | Optional Cloudflare Access service token client secret |
| `--cf-access-jwt` | `CF_ACCESS_JWT` | Optional Cloudflare Access JWT assertion |
| `--cf-authorization` | `CF_AUTHORIZATION` | Optional `CF_Authorization` cookie value |

### uselumen.com GitHub Vault (`--backend uselumen`)

| CLI Flag | Environment Variable | Default | Purpose |
|---|---|---|---|
| `--github-token` | `GITHUB_TOKEN` | *(required)* | GitHub PAT or installation token with repo contents read/write |
| `--github-repo` | `GITHUB_REPO` | *(required)* | Repository in `owner/repo` format (or full GitHub URL) |
| `--github-branch` | `GITHUB_BRANCH` | `main` | Git branch containing the vault |
| `--github-path-prefix` | `GITHUB_PATH_PREFIX` | `""` | Optional subdirectory inside the repo |
| `--cache-ttl-seconds` | `CACHE_TTL_SECONDS` | `30` | In-memory vault cache TTL in seconds |

## MCP Client Setup

### E2EE Backend

```json
{
  "mcpServers": {
    "lumen-e2ee": {
      "command": "/path/to/lumen-mcp",
      "args": ["--backend", "e2ee"],
      "env": {
        "LUMEN_URL": "https://lumen.coachmax.workers.dev",
        "LUMEN_RECOVERY_KEY": "XXXX-XXXX-..."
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
        "GITHUB_TOKEN": "ghp_..."
      }
    }
  }
}
```

### Docker / Apple Container

```bash
docker build -t lumen-mcp .
docker run -i --rm -e LUMEN_RECOVERY_KEY="XXXX-..." lumen-mcp stdio
docker run -i --rm -e GITHUB_TOKEN="ghp_..." -e GITHUB_REPO="owner/lumen-vault" lumen-mcp --backend uselumen
```

## Available Tools & Resources

- **E2EE backend (25 tools, 4 resources)**:
  - Notes & versions: `list_notes`, `search_notes`, `get_note`, `create_note`, `update_note`, `trash_note`, `restore_note`, `delete_note`, `empty_trash`, `list_versions`, `get_version`, `get_backlinks`
  - Folders, tags, tasks: `list_folders`, `create_folder`, `update_folder`, `delete_folder`, `list_tags`, `rename_or_delete_tag`, `search_tasks`, `manage_task`
  - Files, settings, stats: `list_files`, `delete_file`, `get_settings`, `update_settings`, `get_stats`
  - Resources: `lumen://stats`, `lumen://folders`, `lumen://tags`, `lumen://notes/{id}`
- **uselumen.com GitHub vault (23 tools, 3 static resources + 1 template)**:
  - Notes & frontmatter: `get_note`, `create_note`, `update_note`, `delete_note`, `rename_note`, `list_notes`, `search_notes`, `get_vault_stats`, `update_frontmatter`
  - Tasks, daily/weekly, tags & graph: `search_tasks`, `manage_task`, `get_or_create_daily_note`, `get_or_create_weekly_note`, `list_tags`, `rename_or_delete_tag`, `get_note_graph`
  - Templates, embeds, attachments & git: `list_templates`, `create_note_from_template`, `resolve_note_embeds`, `get_note_footnotes`, `list_attachments`, `upload_attachment`, `commit_changes`
  - Resources: `lumen://stats`, `lumen://tags`, `lumen://syntax-guide`, `lumen://notes/{+id}`

## Cautions

- Always set `--backend` explicitly if both E2EE and GitHub credentials exist in the environment, or startup will fail with an ambiguity error.
- Never print or commit `LUMEN_RECOVERY_KEY`, `LUMEN_PASSPHRASE`, or `GITHUB_TOKEN`.
- `delete_note` and `empty_trash` permanently remove notes; prefer `trash_note` on the E2EE backend when destructive removal is not explicitly requested.
