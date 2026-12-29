//! MCP JSON-RPC 2.0 protocol handler for Lumen E2EE Notes.

use crate::client::{DecryptedFolder, DecryptedNoteMeta, LumenClient};
use crate::config::Config;
use crate::notes::{append_task, clean_tags, delete_task_line, parse_tasks, update_task_line};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

const PROTOCOL_VERSION: &str = "2025-06-18";
const SUPPORTED_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// Maximum allowed bytes for a single JSON-RPC stdio line (2 MiB).
pub const MAX_STDIO_LINE_BYTES: usize = 2 * 1024 * 1024;

#[derive(Debug)]
pub enum BoundedReadError {
    LineTooLong { max_bytes: usize },
    InvalidUtf8(std::string::FromUtf8Error),
    Io(std::io::Error),
}

impl fmt::Display for BoundedReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::LineTooLong { max_bytes } => {
                write!(
                    f,
                    "JSON-RPC message exceeds maximum line size of {max_bytes} bytes"
                )
            }
            Self::InvalidUtf8(e) => write!(f, "Invalid UTF-8 in stdio message: {e}"),
            Self::Io(e) => write!(f, "Failed to read from stdin: {e}"),
        }
    }
}

impl std::error::Error for BoundedReadError {}

/// Read a single newline-delimited message from `reader`, capping buffered
/// bytes to `max_bytes`. If a line exceeds `max_bytes`, the remainder of the
/// line up to `'\n'` (or EOF) is drained without allocating past the cap so
/// subsequent lines can still be read cleanly.
pub async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>, BoundedReadError> {
    let mut buf: Vec<u8> = Vec::new();
    let mut oversized = false;

    loop {
        let chunk = reader.fill_buf().await.map_err(BoundedReadError::Io)?;
        if chunk.is_empty() {
            if oversized {
                return Err(BoundedReadError::LineTooLong { max_bytes });
            }
            if buf.is_empty() {
                return Ok(None);
            }
            if buf.ends_with(b"\r") {
                buf.pop();
            }
            let line = String::from_utf8(buf).map_err(BoundedReadError::InvalidUtf8)?;
            return Ok(Some(line));
        }

        let newline_pos = chunk.iter().position(|&b| b == b'\n');
        let take = newline_pos.map_or(chunk.len(), |i| i + 1);

        if !oversized {
            let content_len = newline_pos.unwrap_or(take);
            if buf.len().saturating_add(content_len) > max_bytes {
                oversized = true;
                buf.clear();
            } else {
                buf.extend_from_slice(&chunk[..content_len]);
            }
        }

        reader.consume(take);

        if newline_pos.is_some() {
            if oversized {
                return Err(BoundedReadError::LineTooLong { max_bytes });
            }
            if buf.ends_with(b"\r") {
                buf.pop();
            }
            let line = String::from_utf8(buf).map_err(BoundedReadError::InvalidUtf8)?;
            return Ok(Some(line));
        }
    }
}

pub async fn handle_jsonrpc(config: &Config, raw: &str) -> Option<String> {
    let mut client = LumenClient::new(config.clone());
    handle_jsonrpc_with_client(&mut client, raw).await
}

pub async fn handle_jsonrpc_with_client(client: &mut LumenClient, raw: &str) -> Option<String> {
    let req: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            return Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                })
                .to_string(),
            );
        }
    };

    if let Some(batch) = req.as_array() {
        if batch.is_empty() {
            return Some(
                json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32600, "message": "Invalid Request: empty batch" }
                })
                .to_string(),
            );
        }
        let mut responses = Vec::new();
        for item in batch {
            if let Some(resp) = handle_single(client, item).await {
                responses.push(resp);
            }
        }
        return if responses.is_empty() {
            None
        } else {
            Some(Value::Array(responses).to_string())
        };
    }

    handle_single(client, &req).await.map(|v| v.to_string())
}

fn resource_templates_json() -> Value {
    json!([
        {
            "uriTemplate": "lumen://notes/{id}",
            "name": "Lumen Note",
            "description": "Full decrypted note by ID",
            "mimeType": "application/json"
        }
    ])
}

