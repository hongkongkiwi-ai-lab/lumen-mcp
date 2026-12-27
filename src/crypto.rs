//! Pure-Rust implementation of Lumen's exact E2EE format (AES-256-GCM + AAD, PBKDF2-HMAC-SHA256, Crockford base32 recovery key).

use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Key, Nonce,
};
use base64::{
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD},
    Engine as _,
};
use pbkdf2::pbkdf2_hmac;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use unicode_normalization::UnicodeNormalization;

pub const PREFIX: &str = "e1:";
pub const PASS_LABEL: &str = "lumen/1/keyring/pass";
pub const RECOVERY_LABEL: &str = "lumen/1/keyring/recovery";
pub const CHECK_LABEL: &str = "lumen/1/keyring/check";
pub const CHECK_TEXT: &str = "lumen-key-check";
pub const PREV_LABEL: &str = "lumen/1/keyring/prev";
pub const SETTINGS_LABEL: &str = "lumen/1/settings";
pub const MAX_CIPHER_LEN: usize = 1_800_000;
const B32: &[u8] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

pub fn title_label(id: &str) -> String {
    format!("lumen/1/note/{id}/title")
}
pub fn tags_label(id: &str) -> String {
    format!("lumen/1/note/{id}/tags")
}
pub fn preview_label(id: &str) -> String {
    format!("lumen/1/note/{id}/preview")
}
pub fn body_label(id: &str) -> String {
    format!("lumen/1/note/{id}/body")
}
pub fn folder_label(id: &str) -> String {
    format!("lumen/1/folder/{id}/name")
}
pub fn file_meta_label(id: &str) -> String {
    format!("lumen/1/file/{id}/meta")
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WrappedKey {
    pub iv: String,
    pub key: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct KdfParams {
    pub salt: String,
    pub iterations: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct KeyringData {
    pub v: u32,
    pub kdf: KdfParams,
    pub pass: WrappedKey,
    pub recovery: WrappedKey,
    #[serde(default)]
    pub check: Option<String>,
    #[serde(default)]
    pub gen: Option<u32>,
    #[serde(default)]
    pub prev: Option<Vec<WrappedKey>>,
}

#[derive(Clone)]
pub struct MasterKeys {
    pub current: [u8; 32],
    pub older: Vec<[u8; 32]>,
}

impl MasterKeys {
    pub fn from_keyring(
        data: &KeyringData,
        recovery_key: Option<&str>,
        passphrase: Option<&str>,
    ) -> Result<Self, String> {
        let mut master = None;

        // Try recovery key first (<1ms)
        if let Some(rk) = recovery_key.map(str::trim).filter(|s| !s.is_empty()) {
            let raw = parse_recovery_key(rk).ok_or_else(|| {
                "Invalid LUMEN_RECOVERY_KEY format (expected 52 Crockford base32 characters)"
                    .to_string()
            })?;
            master = Some(
                unwrap_key(&data.recovery, &raw, RECOVERY_LABEL)
                    .map_err(|_| "Recovery key did not match the Lumen keyring".to_string())?,
            );
        }

        // Fall back to passphrase (PBKDF2-HMAC-SHA256, NFKC normalized)
        if master.is_none() {
            if let Some(pw) = passphrase.filter(|s| !s.is_empty()) {
                let salt = b64_decode(&data.kdf.salt)?;
                let derived = derive_passphrase_key(pw, &salt, data.kdf.iterations);
                master = Some(
                    unwrap_key(&data.pass, &derived, PASS_LABEL)
                        .map_err(|_| "Passphrase did not match the Lumen keyring".to_string())?,
                );
            }
        }

        let current = master.ok_or_else(|| {
            "No E2EE unlock secret configured. Set LUMEN_RECOVERY_KEY (recommended) or LUMEN_PASSPHRASE."
                .to_string()
        })?;

        if let Some(check) = data.check.as_deref() {
            let got = decrypt_text(&current, check, CHECK_LABEL)
                .map_err(|_| "Keyring check decryption failed".to_string())?;
            if got != CHECK_TEXT {
                return Err("Keyring check value mismatch".to_string());
            }
        }

        let mut older = Vec::new();
        if let Some(prev_list) = data.prev.as_ref() {
            for wrapped in prev_list {
                if let Ok(k) = unwrap_key(wrapped, &current, PREV_LABEL) {
                    older.push(k);
                }
            }
        }

        Ok(Self { current, older })
    }

    pub fn encrypt_text(&self, plaintext: &str, aad: &str) -> Result<String, String> {
        encrypt_text(&self.current, plaintext, aad)
    }

    pub fn decrypt_text(&self, ciphertext: &str, aad: &str) -> Result<String, String> {
        if let Ok(pt) = decrypt_text(&self.current, ciphertext, aad) {
            return Ok(pt);
        }
        for old in &self.older {
            if let Ok(pt) = decrypt_text(old, ciphertext, aad) {
                return Ok(pt);
            }
        }
        Err(format!("Failed to decrypt field with AAD '{aad}'"))
    }

    pub fn open_small(&self, ciphertext: Option<&str>, aad: &str) -> Option<String> {
        let ct = ciphertext?;
        if !is_ciphertext(ct) {
            return None;
        }
        self.decrypt_text(ct, aad).ok()
    }

    pub fn seal_small(&self, plaintext: &str, aad: &str) -> Result<String, String> {
        self.encrypt_text(plaintext, aad)
    }

    pub fn open_sealed_tags(&self, ciphertext: Option<&str>, id: &str) -> Vec<String> {
        let Some(raw) = self.open_small(ciphertext, &tags_label(id)) else {
            return Vec::new();
        };
        serde_json::from_str::<Vec<String>>(&raw).unwrap_or_default()
    }

    pub fn seal_tags(&self, tags: &[String], id: &str) -> Result<String, String> {
        let s = serde_json::to_string(tags).map_err(|e| e.to_string())?;
        self.seal_small(&s, &tags_label(id))
    }

    pub fn seal_preview(&self, content: &str, id: &str) -> Result<String, String> {
        let preview = crate::notes::make_preview(content);
        let s = serde_json::to_string(&preview).map_err(|e| e.to_string())?;
        self.seal_small(&s, &preview_label(id))
    }

    pub fn open_preview(&self, ciphertext: Option<&str>, id: &str) -> Value {
        let Some(raw) = self.open_small(ciphertext, &preview_label(id)) else {
            return json!({});
        };
        serde_json::from_str(&raw).unwrap_or_else(|_| json!({}))
    }
}

pub fn is_ciphertext(s: &str) -> bool {
    s.starts_with(PREFIX)
}

pub fn b64_encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn b64_decode(s: &str) -> Result<Vec<u8>, String> {
    URL_SAFE_NO_PAD
        .decode(s)
        .or_else(|_| URL_SAFE.decode(s))
        .or_else(|_| STANDARD_NO_PAD.decode(s))
        .or_else(|_| STANDARD.decode(s))
        .map_err(|e| format!("Invalid base64: {e}"))
}

pub fn derive_passphrase_key(passphrase: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let normalized: String = passphrase.nfkc().collect();
    let mut out = [0u8; 32];
    pbkdf2_hmac::<Sha256>(normalized.as_bytes(), salt, iterations, &mut out);
    out
}

pub fn format_recovery_key(bytes: &[u8]) -> String {
    let mut bits = 0u32;
    let mut count = 0u32;
    let mut out = String::new();
    for &b in bytes {
        bits = (bits << 8) | (b as u32);
        count += 8;
        while count >= 5 {
            count -= 5;
            let idx = ((bits >> count) & 31) as usize;
            out.push(B32[idx] as char);
        }
    }
    if count > 0 {
        let idx = ((bits << (5 - count)) & 31) as usize;
        out.push(B32[idx] as char);
    }
    out.as_bytes()
        .chunks(4)
        .map(|c| std::str::from_utf8(c).unwrap_or(""))
        .collect::<Vec<_>>()
        .join("-")
}

pub fn parse_recovery_key(input: &str) -> Option<[u8; 32]> {
    let clean: String = input
        .to_ascii_uppercase()
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '_'))
        .map(|c| match c {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect();
    if clean.len() != 52 {
        return None;
    }
    let mut out = [0u8; 32];
    let mut bits = 0u32;
    let mut count = 0u32;
    let mut idx = 0usize;
    for ch in clean.bytes() {
        let val = B32.iter().position(|&b| b == ch)? as u32;
        bits = (bits << 5) | val;
        count += 5;
        if count >= 8 {
            count -= 8;
            if idx < 32 {
                out[idx] = ((bits >> count) & 0xff) as u8;
                idx += 1;
            }
        }
    }
    if idx == 32 {
        Some(out)
    } else {
        None
    }
}

pub fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut buf = [0u8; N];
    getrandom::getrandom(&mut buf).map_err(|e| format!("CSPRNG error: {e}"))?;
    Ok(buf)
}

pub fn encrypt_bytes(key_bytes: &[u8; 32], plaintext: &[u8], aad: &str) -> Result<Vec<u8>, String> {
    let iv = random_bytes::<12>()?;
    encrypt_bytes_with_iv(key_bytes, plaintext, aad, &iv)
}

pub fn encrypt_bytes_with_iv(
    key_bytes: &[u8; 32],
    plaintext: &[u8],
    aad: &str,
    iv: &[u8; 12],
) -> Result<Vec<u8>, String> {
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key_bytes));
    let nonce = Nonce::from_slice(iv);
    let ct = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plaintext,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| "AES-GCM encryption failed".to_string())?;
    let mut out = Vec::with_capacity(12 + ct.len());
    out.extend_from_slice(iv);
    out.extend_from_slice(&ct);
    Ok(out)
}

