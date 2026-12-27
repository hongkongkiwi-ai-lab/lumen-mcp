//! Async Lumen HTTP + E2EE client.

use crate::config::Config;
use crate::crypto::{
    body_label, file_meta_label, folder_label, is_ciphertext, preview_label, title_label,
    KeyringData, MasterKeys, SETTINGS_LABEL,
};
use crate::http::{build_http_client, http_request_with_client, HttpResponse};
use crate::notes::{clean_tags, clean_title, new_id};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Debug, Clone, Deserialize)]
struct KeyringEnvelope {
    keyring: Option<StoredKeyring>,
}

#[derive(Debug, Clone, Deserialize)]
struct StoredKeyring {
    id: i64,
    #[allow(dead_code)]
    created_at: i64,
    data: KeyringData,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecryptedFolder {
    pub id: String,
    pub parent_id: Option<String>,
    pub name: String,
    pub sort: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub enc: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecryptedNoteMeta {
    pub id: String,
    pub folder_id: Option<String>,
    pub title: String,
    pub tags: Vec<String>,
    pub excerpt: String,
    pub info: Value,
    pub links: Value,
    pub pinned: bool,
    pub version: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub deleted_at: Option<i64>,
    pub enc: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecryptedNote {
    pub id: String,
    pub folder_id: Option<String>,
    pub title: String,
    pub content: String,
    pub tags: Vec<String>,
    pub excerpt: String,
    pub info: Value,
    pub links: Value,
    pub pinned: bool,
    pub version: i64,
    pub created_at: i64,
    pub updated_at: i64,
    pub deleted_at: Option<i64>,
    pub enc: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BootstrapData {
    pub me: Value,
    pub folders: Vec<DecryptedFolder>,
    pub notes: Vec<DecryptedNoteMeta>,
    pub settings: Option<Value>,
    pub last_backup: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DecryptedFileInfo {
    pub id: String,
    pub name: String,
    pub mime: String,
    pub size: i64,
    pub created_at: Option<i64>,
    pub enc: bool,
}

pub struct LumenClient {
    pub config: Config,
    pub keys: Option<MasterKeys>,
    http_client: Result<reqwest::Client, String>,
}

impl LumenClient {
    pub fn new(config: Config) -> Self {
        let http_client = build_http_client(config.upstream_proxy_url.as_deref());
        Self {
            config,
            keys: None,
            http_client,
        }
    }

    pub fn try_new(config: Config) -> Result<Self, String> {
        config.validate_transport_security()?;
        let http_client = build_http_client(config.upstream_proxy_url.as_deref())?;
        Ok(Self {
            config,
            keys: None,
            http_client: Ok(http_client),
        })
    }

    pub fn with_cached_keys(config: Config, keys: Option<MasterKeys>) -> Self {
        let http_client = build_http_client(config.upstream_proxy_url.as_deref());
        Self {
            config,
            keys,
            http_client,
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{}", self.config.normalized_url(), path)
    }

    fn base_headers(&self, json_body: bool) -> Vec<(String, String)> {
        let mut h = self.config.auth_headers();
        h.push(("Accept".to_string(), "application/json".to_string()));
        h.push(("User-Agent".to_string(), "lumen-mcp/0.1.0".to_string()));
        if json_body {
            h.push(("Content-Type".to_string(), "application/json".to_string()));
        }
        h
    }

    async fn request_json(
        &self,
        method: &str,
        path: &str,
        body: Option<&Value>,
    ) -> Result<Value, String> {
        self.config.validate_transport_security()?;
        let client = self.http_client.as_ref().map_err(Clone::clone)?;
        let url = self.url(path);
        let serialized = body.map(|v| serde_json::to_string(v).unwrap_or_default());
        let headers = self.base_headers(serialized.is_some());
        let res =
            http_request_with_client(client, method, &url, &headers, serialized.as_deref()).await?;
        parse_api_response(res)
    }

    pub async fn ensure_keys(&mut self) -> Result<&MasterKeys, String> {
        if self.keys.is_none() {
            let val = self.request_json("GET", "/api/keyring", None).await?;
            let env: KeyringEnvelope = serde_json::from_value(val)
                .map_err(|e| format!("Invalid keyring response: {e}"))?;
            let stored = env
                .keyring
                .ok_or_else(|| "Lumen server has no E2EE keyring initialized yet.".to_string())?;
            let _ = stored.id;
            let master = MasterKeys::from_keyring(
                &stored.data,
                self.config.recovery_key.as_deref(),
                self.config.passphrase.as_deref(),
            )?;
            self.keys = Some(master);
        }
        Ok(self.keys.as_ref().expect("keys initialized"))
    }

    pub async fn get_stats(&mut self) -> Result<Value, String> {
        self.request_json("GET", "/api/stats", None).await
    }

    pub async fn bootstrap(&mut self) -> Result<BootstrapData, String> {
        let keys = self.ensure_keys().await?.clone();
        let raw = self.request_json("GET", "/api/bootstrap", None).await?;

        let me = raw.get("me").cloned().unwrap_or(Value::Null);
        let last_backup = raw.get("lastBackup").and_then(Value::as_i64);

        let folders = raw
            .get("folders")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().map(|f| open_folder(&keys, f)).collect())
            .unwrap_or_default();

        let notes = raw
            .get("notes")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().map(|n| open_note_meta(&keys, n)).collect())
            .unwrap_or_default();

        let settings = raw.get("settings").and_then(|s| {
            let enc = s.get("enc").and_then(Value::as_bool).unwrap_or(false);
            let data = s.get("data").and_then(Value::as_str)?;
            if enc && is_ciphertext(data) {
                let pt = keys.open_small(Some(data), SETTINGS_LABEL)?;
                serde_json::from_str(&pt).ok()
            } else {
                serde_json::from_str(data).ok()
            }
        });

        Ok(BootstrapData {
            me,
            folders,
            notes,
            settings,
            last_backup,
        })
    }

    pub async fn get_note(&mut self, id: &str) -> Result<DecryptedNote, String> {
        let keys = self.ensure_keys().await?.clone();
        let raw = self
            .request_json("GET", &format!("/api/notes/{}", encode_seg(id)), None)
            .await?;
        open_note(&keys, &raw)
    }

    pub async fn raw_notes_batch(&mut self, ids: &[String]) -> Result<Vec<DecryptedNote>, String> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let keys = self.ensure_keys().await?.clone();
        let mut out = Vec::new();
        for chunk in ids.chunks(90) {
            let body = json!({ "ids": chunk });
            let raw = self
                .request_json("POST", "/api/notes/batch", Some(&body))
                .await?;
            if let Some(arr) = raw.get("notes").and_then(Value::as_array) {
                for n in arr {
                    if let Ok(opened) = open_note(&keys, n) {
                        out.push(opened);
                    }
                }
            }
        }
        Ok(out)
    }

    pub async fn create_note(
        &mut self,
        id: Option<&str>,
        title: &str,
        content: &str,
        tags: &[String],
        folder_id: Option<&str>,
        pinned: bool,
    ) -> Result<DecryptedNoteMeta, String> {
        let keys = self.ensure_keys().await?.clone();
        let note_id = match id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(s) => s.to_string(),
            None => new_id(16)?,
        };
        let cleaned_title = clean_title(title);
        let cleaned_tags = clean_tags(tags);
        let enc_content = keys.encrypt_text(content, &body_label(&note_id))?;
        let enc_title = keys.seal_small(&cleaned_title, &title_label(&note_id))?;
        let enc_tags = keys.seal_tags(&cleaned_tags, &note_id)?;
        let enc_preview = keys.seal_preview(content, &note_id)?;

        let mut payload = json!({
            "id": note_id,
            "enc": true,
            "content": enc_content,
            "sealed": {
                "t": enc_title,
                "g": enc_tags,
                "p": enc_preview,
            },
            "pinned": pinned,
        });
        if let Some(fid) = folder_id {
            payload["folder_id"] = Value::String(fid.to_string());
        }

        let raw = self
            .request_json("POST", "/api/notes", Some(&payload))
            .await?;
        Ok(open_note_meta(&keys, &raw))
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn update_note_patch(
        &mut self,
        id: &str,
        title: Option<&str>,
        content: Option<&str>,
        tags: Option<&[String]>,
        folder_id: Option<Option<&str>>,
        pinned: Option<bool>,
        base_version: Option<i64>,
    ) -> Result<DecryptedNoteMeta, String> {
        let keys = self.ensure_keys().await?.clone();
        let mut payload = json!({ "enc": true });
        let mut sealed = serde_json::Map::new();

        if let Some(c) = content {
            payload["content"] = Value::String(keys.encrypt_text(c, &body_label(id))?);
            sealed.insert("p".to_string(), Value::String(keys.seal_preview(c, id)?));
        }
        if let Some(t) = title {
            let ct = clean_title(t);
            sealed.insert(
                "t".to_string(),
                Value::String(keys.seal_small(&ct, &title_label(id))?),
            );
        }
        if let Some(tg) = tags {
            let ctg = clean_tags(tg);
            sealed.insert("g".to_string(), Value::String(keys.seal_tags(&ctg, id)?));
        }
        if !sealed.is_empty() {
            payload["sealed"] = Value::Object(sealed);
        }
        if let Some(fid) = folder_id {
            payload["folder_id"] = match fid {
                Some(s) => Value::String(s.to_string()),
                None => Value::Null,
            };
        }
        if let Some(p) = pinned {
            payload["pinned"] = Value::Bool(p);
        }
        if let Some(v) = base_version {
            payload["baseVersion"] = json!(v);
        }

        let raw = self
            .request_json(
                "PATCH",
                &format!("/api/notes/{}", encode_seg(id)),
                Some(&payload),
            )
            .await?;
        Ok(open_note_meta(&keys, &raw))
    }

    pub async fn trash_note(&mut self, id: &str) -> Result<DecryptedNoteMeta, String> {
        let keys = self.ensure_keys().await?.clone();
        let raw = self
            .request_json(
                "POST",
                &format!("/api/notes/{}/trash", encode_seg(id)),
                Some(&json!({})),
            )
            .await?;
        Ok(open_note_meta(&keys, &raw))
    }

    pub async fn restore_note(&mut self, id: &str) -> Result<DecryptedNoteMeta, String> {
        let keys = self.ensure_keys().await?.clone();
        let raw = self
            .request_json(
                "POST",
                &format!("/api/notes/{}/restore", encode_seg(id)),
                Some(&json!({})),
            )
            .await?;
        Ok(open_note_meta(&keys, &raw))
    }

    pub async fn delete_note(&mut self, id: &str) -> Result<Value, String> {
        self.request_json("DELETE", &format!("/api/notes/{}", encode_seg(id)), None)
            .await
    }

    pub async fn empty_trash(&mut self) -> Result<Value, String> {
        self.request_json("POST", "/api/trash/empty", Some(&json!({})))
            .await
    }

    pub async fn list_versions(&mut self, id: &str) -> Result<Vec<Value>, String> {
        let keys = self.ensure_keys().await?.clone();
        let raw = self
            .request_json(
                "GET",
                &format!("/api/notes/{}/versions", encode_seg(id)),
                None,
            )
            .await?;
        let versions = raw
            .get("versions")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|v| {
                        let enc = v.get("enc").and_then(Value::as_bool).unwrap_or(false);
                        let title = if enc {
                            let s = v
                                .get("sealed")
                                .and_then(|x| x.get("t"))
                                .and_then(Value::as_str);
                            keys.open_small(s, &title_label(id))
                                .unwrap_or_else(|| "Unreadable title".to_string())
                        } else {
                            v.get("title")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string()
                        };
                        json!({
                            "id": v.get("id"),
                            "note_id": v.get("note_id"),
                            "title": title,
                            "created_at": v.get("created_at"),
                            "size": v.get("size"),
                            "enc": enc,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(versions)
    }

    pub async fn get_version(&mut self, vid: i64, note_id: &str) -> Result<Value, String> {
        let keys = self.ensure_keys().await?.clone();
        let raw = self
            .request_json("GET", &format!("/api/versions/{vid}"), None)
            .await?;
        let actual_note_id = raw.get("note_id").and_then(Value::as_str).unwrap_or("");
        if actual_note_id != note_id {
            return Err("Version does not belong to the specified note_id".to_string());
        }
        let enc = raw.get("enc").and_then(Value::as_bool).unwrap_or(false);
        let content = raw.get("content").and_then(Value::as_str).unwrap_or("");
        let (title, body) = if enc {
            let t_ct = raw
                .get("sealed")
                .and_then(|x| x.get("t"))
                .and_then(Value::as_str);
            let t = keys
                .open_small(t_ct, &title_label(note_id))
                .unwrap_or_else(|| "Unreadable title".to_string());
            let b = keys.decrypt_text(content, &body_label(note_id))?;
            (t, b)
        } else {
            (
                raw.get("title")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                content.to_string(),
            )
        };
        Ok(json!({
            "id": raw.get("id"),
            "note_id": note_id,
            "title": title,
            "content": body,
            "created_at": raw.get("created_at"),
            "enc": enc,
        }))
    }

    pub async fn create_folder(
        &mut self,
        name: &str,
        parent_id: Option<&str>,
        sort: Option<i64>,
    ) -> Result<DecryptedFolder, String> {
        let keys = self.ensure_keys().await?.clone();
        let id = new_id(16)?;
        let sealed = keys.seal_small(name.trim(), &folder_label(&id))?;
        let payload = json!({
            "id": id,
            "enc": true,
            "sealed": sealed,
            "parent_id": parent_id,
            "sort": sort.unwrap_or(0),
        });
        let raw = self
            .request_json("POST", "/api/folders", Some(&payload))
            .await?;
        Ok(open_folder(&keys, &raw))
    }

    pub async fn update_folder(
        &mut self,
        id: &str,
        name: Option<&str>,
        parent_id: Option<Option<&str>>,
        sort: Option<i64>,
    ) -> Result<DecryptedFolder, String> {
        let keys = self.ensure_keys().await?.clone();
        let mut payload = json!({ "enc": true });
        if let Some(n) = name {
            payload["sealed"] = Value::String(keys.seal_small(n.trim(), &folder_label(id))?);
        }
        if let Some(pid) = parent_id {
            payload["parent_id"] = match pid {
                Some(s) => Value::String(s.to_string()),
                None => Value::Null,
            };
        }
        if let Some(s) = sort {
            payload["sort"] = json!(s);
        }
        let raw = self
            .request_json(
                "PATCH",
                &format!("/api/folders/{}", encode_seg(id)),
                Some(&payload),
            )
            .await?;
        Ok(open_folder(&keys, &raw))
    }

    pub async fn delete_folder(&mut self, id: &str) -> Result<Value, String> {
        self.request_json("DELETE", &format!("/api/folders/{}", encode_seg(id)), None)
            .await
    }

    pub async fn list_files(&mut self) -> Result<Vec<DecryptedFileInfo>, String> {
        let keys = self.ensure_keys().await?.clone();
        let raw = self.request_json("GET", "/api/files", None).await?;
        let files = raw
            .get("files")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|f| {
                        let id = f
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let enc = f.get("enc").and_then(Value::as_bool).unwrap_or(false);
                        let (name, mime) = if enc {
                            let s = f.get("sealed").and_then(Value::as_str);
                            if let Some(pt) = keys.open_small(s, &file_meta_label(&id)) {
                                if let Ok(v) = serde_json::from_str::<Value>(&pt) {
                                    (
                                        v.get("name")
                                            .and_then(Value::as_str)
                                            .unwrap_or("Encrypted file")
                                            .to_string(),
                                        v.get("mime")
                                            .and_then(Value::as_str)
                                            .unwrap_or("application/octet-stream")
                                            .to_string(),
                                    )
                                } else {
                                    (
                                        "Encrypted file".to_string(),
                                        "application/octet-stream".to_string(),
                                    )
                                }
                            } else {
                                (
                                    "Encrypted file".to_string(),
                                    "application/octet-stream".to_string(),
                                )
                            }
                        } else {
                            (
                                f.get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                                f.get("mime")
                                    .and_then(Value::as_str)
                                    .unwrap_or("application/octet-stream")
                                    .to_string(),
                            )
                        };
                        DecryptedFileInfo {
                            id,
                            name,
                            mime,
                            size: f.get("size").and_then(Value::as_i64).unwrap_or(0),
                            created_at: f.get("created_at").and_then(Value::as_i64),
                            enc,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(files)
    }

    pub async fn delete_file(&mut self, id: &str) -> Result<Value, String> {
        self.request_json("DELETE", &format!("/api/files/{}", encode_seg(id)), None)
            .await
    }

    pub async fn get_settings(&mut self) -> Result<Value, String> {
        let keys = self.ensure_keys().await?.clone();
        let raw = self.request_json("GET", "/api/settings", None).await?;
        let settings = raw.get("settings").cloned().unwrap_or(Value::Null);
        let enc = settings
            .get("enc")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if let Some(data) = settings.get("data").and_then(Value::as_str) {
            if enc && is_ciphertext(data) {
                let pt = keys.decrypt_text(data, SETTINGS_LABEL)?;
                return serde_json::from_str(&pt)
                    .map_err(|e| format!("Invalid settings JSON: {e}"));
            }
            return serde_json::from_str(data).map_err(|e| format!("Invalid settings JSON: {e}"));
        }
        Ok(settings)
    }

    pub async fn update_settings(&mut self, data: &Value) -> Result<Value, String> {
        let keys = self.ensure_keys().await?.clone();
        let s = serde_json::to_string(data).map_err(|e| e.to_string())?;
        let sealed = keys.seal_small(&s, SETTINGS_LABEL)?;
        self.request_json(
            "PUT",
            "/api/settings",
            Some(&json!({ "enc": true, "data": sealed })),
        )
        .await
    }
}

fn parse_api_response(res: HttpResponse) -> Result<Value, String> {
    if (200..300).contains(&res.status) {
        if res.body.trim().is_empty() {
            return Ok(json!({ "ok": true }));
        }
        return serde_json::from_str(&res.body)
            .map_err(|e| format!("Invalid JSON from Lumen (status {}): {e}", res.status));
    }

    if res.status == 302 || res.status == 301 {
        let loc = res.header("location").unwrap_or("");
        return Err(format!(
            "Lumen redirected (HTTP {} -> {loc}). Configure Cloudflare Access auth (CF_ACCESS_CLIENT_ID/SECRET, CF_ACCESS_JWT, or CF_AUTHORIZATION).",
            res.status
        ));
    }

    let detail = serde_json::from_str::<Value>(&res.body)
        .ok()
        .and_then(|v| {
            v.get("message")
                .or_else(|| v.get("error"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            let trimmed = res.body.trim();
            if trimmed.len() > 240 {
                format!("{}...", &trimmed[..240])
            } else {
                trimmed.to_string()
            }
        });

    Err(format!("Lumen API error (HTTP {}): {detail}", res.status))
}

fn open_folder(keys: &MasterKeys, raw: &Value) -> DecryptedFolder {
    let id = raw
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let enc = raw.get("enc").and_then(Value::as_bool).unwrap_or(false);
    let name = if enc {
        let ct = raw.get("sealed").and_then(Value::as_str);
        keys.open_small(ct, &folder_label(&id))
            .unwrap_or_else(|| "Locked folder".to_string())
    } else {
        raw.get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    DecryptedFolder {
        id,
        parent_id: raw
            .get("parent_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        name,
        sort: raw.get("sort").and_then(Value::as_i64).unwrap_or(0),
        created_at: raw.get("created_at").and_then(Value::as_i64).unwrap_or(0),
        updated_at: raw.get("updated_at").and_then(Value::as_i64).unwrap_or(0),
        enc,
    }
}

fn open_note_meta(keys: &MasterKeys, raw: &Value) -> DecryptedNoteMeta {
    let id = raw
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let enc = raw.get("enc").and_then(Value::as_bool).unwrap_or(false);
    let (title, tags, excerpt, info, links) = if enc {
        let sealed = raw.get("sealed");
        let t_ct = sealed.and_then(|s| s.get("t")).and_then(Value::as_str);
        let g_ct = sealed.and_then(|s| s.get("g")).and_then(Value::as_str);
        let p_ct = sealed.and_then(|s| s.get("p")).and_then(Value::as_str);
        let title = keys
            .open_small(t_ct, &title_label(&id))
            .unwrap_or_else(|| "Unreadable title".to_string());
        let tags = keys.open_sealed_tags(g_ct, &id);
        let preview = keys.open_preview(p_ct, &id);
        let excerpt = preview
            .get("e")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let info = preview
            .get("i")
            .and_then(Value::as_str)
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_else(|| json!({}));
        let links = preview
            .get("l")
            .cloned()
            .unwrap_or_else(|| json!({ "n": [], "w": [] }));
        (title, tags, excerpt, info, links)
    } else {
        let title = raw
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let tags = raw
            .get("tags")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let excerpt = raw
            .get("excerpt")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let info = raw.get("info").cloned().unwrap_or_else(|| json!({}));
        (title, tags, excerpt, info, json!({ "n": [], "w": [] }))
    };

    DecryptedNoteMeta {
        id,
        folder_id: raw
            .get("folder_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        title,
        tags,
        excerpt,
        info,
        links,
        pinned: raw
            .get("pinned")
            .and_then(|v| v.as_bool().or_else(|| v.as_i64().map(|n| n != 0)))
            .unwrap_or(false),
        version: raw.get("version").and_then(Value::as_i64).unwrap_or(1),
        created_at: raw.get("created_at").and_then(Value::as_i64).unwrap_or(0),
        updated_at: raw.get("updated_at").and_then(Value::as_i64).unwrap_or(0),
        deleted_at: raw.get("deleted_at").and_then(Value::as_i64),
        enc,
    }
}

fn open_note(keys: &MasterKeys, raw: &Value) -> Result<DecryptedNote, String> {
    let meta = open_note_meta(keys, raw);
    let raw_content = raw.get("content").and_then(Value::as_str).unwrap_or("");
    let content = if meta.enc {
        keys.decrypt_text(raw_content, &body_label(&meta.id))?
    } else {
        raw_content.to_string()
    };
    let preview = if meta.enc {
        let p_ct = raw
            .get("sealed")
            .and_then(|s| s.get("p"))
            .and_then(Value::as_str);
        keys.open_preview(p_ct, &meta.id)
    } else {
        crate::notes::make_preview(&content)
    };
    let _ = preview_label;
    let links = preview
        .get("l")
        .cloned()
        .unwrap_or_else(|| crate::notes::make_links(&content));

    Ok(DecryptedNote {
        id: meta.id,
        folder_id: meta.folder_id,
        title: meta.title,
        content,
        tags: meta.tags,
        excerpt: meta.excerpt,
        info: meta.info,
        links,
        pinned: meta.pinned,
        version: meta.version,
        created_at: meta.created_at,
        updated_at: meta.updated_at,
        deleted_at: meta.deleted_at,
        enc: meta.enc,
    })
}

pub fn encode_seg(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