async fn handle_single(client: &mut LumenClient, req: &Value) -> Option<Value> {
    if !req.is_object() {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": Value::Null,
            "error": { "code": -32600, "message": "Invalid Request: request must be a JSON object" }
        }));
    }

    let id = req.get("id").cloned();
    if req.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": { "code": -32600, "message": "Invalid Request: jsonrpc must be \"2.0\"" }
        }));
    }

    let Some(method) = req
        .get("method")
        .and_then(Value::as_str)
        .filter(|m| !m.is_empty())
    else {
        return Some(json!({
            "jsonrpc": "2.0",
            "id": id.unwrap_or(Value::Null),
            "error": { "code": -32600, "message": "Invalid Request: missing or invalid method" }
        }));
    };

    let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

    // JSON-RPC 2.0 notification: only suppress response when `id` is absent.
    let id = id?;

    let result: Result<Value, (i32, String)> = match method {
        "initialize" => {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL_VERSION);
            let version = if SUPPORTED_VERSIONS.contains(&requested) {
                requested
            } else {
                PROTOCOL_VERSION
            };
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "listChanged": false }
                },
                "serverInfo": {
                    "name": "lumen-mcp",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": format!(
                    "MCP server for Lumen E2EE notes at {}. Use list_notes/search_notes/get_note/create_note/update_note/manage_task and folder/tag/version tools.",
                    client.config.normalized_url()
                )
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tool_definitions() })),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call_tool(client, name, &args).await {
                Ok(data) => Ok(json!({
                    "content": [{ "type": "text", "text": serde_json::to_string_pretty(&data).unwrap_or_default() }],
                    "isError": false
                })),
                Err(msg) => Ok(json!({
                    "content": [{ "type": "text", "text": msg }],
                    "isError": true
                })),
            }
        }
        "resources/list" => Ok(json!({
            "resources": [
                {
                    "uri": "lumen://stats",
                    "name": "Lumen Stats",
                    "description": "Vault statistics (notes, trash, folders, files, drawings)",
                    "mimeType": "application/json"
                },
                {
                    "uri": "lumen://folders",
                    "name": "Lumen Folders",
                    "description": "All decrypted folders",
                    "mimeType": "application/json"
                },
                {
                    "uri": "lumen://tags",
                    "name": "Lumen Tags",
                    "description": "All tags with note counts",
                    "mimeType": "application/json"
                }
            ],
            "resourceTemplates": resource_templates_json()
        })),
        "resources/templates/list" => Ok(json!({
            "resourceTemplates": resource_templates_json()
        })),
        "resources/read" => {
            let uri = params.get("uri").and_then(Value::as_str).unwrap_or("");
            match read_resource(client, uri).await {
                Ok(val) => Ok(json!({
                    "contents": [{
                        "uri": uri,
                        "mimeType": "application/json",
                        "text": serde_json::to_string_pretty(&val).unwrap_or_default()
                    }]
                })),
                Err(msg) => Err((-32002, msg)),
            }
        }
        other => Err((-32601, format!("Method not found: {other}"))),
    };

    Some(match result {
        Ok(res) => json!({ "jsonrpc": "2.0", "id": id, "result": res }),
        Err((code, message)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message }
        }),
    })
}

async fn read_resource(client: &mut LumenClient, uri: &str) -> Result<Value, String> {
    match uri {
        "lumen://stats" => client.get_stats().await,
        "lumen://folders" => Ok(json!({ "folders": client.bootstrap().await?.folders })),
        "lumen://tags" => {
            let boot = client.bootstrap().await?;
            Ok(json!({ "tags": compute_tags(&boot.notes, false) }))
        }
        other if other.starts_with("lumen://notes/") => {
            let id = &other["lumen://notes/".len()..];
            let note = client.get_note(id).await?;
            serde_json::to_value(note).map_err(|e| e.to_string())
        }
        _ => Err(format!("Unknown resource URI: {uri}")),
    }
}