pub fn decrypt_bytes(key_bytes: &[u8; 32], sealed: &[u8], aad: &str) -> Result<Vec<u8>, String> {
    if sealed.len() < 12 + 16 {
        return Err("Ciphertext too short".to_string());
    }
    let (iv, ct) = sealed.split_at(12);
    let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(key_bytes));
    let nonce = Nonce::from_slice(iv);
    cipher
        .decrypt(
            nonce,
            Payload {
                msg: ct,
                aad: aad.as_bytes(),
            },
        )
        .map_err(|_| "AES-GCM decryption failed".to_string())
}

pub fn encrypt_text(key_bytes: &[u8; 32], plaintext: &str, aad: &str) -> Result<String, String> {
    let sealed = encrypt_bytes(key_bytes, plaintext.as_bytes(), aad)?;
    Ok(format!("{PREFIX}{}", b64_encode(&sealed)))
}

pub fn decrypt_text(key_bytes: &[u8; 32], ciphertext: &str, aad: &str) -> Result<String, String> {
    let rest = ciphertext
        .strip_prefix(PREFIX)
        .ok_or_else(|| "Missing e1: ciphertext prefix".to_string())?;
    let sealed = b64_decode(rest)?;
    let pt = decrypt_bytes(key_bytes, &sealed, aad)?;
    String::from_utf8(pt).map_err(|e| format!("Invalid UTF-8 plaintext: {e}"))
}

pub fn wrap_key(
    target_key: &[u8; 32],
    wrapping_key: &[u8; 32],
    aad: &str,
) -> Result<WrappedKey, String> {
    let sealed = encrypt_bytes(wrapping_key, target_key, aad)?;
    Ok(WrappedKey {
        iv: b64_encode(&sealed[..12]),
        key: b64_encode(&sealed[12..]),
    })
}

pub fn unwrap_key(
    wrapped: &WrappedKey,
    wrapping_key: &[u8; 32],
    aad: &str,
) -> Result<[u8; 32], String> {
    let iv = b64_decode(&wrapped.iv)?;
    let ct = b64_decode(&wrapped.key)?;
    if iv.len() != 12 {
        return Err("Invalid wrapped key IV length".to_string());
    }
    let mut joined = Vec::with_capacity(12 + ct.len());
    joined.extend_from_slice(&iv);
    joined.extend_from_slice(&ct);
    let raw = decrypt_bytes(wrapping_key, &joined, aad)?;
    let arr: [u8; 32] = raw
        .try_into()
        .map_err(|_| "Unwrapped key is not 32 bytes".to_string())?;
    Ok(arr)
}
