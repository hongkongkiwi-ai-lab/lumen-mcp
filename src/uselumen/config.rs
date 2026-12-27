use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

/// Matches JavaScript `encodeURIComponent` unescaped characters: A-Z a-z 0-9 - _ . ! ~ * ' ( )
const JS_ENCODE_URI_COMPONENT_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'~')
    .remove(b'*')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')');

pub fn encode_uri_component(input: &str) -> String {
    utf8_percent_encode(input, JS_ENCODE_URI_COMPONENT_SET).to_string()
}

#[derive(Debug, Clone)]
pub struct VaultConfig {
    pub github_token: String,
    pub owner: String,
    pub repo: String,
    pub branch: String,
    pub path_prefix: String,
    pub lumen_url: Option<String>,
    pub cache_ttl_ms: u64,
    pub upstream_proxy_url: Option<String>,
}

impl VaultConfig {
    #[allow(clippy::too_many_arguments)]
    pub fn from_params(
        github_token: Option<&str>,
        github_repo: Option<&str>,
        github_branch: &str,
        github_path_prefix: &str,
        lumen_url: Option<&str>,
        cache_ttl_seconds: u64,
        upstream_proxy_url: Option<&str>,
    ) -> Result<Self, String> {
        let token = github_token
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                "Missing GitHub token for uselumen backend. Provide --github-token or GITHUB_TOKEN."
                    .to_string()
            })?
            .to_string();

        let repo_raw = github_repo
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                "Missing GitHub repo for uselumen backend. Provide --github-repo or GITHUB_REPO (in \"owner/repo\" format)."
                    .to_string()
            })?;

        let (owner, repo) = parse_repo_slug(repo_raw)?;
        let branch = {
            let b = github_branch.trim();
            if b.is_empty() {
                "main".to_string()
            } else {
                b.to_string()
            }
        };
        let path_prefix = github_path_prefix.trim().trim_matches('/').to_string();
        let lumen_url = normalize_lumen_url(lumen_url);
        let cache_ttl_ms = cache_ttl_seconds.saturating_mul(1000);
        let upstream_proxy_url = upstream_proxy_url
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);

        Ok(Self {
            github_token: token,
            owner,
            repo,
            branch,
            path_prefix,
            lumen_url,
            cache_ttl_ms,
            upstream_proxy_url,
        })
    }
}

pub fn parse_repo_slug(slug: &str) -> Result<(String, String), String> {
    let mut cleaned = slug.trim().to_string();
    if let Some(rest) = cleaned
        .strip_prefix("https://github.com/")
        .or_else(|| cleaned.strip_prefix("http://github.com/"))
        .or_else(|| cleaned.strip_prefix("HTTPS://GITHUB.COM/"))
        .or_else(|| cleaned.strip_prefix("HTTP://GITHUB.COM/"))
    {
        cleaned = rest.to_string();
    } else if cleaned
        .to_ascii_lowercase()
        .starts_with("https://github.com/")
    {
        cleaned = cleaned["https://github.com/".len()..].to_string();
    } else if cleaned
        .to_ascii_lowercase()
        .starts_with("http://github.com/")
    {
        cleaned = cleaned["http://github.com/".len()..].to_string();
    }

    cleaned = cleaned.trim_matches('/').to_string();
    if cleaned.to_ascii_lowercase().ends_with(".git") {
        cleaned.truncate(cleaned.len() - 4);
    }
    let cleaned = cleaned.trim_matches('/');
    let parts: Vec<&str> = cleaned.split('/').collect();
    if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
        return Err(format!(
            "Invalid GitHub repo format \"{slug}\". Expected \"owner/repo\"."
        ));
    }
    Ok((parts[0].to_string(), parts[1].to_string()))
}

pub fn normalize_lumen_url(url: Option<&str>) -> Option<String> {
    let raw = url?;
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

pub fn build_note_url(lumen_url: Option<&str>, note_id: &str) -> Option<String> {
    let base = lumen_url?;
    if base.is_empty() {
        return None;
    }
    let encoded_id = note_id
        .split('/')
        .map(encode_uri_component)
        .collect::<Vec<_>>()
        .join("/");
    Some(format!("{base}/notes/{encoded_id}"))
}