pub async fn call_tool(
    client: &mut LumenClient,
    name: &str,
    args: &Value,
) -> Result<Value, String> {
    match name {
        "get_stats" => {
            let stats = client.get_stats().await?;
            Ok(json!({ "lumen_url": client.config.normalized_url(), "stats": stats }))
        }
        "list_notes" => {
            let boot = client.bootstrap().await?;
            let folder_id = args.get("folder_id").and_then(Value::as_str);
            let tag = args
                .get("tag")
                .and_then(Value::as_str)
                .map(|s| s.trim_start_matches('#').to_lowercase());
            let pinned = args.get("pinned").and_then(Value::as_bool);
            let include_trashed = args
                .get("include_trashed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let only_trashed = args
                .get("only_trashed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let sort = args
                .get("sort")
                .and_then(Value::as_str)
                .unwrap_or("updated_desc");
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(50)
                .min(500) as usize;
            let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;

            let folder_map = folder_paths(&boot.folders);
            let mut matched: Vec<&DecryptedNoteMeta> = boot
                .notes
                .iter()
                .filter(|n| {
                    if only_trashed {
                        if n.deleted_at.is_none() {
                            return false;
                        }
                    } else if !include_trashed && n.deleted_at.is_some() {
                        return false;
                    }
                    if let Some(fid) = folder_id {
                        if fid == "root" || fid.is_empty() {
                            if n.folder_id.is_some() {
                                return false;
                            }
                        } else if n.folder_id.as_deref() != Some(fid) {
                            return false;
                        }
                    }
                    if let Some(t) = tag.as_deref() {
                        if !n.tags.iter().any(|nt| nt.to_lowercase() == t) {
                            return false;
                        }
                    }
                    if let Some(p) = pinned {
                        if n.pinned != p {
                            return false;
                        }
                    }
                    true
                })
                .collect();

            sort_notes(&mut matched, sort);
            let total = matched.len();
            let page: Vec<Value> = matched
                .into_iter()
                .skip(offset)
                .take(limit)
                .map(|n| note_meta_view(n, &folder_map, &client.config.normalized_url()))
                .collect();

            Ok(json!({ "total": total, "offset": offset, "limit": limit, "notes": page }))
        }
        "search_notes" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let tag = args
                .get("tag")
                .and_then(Value::as_str)
                .map(|s| s.trim_start_matches('#').to_lowercase());
            let folder_id = args.get("folder_id").and_then(Value::as_str);
            let include_trashed = args
                .get("include_trashed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let search_content = args
                .get("search_content")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let include_content = args
                .get("include_content")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let limit = args
                .get("limit")
                .and_then(Value::as_u64)
                .unwrap_or(30)
                .min(200) as usize;

            let boot = client.bootstrap().await?;
            let folder_map = folder_paths(&boot.folders);
            let candidates: Vec<&DecryptedNoteMeta> = boot
                .notes
                .iter()
                .filter(|n| {
                    if !include_trashed && n.deleted_at.is_some() {
                        return false;
                    }
                    if let Some(fid) = folder_id {
                        if n.folder_id.as_deref() != Some(fid) {
                            return false;
                        }
                    }
                    if let Some(t) = tag.as_deref() {
                        if !n.tags.iter().any(|nt| nt.to_lowercase() == t) {
                            return false;
                        }
                    }
                    true
                })
                .collect();

            let mut results = Vec::new();
            if search_content && (!query.is_empty() || include_content) {
                let ids: Vec<String> = candidates.iter().map(|n| n.id.clone()).collect();
                let full_notes = client.raw_notes_batch(&ids).await?;
                for n in full_notes {
                    let hay_hit = query.is_empty()
                        || n.title.to_lowercase().contains(&query)
                        || n.content.to_lowercase().contains(&query)
                        || n.tags.iter().any(|t| t.to_lowercase().contains(&query));
                    if hay_hit {
                        let mut v = json!({
                            "id": n.id,
                            "url": format!("{}/note/{}", client.config.normalized_url(), n.id),
                            "title": n.title,
                            "folder_id": n.folder_id,
                            "folder_path": n.folder_id.as_deref().and_then(|fid| folder_map.get(fid)),
                            "tags": n.tags,
                            "excerpt": n.excerpt,
                            "pinned": n.pinned,
                            "version": n.version,
                            "updated_at": n.updated_at,
                            "deleted_at": n.deleted_at,
                        });
                        if include_content {
                            v["content"] = Value::String(n.content);
                        }
                        results.push(v);
                        if results.len() >= limit {
                            break;
                        }
                    }
                }
            } else {
                for n in candidates {
                    let hit = query.is_empty()
                        || n.title.to_lowercase().contains(&query)
                        || n.excerpt.to_lowercase().contains(&query)
                        || n.tags.iter().any(|t| t.to_lowercase().contains(&query));
                    if hit {
                        results.push(note_meta_view(
                            n,
                            &folder_map,
                            &client.config.normalized_url(),
                        ));
                        if results.len() >= limit {
                            break;
                        }
                    }
                }
            }

            Ok(json!({ "query": query, "total": results.len(), "notes": results }))
        }
        "get_note" => {
            let id = req_str(args, "id")?;
            let note = client.get_note(id).await?;
            let boot = client.bootstrap().await?;
            let folder_map = folder_paths(&boot.folders);
            let backlinks = find_backlinks(&boot.notes, &note.id, &note.title);
            let tasks = parse_tasks(&note.content);
            Ok(json!({
                "id": note.id,
                "url": format!("{}/note/{}", client.config.normalized_url(), note.id),
                "title": note.title,
                "content": note.content,
                "tags": note.tags,
                "folder_id": note.folder_id,
                "folder_path": note.folder_id.as_deref().and_then(|fid| folder_map.get(fid)),
                "pinned": note.pinned,
                "version": note.version,
                "created_at": note.created_at,
                "updated_at": note.updated_at,
                "deleted_at": note.deleted_at,
                "info": note.info,
                "links": note.links,
                "backlinks": backlinks,
                "tasks": tasks,
            }))
        }
        "create_note" => {
            let title = args.get("title").and_then(Value::as_str).unwrap_or("");
            let content = args.get("content").and_then(Value::as_str).unwrap_or("");
            let tags = str_array(args, "tags");
            let folder_id = args.get("folder_id").and_then(Value::as_str);
            let pinned = args.get("pinned").and_then(Value::as_bool).unwrap_or(false);
            let id = args.get("id").and_then(Value::as_str);
            let meta = client
                .create_note(id, title, content, &tags, folder_id, pinned)
                .await?;
            Ok(json!({
                "id": meta.id,
                "url": format!("{}/note/{}", client.config.normalized_url(), meta.id),
                "title": meta.title,
                "tags": meta.tags,
                "folder_id": meta.folder_id,
                "pinned": meta.pinned,
                "version": meta.version,
                "updated_at": meta.updated_at,
            }))
        }
        "update_note" => {
            let id = req_str(args, "id")?;
            let mode = args
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("replace");
            let incoming_content = args.get("content").and_then(Value::as_str);
            let find = args.get("find").and_then(Value::as_str);
            let replace = args.get("replace").and_then(Value::as_str);
            let replace_all = args
                .get("replace_all")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let title = args.get("title").and_then(Value::as_str);
            let tags_opt = args.get("tags").map(|_| str_array(args, "tags"));
            let folder_opt = args.get("folder_id").map(|v| v.as_str());
            let pinned = args.get("pinned").and_then(Value::as_bool);
            let base_version = args.get("base_version").and_then(Value::as_i64);

            let (next_content, effective_version) = match mode {
                "replace" => (incoming_content.map(str::to_string), base_version),
                "append" | "prepend" | "patch" => {
                    let existing = client.get_note(id).await?;
                    let next = match mode {
                        "append" => {
                            let c = incoming_content
                                .ok_or_else(|| "mode 'append' requires content".to_string())?;
                            if existing.content.is_empty() {
                                c.to_string()
                            } else {
                                format!("{}\n{}", existing.content.trim_end_matches('\n'), c)
                            }
                        }
                        "prepend" => {
                            let c = incoming_content
                                .ok_or_else(|| "mode 'prepend' requires content".to_string())?;
                            if existing.content.is_empty() {
                                c.to_string()
                            } else {
                                format!("{}\n{}", c, existing.content.trim_start_matches('\n'))
                            }
                        }
                        _ => {
                            let f = find.ok_or_else(|| "mode 'patch' requires find".to_string())?;
                            let r = replace
                                .ok_or_else(|| "mode 'patch' requires replace".to_string())?;
                            if !existing.content.contains(f) {
                                return Err(format!("Text not found in note '{id}'"));
                            }
                            if replace_all {
                                existing.content.replace(f, r)
                            } else {
                                existing.content.replacen(f, r, 1)
                            }
                        }
                    };
                    (Some(next), base_version.or(Some(existing.version)))
                }
                other => {
                    return Err(format!(
                        "Unknown mode '{other}' (expected replace|append|prepend|patch)"
                    ))
                }
            };

            let meta = client
                .update_note_patch(
                    id,
                    title,
                    next_content.as_deref(),
                    tags_opt.as_deref(),
                    folder_opt,
                    pinned,
                    effective_version,
                )
                .await?;
            Ok(json!({
                "id": meta.id,
                "url": format!("{}/note/{}", client.config.normalized_url(), meta.id),
                "title": meta.title,
                "tags": meta.tags,
                "folder_id": meta.folder_id,
                "pinned": meta.pinned,
                "version": meta.version,
                "updated_at": meta.updated_at,
            }))
        }
        "trash_note" => {
            let id = req_str(args, "id")?;
            let meta = client.trash_note(id).await?;
            Ok(json!({ "id": meta.id, "deleted_at": meta.deleted_at, "trashed": true }))
        }
        "restore_note" => {
            let id = req_str(args, "id")?;
            let meta = client.restore_note(id).await?;
            Ok(json!({ "id": meta.id, "deleted_at": meta.deleted_at, "restored": true }))
        }
        "delete_note" => {
            let id = req_str(args, "id")?;
            client.delete_note(id).await
        }
        "empty_trash" => client.empty_trash().await,
        "list_versions" => {
            let id = req_str(args, "id")?;
            let versions = client.list_versions(id).await?;
            Ok(json!({ "note_id": id, "versions": versions }))
        }
        "get_version" => {
            let note_id = req_str(args, "note_id")?;
            let version_id = args
                .get("version_id")
                .and_then(Value::as_i64)
                .ok_or_else(|| "Missing required integer parameter 'version_id'".to_string())?;
            client.get_version(version_id, note_id).await
        }
        "get_backlinks" => {
            let id = req_str(args, "id")?;
            let boot = client.bootstrap().await?;
            let target = boot
                .notes
                .iter()
                .find(|n| n.id == id)
                .ok_or_else(|| format!("Note '{id}' not found"))?;
            let backlinks = find_backlinks(&boot.notes, &target.id, &target.title);
            Ok(json!({ "id": id, "title": target.title, "backlinks": backlinks }))
        }
        "list_folders" => {
            let boot = client.bootstrap().await?;
            let paths = folder_paths(&boot.folders);
            let list: Vec<Value> = boot
                .folders
                .iter()
                .map(|f| {
                    let count = boot
                        .notes
                        .iter()
                        .filter(|n| n.deleted_at.is_none() && n.folder_id.as_deref() == Some(&f.id))
                        .count();
                    json!({
                        "id": f.id,
                        "name": f.name,
                        "parent_id": f.parent_id,
                        "path": paths.get(&f.id),
                        "sort": f.sort,
                        "note_count": count,
                        "updated_at": f.updated_at,
                    })
                })
                .collect();
            Ok(json!({ "folders": list }))
        }
        "create_folder" => {
            let name = req_str(args, "name")?;
            let parent_id = args.get("parent_id").and_then(Value::as_str);
            let sort = args.get("sort").and_then(Value::as_i64);
            let f = client.create_folder(name, parent_id, sort).await?;
            serde_json::to_value(f).map_err(|e| e.to_string())
        }
        "update_folder" => {
            let id = req_str(args, "id")?;
            let name = args.get("name").and_then(Value::as_str);
            let parent_id = args.get("parent_id").map(|v| v.as_str());
            let sort = args.get("sort").and_then(Value::as_i64);
            let f = client.update_folder(id, name, parent_id, sort).await?;
            serde_json::to_value(f).map_err(|e| e.to_string())
        }
        "delete_folder" => {
            let id = req_str(args, "id")?;
            client.delete_folder(id).await
        }
        "list_tags" => {
            let include_trashed = args
                .get("include_trashed")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let boot = client.bootstrap().await?;
            Ok(json!({ "tags": compute_tags(&boot.notes, include_trashed) }))
        }
        "rename_or_delete_tag" => {
            let old_tag = req_str(args, "old_tag")?
                .trim()
                .trim_start_matches('#')
                .to_lowercase();
            let new_tag = args
                .get("new_tag")
                .and_then(Value::as_str)
                .map(|s| s.trim().trim_start_matches('#').to_lowercase())
                .filter(|s| !s.is_empty());
            let boot = client.bootstrap().await?;
            let mut updated = Vec::new();
            for n in &boot.notes {
                if n.tags.iter().any(|t| t.to_lowercase() == old_tag) {
                    let mut next_tags: Vec<String> = n
                        .tags
                        .iter()
                        .filter_map(|t| {
                            if t.to_lowercase() == old_tag {
                                new_tag.clone()
                            } else {
                                Some(t.clone())
                            }
                        })
                        .collect();
                    next_tags = clean_tags(&next_tags);
                    client
                        .update_note_patch(
                            &n.id,
                            None,
                            None,
                            Some(&next_tags),
                            None,
                            None,
                            Some(n.version),
                        )
                        .await?;
                    updated.push(n.id.clone());
                }
            }
            Ok(json!({
                "old_tag": old_tag,
                "new_tag": new_tag,
                "updated_count": updated.len(),
                "updated_notes": updated,
            }))
        }
        "search_tasks" => {
            let completed = args.get("completed").and_then(Value::as_bool);
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let note_id = args.get("note_id").and_then(Value::as_str);
            let boot = client.bootstrap().await?;
            let ids: Vec<String> = boot
                .notes
                .iter()
                .filter(|n| {
                    n.deleted_at.is_none()
                        && match note_id {
                            Some(target) => n.id == target,
                            None => n.info.get("t").is_some(),
                        }
                })
                .map(|n| n.id.clone())
                .collect();
            let notes = client.raw_notes_batch(&ids).await?;
            let mut tasks = Vec::new();
            for n in notes {
                for t in parse_tasks(&n.content) {
                    if let Some(done) = completed {
                        if t.completed != done {
                            continue;
                        }
                    }
                    if !query.is_empty() && !t.text.to_lowercase().contains(&query) {
                        continue;
                    }
                    tasks.push(json!({
                        "note_id": n.id,
                        "note_title": n.title,
                        "index": t.index,
                        "line": t.line,
                        "completed": t.completed,
                        "text": t.text,
                    }));
                }
            }
            Ok(json!({ "total": tasks.len(), "tasks": tasks }))
        }
        "manage_task" => {
            let note_id = req_str(args, "note_id")?;
            let action = req_str(args, "action")?;
            let note = client.get_note(note_id).await?;
            let next_content = match action {
                "add" => {
                    let text = req_str(args, "text")?;
                    let completed = args
                        .get("completed")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let section = args.get("section").and_then(Value::as_str);
                    append_task(&note.content, text, completed, section)
                }
                "toggle" | "complete" | "reopen" | "edit" | "delete" => {
                    let tasks = parse_tasks(&note.content);
                    let task = if let Some(idx) = args.get("task_index").and_then(Value::as_u64) {
                        tasks
                            .get(idx as usize)
                            .ok_or_else(|| format!("task_index {idx} out of range"))?
                    } else if let Some(mt) = args.get("match_text").and_then(Value::as_str) {
                        let needle = mt.to_lowercase();
                        tasks
                            .iter()
                            .find(|t| t.text.to_lowercase().contains(&needle))
                            .ok_or_else(|| format!("No task matching '{mt}'"))?
                    } else {
                        return Err("Specify task_index or match_text".to_string());
                    };
                    match action {
                        "toggle" => {
                            update_task_line(&note.content, task.line, Some(!task.completed), None)?
                        }
                        "complete" => update_task_line(&note.content, task.line, Some(true), None)?,
                        "reopen" => update_task_line(&note.content, task.line, Some(false), None)?,
                        "edit" => {
                            let new_text = req_str(args, "text")?;
                            update_task_line(&note.content, task.line, None, Some(new_text))?
                        }
                        "delete" => delete_task_line(&note.content, task.line)?,
                        _ => unreachable!(),
                    }
                }
                other => return Err(format!("Unknown action '{other}'")),
            };
            let meta = client
                .update_note_patch(
                    note_id,
                    None,
                    Some(&next_content),
                    None,
                    None,
                    None,
                    Some(note.version),
                )
                .await?;
            Ok(json!({
                "note_id": note_id,
                "action": action,
                "version": meta.version,
                "tasks": parse_tasks(&next_content),
            }))
        }
        "list_files" => {
            let files = client.list_files().await?;
            Ok(json!({ "total": files.len(), "files": files }))
        }
        "delete_file" => {
            let id = req_str(args, "id")?;
            client.delete_file(id).await
        }
        "get_settings" => client.get_settings().await,
        "update_settings" => {
            let data = args
                .get("settings")
                .ok_or_else(|| "Missing 'settings' object".to_string())?;
            client.update_settings(data).await
        }
        other => Err(format!("Unknown tool: {other}")),
    }
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("Missing required string parameter '{key}'"))
}

fn str_array(args: &Value, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn folder_paths(folders: &[DecryptedFolder]) -> HashMap<String, String> {
    let by_id: HashMap<&str, &DecryptedFolder> =
        folders.iter().map(|f| (f.id.as_str(), f)).collect();
    let mut out = HashMap::new();
    for f in folders {
        let mut parts = vec![f.name.as_str()];
        let mut cur = f.parent_id.as_deref();
        let mut depth = 0;
        while let Some(pid) = cur {
            if depth > 32 {
                break;
            }
            if let Some(parent) = by_id.get(pid) {
                parts.push(parent.name.as_str());
                cur = parent.parent_id.as_deref();
                depth += 1;
            } else {
                break;
            }
        }
        parts.reverse();
        out.insert(f.id.clone(), parts.join("/"));
    }
    out
}

fn compute_tags(notes: &[DecryptedNoteMeta], include_trashed: bool) -> Vec<Value> {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for n in notes {
        if !include_trashed && n.deleted_at.is_some() {
            continue;
        }
        for t in &n.tags {
            *counts.entry(t.clone()).or_insert(0) += 1;
        }
    }
    let mut items: Vec<(String, usize)> = counts.into_iter().collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items
        .into_iter()
        .map(|(tag, count)| json!({ "tag": tag, "count": count }))
        .collect()
}

fn find_backlinks(notes: &[DecryptedNoteMeta], target_id: &str, target_title: &str) -> Vec<Value> {
    let lower_title = target_title.trim().to_lowercase();
    notes
        .iter()
        .filter(|n| {
            if n.id == target_id || n.deleted_at.is_some() {
                return false;
            }
            let by_id = n
                .links
                .get("n")
                .and_then(Value::as_array)
                .map(|a| a.iter().any(|v| v.as_str() == Some(target_id)))
                .unwrap_or(false);
            let by_title = !lower_title.is_empty()
                && n.links
                    .get("w")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().any(|v| v.as_str() == Some(lower_title.as_str())))
                    .unwrap_or(false);
            by_id || by_title
        })
        .map(|n| json!({ "id": n.id, "title": n.title, "updated_at": n.updated_at }))
        .collect()
}

fn sort_notes(notes: &mut [&DecryptedNoteMeta], sort: &str) {
    notes.sort_by(|a, b| {
        b.pinned.cmp(&a.pinned).then_with(|| match sort {
            "updated_asc" => a.updated_at.cmp(&b.updated_at),
            "created_desc" => b.created_at.cmp(&a.created_at),
            "created_asc" => a.created_at.cmp(&b.created_at),
            "title_asc" => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
            "title_desc" => b.title.to_lowercase().cmp(&a.title.to_lowercase()),
            _ => b.updated_at.cmp(&a.updated_at),
        })
    });
}

fn note_meta_view(
    n: &DecryptedNoteMeta,
    folder_map: &HashMap<String, String>,
    base_url: &str,
) -> Value {
    json!({
        "id": n.id,
        "url": format!("{base_url}/note/{}", n.id),
        "title": n.title,
        "tags": n.tags,
        "excerpt": n.excerpt,
        "folder_id": n.folder_id,
        "folder_path": n.folder_id.as_deref().and_then(|fid| folder_map.get(fid)),
        "pinned": n.pinned,
        "version": n.version,
        "info": n.info,
        "created_at": n.created_at,
        "updated_at": n.updated_at,
        "deleted_at": n.deleted_at,
    })
}

fn tool_annotations(read_only: bool, destructive: bool, idempotent: bool) -> Value {
    json!({
        "readOnlyHint": read_only,
        "destructiveHint": destructive,
        "idempotentHint": idempotent,
        "openWorldHint": false
    })
}

pub fn tool_definitions() -> Value {
    let ro = tool_annotations(true, false, true);
    let create = tool_annotations(false, false, false);
    let soft_idem = tool_annotations(false, false, true);
    let mutate = tool_annotations(false, true, false);
    let destruct_idem = tool_annotations(false, true, true);

    json!([
        {
            "name": "get_stats",
            "description": "Get Lumen vault statistics (note counts, trash, chars, files, drawings).",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": ro
        },
        {
            "name": "list_notes",
            "description": "List decrypted Lumen notes with optional folder, tag, pinned, and trash filters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder_id": { "type": "string", "description": "Filter by folder ID (or 'root' for top-level)." },
                    "tag": { "type": "string", "description": "Filter by tag name." },
                    "pinned": { "type": "boolean", "description": "Filter by pinned status." },
                    "include_trashed": { "type": "boolean", "description": "Include trashed notes." },
                    "only_trashed": { "type": "boolean", "description": "Return only trashed notes." },
                    "sort": { "type": "string", "enum": ["updated_desc", "updated_asc", "created_desc", "created_asc", "title_asc", "title_desc"] },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 500 },
                    "offset": { "type": "integer", "minimum": 0 }
                }
            },
            "annotations": ro
        },
        {
            "name": "search_notes",
            "description": "Search decrypted Lumen notes by title, full content, and tags.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search substring." },
                    "tag": { "type": "string" },
                    "folder_id": { "type": "string" },
                    "include_trashed": { "type": "boolean" },
                    "search_content": { "type": "boolean", "description": "Decrypt full note bodies when searching (default true)." },
                    "include_content": { "type": "boolean", "description": "Include full note body in each result." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 }
                }
            },
            "annotations": ro
        },
        {
            "name": "get_note",
            "description": "Get a full decrypted Lumen note including links, backlinks, tasks, and folder path.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            },
            "annotations": ro
        },
        {
            "name": "create_note",
            "description": "Create a new end-to-end encrypted Lumen note.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": { "type": "string" },
                    "content": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "folder_id": { "type": "string" },
                    "pinned": { "type": "boolean" },
                    "id": { "type": "string", "description": "Optional explicit note ID." }
                },
                "required": ["title"]
            },
            "annotations": create
        },
        {
            "name": "update_note",
            "description": "Update an existing E2EE Lumen note via replace, append, prepend, or exact find/replace patch.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "mode": { "type": "string", "enum": ["replace", "append", "prepend", "patch"] },
                    "title": { "type": "string" },
                    "content": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" } },
                    "folder_id": { "type": ["string", "null"] },
                    "pinned": { "type": "boolean" },
                    "find": { "type": "string" },
                    "replace": { "type": "string" },
                    "replace_all": { "type": "boolean" },
                    "base_version": { "type": "integer" }
                },
                "required": ["id"]
            },
            "annotations": mutate
        },
        {
            "name": "trash_note",
            "description": "Move a note to the trash.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            },
            "annotations": soft_idem
        },
        {
            "name": "restore_note",
            "description": "Restore a note from the trash.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            },
            "annotations": soft_idem
        },
        {
            "name": "delete_note",
            "description": "Permanently delete a note.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            },
            "annotations": destruct_idem
        },
        {
            "name": "empty_trash",
            "description": "Permanently delete all trashed notes.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": destruct_idem
        },
        {
            "name": "list_versions",
            "description": "List encrypted history snapshots for a note.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            },
            "annotations": ro
        },
        {
            "name": "get_version",
            "description": "Decrypt and fetch a specific note history snapshot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note_id": { "type": "string" },
                    "version_id": { "type": "integer" }
                },
                "required": ["note_id", "version_id"]
            },
            "annotations": ro
        },
        {
            "name": "get_backlinks",
            "description": "Find notes linking to the given note via /note/<id> or [[Title]].",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            },
            "annotations": ro
        },
        {
            "name": "list_folders",
            "description": "List all decrypted folders with hierarchy paths and note counts.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": ro
        },
        {
            "name": "create_folder",
            "description": "Create a new encrypted folder.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "parent_id": { "type": "string" },
                    "sort": { "type": "integer" }
                },
                "required": ["name"]
            },
            "annotations": create
        },
        {
            "name": "update_folder",
            "description": "Rename, move, or reorder an encrypted folder.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": { "type": "string" },
                    "name": { "type": "string" },
                    "parent_id": { "type": ["string", "null"] },
                    "sort": { "type": "integer" }
                },
                "required": ["id"]
            },
            "annotations": soft_idem
        },
        {
            "name": "delete_folder",
            "description": "Delete a folder (moves its notes to trash).",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            },
            "annotations": destruct_idem
        },
        {
            "name": "list_tags",
            "description": "List all tags with note counts.",
            "inputSchema": {
                "type": "object",
                "properties": { "include_trashed": { "type": "boolean" } }
            },
            "annotations": ro
        },
        {
            "name": "rename_or_delete_tag",
            "description": "Rename (or delete if new_tag omitted) a tag across all notes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "old_tag": { "type": "string" },
                    "new_tag": { "type": "string" }
                },
                "required": ["old_tag"]
            },
            "annotations": destruct_idem
        },
        {
            "name": "search_tasks",
            "description": "Search markdown checkbox tasks across active Lumen notes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "completed": { "type": "boolean" },
                    "query": { "type": "string" },
                    "note_id": { "type": "string" }
                }
            },
            "annotations": ro
        },
        {
            "name": "manage_task",
            "description": "Add, toggle, complete, reopen, edit, or delete a markdown task inside a note.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "note_id": { "type": "string" },
                    "action": { "type": "string", "enum": ["add", "toggle", "complete", "reopen", "edit", "delete"] },
                    "text": { "type": "string" },
                    "completed": { "type": "boolean" },
                    "section": { "type": "string" },
                    "task_index": { "type": "integer", "minimum": 0 },
                    "match_text": { "type": "string" }
                },
                "required": ["note_id", "action"]
            },
            "annotations": mutate
        },
        {
            "name": "list_files",
            "description": "List encrypted uploaded files with decrypted filenames and MIME types.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": ro
        },
        {
            "name": "delete_file",
            "description": "Permanently delete an uploaded file by ID.",
            "inputSchema": {
                "type": "object",
                "properties": { "id": { "type": "string" } },
                "required": ["id"]
            },
            "annotations": destruct_idem
        },
        {
            "name": "get_settings",
            "description": "Get decrypted Lumen user settings.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": ro
        },
        {
            "name": "update_settings",
            "description": "Update encrypted Lumen user settings.",
            "inputSchema": {
                "type": "object",
                "properties": { "settings": { "type": "object" } },
                "required": ["settings"]
            },
            "annotations": destruct_idem
        }
    ])
}
