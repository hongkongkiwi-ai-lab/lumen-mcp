use lumen_mcp::config::{
    resolve_backend, BackendChoice, Config, ResolvedBackend, DEFAULT_LUMEN_URL,
};
use lumen_mcp::crypto::{
    b64_encode, body_label, decrypt_text, derive_passphrase_key, encrypt_text, format_recovery_key,
    parse_recovery_key, random_bytes, title_label, wrap_key, KdfParams, KeyringData, MasterKeys,
    CHECK_LABEL, CHECK_TEXT, PASS_LABEL, RECOVERY_LABEL,
};
use lumen_mcp::http::build_http_client;
use lumen_mcp::mcp::{handle_jsonrpc, read_bounded_line, BoundedReadError};
use lumen_mcp::notes::{
    append_task, clean_tags, delete_task_line, make_info, make_links, make_preview, parse_tasks,
    update_task_line,
};
use lumen_mcp::uselumen::config::VaultConfig;
use lumen_mcp::uselumen::storage::github::GitHubVaultClient;
use serde_json::Value;
use std::str::FromStr;

#[test]
fn recovery_key_roundtrip_and_forgiving_parse() {
    let raw = random_bytes::<32>().unwrap();
    let formatted = format_recovery_key(&raw);
    assert_eq!(formatted.replace('-', "").len(), 52);

    // Lowercase, spaces, and look-alike characters (O->0, I/L->1)
    let messy = formatted
        .to_lowercase()
        .replace('-', " ")
        .replace('0', "o")
        .replace('1', "l");
    let parsed = parse_recovery_key(&messy).expect("should parse messy recovery key");
    assert_eq!(parsed, raw);
}

#[test]
fn keyring_unlock_with_recovery_and_passphrase_and_aad_binding() {
    let master = random_bytes::<32>().unwrap();
    let recovery = random_bytes::<32>().unwrap();
    let salt = random_bytes::<16>().unwrap();
    let pass_key = derive_passphrase_key("correct horse battery", &salt, 1_000);

    let kr = KeyringData {
        v: 1,
        kdf: KdfParams {
            salt: b64_encode(&salt),
            iterations: 1_000,
        },
        pass: wrap_key(&master, &pass_key, PASS_LABEL).unwrap(),
        recovery: wrap_key(&master, &recovery, RECOVERY_LABEL).unwrap(),
        check: Some(encrypt_text(&master, CHECK_TEXT, CHECK_LABEL).unwrap()),
        gen: Some(0),
        prev: None,
    };

    let rk = format_recovery_key(&recovery);
    let keys_r = MasterKeys::from_keyring(&kr, Some(&rk), None).expect("unlock via recovery");
    let keys_p = MasterKeys::from_keyring(&kr, None, Some("correct horse battery"))
        .expect("unlock via passphrase");

    let ct = keys_r
        .encrypt_text("Secret body", &body_label("abc123"))
        .unwrap();
    assert!(ct.starts_with("e1:"));
    assert_eq!(
        keys_p.decrypt_text(&ct, &body_label("abc123")).unwrap(),
        "Secret body"
    );
    // Wrong AAD must fail
    assert!(decrypt_text(&keys_p.current, &ct, &title_label("abc123")).is_err());
    assert!(decrypt_text(&keys_p.current, &ct, &body_label("other")).is_err());
    // Wrong secret must fail
    assert!(MasterKeys::from_keyring(&kr, None, Some("wrong")).is_err());
}

#[test]
fn preview_links_info_and_tags() {
    let md = "# Heading\nSee /note/AbCdEf12 and [[Project Alpha|alpha]].\n- [ ] Open task\n- [x] Done task\n```mermaid\ngraph TD; A-->B;\n```\n`[[ignored]]`\n";
    let links = make_links(md);
    assert_eq!(links["n"], serde_json::json!(["AbCdEf12"]));
    assert_eq!(links["w"], serde_json::json!(["project alpha"]));

    let info: Value = serde_json::from_str(&make_info(md)).unwrap();
    assert_eq!(info["t"], serde_json::json!([1, 2]));
    assert_eq!(info["d"], serde_json::json!(1));

    let preview = make_preview(md);
    assert_eq!(preview["pv"], serde_json::json!(6));

    let tags = clean_tags(&["#Work".into(), "work".into(), "My Tag".into()]);
    assert_eq!(tags, vec!["work", "my-tag"]);
}

#[test]
fn task_lifecycle_mutations() {
    let base = "# Plan\n\n## Tasks\n- [ ] First\n";
    let added = append_task(base, "Second", false, Some("Tasks"));
    let tasks = parse_tasks(&added);
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[1].text, "Second");

    let completed = update_task_line(&added, tasks[1].line, Some(true), None).unwrap();
    assert!(completed.contains("- [x] Second"));

    let edited = update_task_line(&completed, tasks[1].line, None, Some("Second edited")).unwrap();
    assert!(edited.contains("- [x] Second edited"));

    let deleted = delete_task_line(&edited, tasks[0].line).unwrap();
    assert!(!deleted.contains("First"));
    assert!(deleted.contains("Second edited"));
}

#[tokio::test]
async fn mcp_initialize_and_tools_list() {
    let cfg = Config {
        lumen_url: DEFAULT_LUMEN_URL.to_string(),
        recovery_key: None,
        passphrase: None,
        cf_access_client_id: None,
        cf_access_client_secret: None,
        cf_access_jwt: None,
        cf_authorization: None,
        upstream_proxy_url: None,
    };

    let init_req = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#;
    let init_resp: Value =
        serde_json::from_str(&handle_jsonrpc(&cfg, init_req).await.unwrap()).unwrap();
    assert_eq!(init_resp["result"]["serverInfo"]["name"], "lumen-mcp");

    let tools_req = r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#;
    let tools_resp: Value =
        serde_json::from_str(&handle_jsonrpc(&cfg, tools_req).await.unwrap()).unwrap();
    let tools = tools_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 25);
    assert!(tools.iter().any(|t| t["name"] == "create_note"));
    assert!(tools.iter().any(|t| t["name"] == "manage_task"));

    // Resources list should expose 3 static resources + 1 resource template
    let res_req = r#"{"jsonrpc":"2.0","id":3,"method":"resources/list"}"#;
    let res_resp: Value =
        serde_json::from_str(&handle_jsonrpc(&cfg, res_req).await.unwrap()).unwrap();
    let resources = res_resp["result"]["resources"].as_array().unwrap();
    let templates = res_resp["result"]["resourceTemplates"].as_array().unwrap();
    assert_eq!(resources.len(), 3);
    assert_eq!(templates.len(), 1);

    // Notification returns None
    let notif = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
    assert!(handle_jsonrpc(&cfg, notif).await.is_none());
}

#[test]
fn backend_choice_parsing_and_alias() {
    assert_eq!(
        BackendChoice::from_str("auto").unwrap(),
        BackendChoice::Auto
    );
    assert_eq!(
        BackendChoice::from_str("e2ee").unwrap(),
        BackendChoice::E2ee
    );
    assert_eq!(
        BackendChoice::from_str("E2EE").unwrap(),
        BackendChoice::E2ee
    );
    assert_eq!(
        BackendChoice::from_str("uselumen").unwrap(),
        BackendChoice::Uselumen
    );
    assert_eq!(
        BackendChoice::from_str("github").unwrap(),
        BackendChoice::Uselumen
    );
    assert_eq!(
        BackendChoice::from_str("GitHub").unwrap(),
        BackendChoice::Uselumen
    );
    assert!(BackendChoice::from_str("unknown").is_err());
}

#[test]
fn backend_auto_detection_rules() {
    // Explicit choices always win regardless of credentials
    assert_eq!(
        resolve_backend(BackendChoice::E2ee, false, true).unwrap(),
        ResolvedBackend::E2ee
    );
    assert_eq!(
        resolve_backend(BackendChoice::Uselumen, true, false).unwrap(),
        ResolvedBackend::Uselumen
    );

    // Auto with only GitHub creds -> uselumen
    assert_eq!(
        resolve_backend(BackendChoice::Auto, false, true).unwrap(),
        ResolvedBackend::Uselumen
    );
    // Auto with only E2EE creds -> e2ee
    assert_eq!(
        resolve_backend(BackendChoice::Auto, true, false).unwrap(),
        ResolvedBackend::E2ee
    );
    // Auto with neither -> default e2ee
    assert_eq!(
        resolve_backend(BackendChoice::Auto, false, false).unwrap(),
        ResolvedBackend::E2ee
    );
    // Auto with both -> ambiguous error
    let err = resolve_backend(BackendChoice::Auto, true, true).unwrap_err();
    assert!(err.contains("--backend e2ee") && err.contains("--backend uselumen"));
}

#[test]
fn upstream_proxy_url_support_both_backends() {
    // E2EE HTTP client accepts valid proxy URL or None, rejects invalid proxy URL
    assert!(build_http_client(None).is_ok());
    assert!(build_http_client(Some("http://127.0.0.1:8080")).is_ok());
    assert!(build_http_client(Some("socks5://127.0.0.1:1080")).is_ok());
    assert!(build_http_client(Some("://not a valid proxy url")).is_err());

    // uselumen VaultConfig + GitHubVaultClient accept valid proxy URL and reject invalid
    let cfg_ok = VaultConfig::from_params(
        Some("ghp_test"),
        Some("owner/repo"),
        "main",
        "",
        None,
        30,
        Some("http://127.0.0.1:8080"),
    )
    .unwrap();
    assert_eq!(
        cfg_ok.upstream_proxy_url.as_deref(),
        Some("http://127.0.0.1:8080")
    );
    assert!(cfg_ok.lumen_url.is_none());
    assert!(GitHubVaultClient::new(cfg_ok).is_ok());

    let cfg_bad = VaultConfig::from_params(
        Some("ghp_test"),
        Some("owner/repo"),
        "main",
        "",
        Some("https://notes.example.com/"),
        30,
        Some("://not a valid proxy url"),
    )
    .unwrap();
    assert_eq!(
        cfg_bad.lumen_url.as_deref(),
        Some("https://notes.example.com")
    );
    assert!(GitHubVaultClient::new(cfg_bad).is_err());
}

#[test]
fn proxy_errors_redact_credentials_both_backends() {
    let bad_proxy = "badscheme://alice:topsecretpass@127.0.0.1:notaport";
    let err = build_http_client(Some(bad_proxy)).unwrap_err();
    assert!(
        !err.contains("topsecretpass"),
        "E2EE proxy error leaked credentials: {err}"
    );

    let cfg = VaultConfig::from_params(
        Some("ghp_test"),
        Some("owner/repo"),
        "main",
        "",
        None,
        30,
        Some(bad_proxy),
    )
    .unwrap();
    let err = GitHubVaultClient::new(cfg)
        .err()
        .expect("expected GitHubVaultClient proxy error");
    assert!(
        !err.contains("topsecretpass"),
        "GitHubVaultClient proxy error leaked credentials: {err}"
    );
}

#[test]
fn cf_access_secrets_require_https_except_loopback() {
    let make_cfg =
        |url: &str, secret: Option<&str>, jwt: Option<&str>, auth: Option<&str>| Config {
            lumen_url: url.to_string(),
            recovery_key: None,
            passphrase: None,
            cf_access_client_id: secret.map(|_| "id".to_string()),
            cf_access_client_secret: secret.map(ToString::to_string),
            cf_access_jwt: jwt.map(ToString::to_string),
            cf_authorization: auth.map(ToString::to_string),
            upstream_proxy_url: None,
        };

    // Plaintext HTTP without CF Access secrets is allowed
    assert!(make_cfg("http://notes.internal", None, None, None)
        .validate_transport_security()
        .is_ok());

    // HTTPS with CF Access secrets is allowed
    assert!(
        make_cfg("https://notes.example.com", Some("sec"), None, None)
            .validate_transport_security()
            .is_ok()
    );

    // Loopback HTTP with CF Access secrets is allowed
    for loopback in [
        "http://localhost:8080",
        "http://127.0.0.1:8080",
        "http://[::1]:8080",
    ] {
        assert!(
            make_cfg(loopback, Some("sec"), None, None)
                .validate_transport_security()
                .is_ok(),
            "loopback URL should be allowed: {loopback}"
        );
    }

    // Non-loopback plaintext HTTP with any CF Access secret must fail
    for cfg in [
        make_cfg("http://notes.example.com", Some("sec"), None, None),
        make_cfg("http://notes.example.com", None, Some("jwt-token"), None),
        make_cfg("http://notes.example.com", None, None, Some("cf-cookie")),
        make_cfg("http://localhost.evil.com", Some("sec"), None, None),
    ] {
        let err = cfg.validate_transport_security().unwrap_err();
        assert!(
            err.contains("https://"),
            "expected HTTPS error message, got: {err}"
        );
    }
}

#[tokio::test]
async fn bounded_stdio_line_reads_cap_oversized_lines_and_recover() {
    use tokio::io::BufReader;

    let input = b"first line\r\nthis-line-is-way-too-long-for-the-cap\nthird line";
    let mut reader = BufReader::new(&input[..]);

    let l1 = read_bounded_line(&mut reader, 16).await.unwrap();
    assert_eq!(l1.as_deref(), Some("first line"));

    let err = read_bounded_line(&mut reader, 16).await.unwrap_err();
    assert!(matches!(
        err,
        BoundedReadError::LineTooLong { max_bytes: 16 }
    ));

    // Next line after draining oversized line is still read cleanly
    let l3 = read_bounded_line(&mut reader, 16).await.unwrap();
    assert_eq!(l3.as_deref(), Some("third line"));

    let eof = read_bounded_line(&mut reader, 16).await.unwrap();
    assert_eq!(eof, None);
}

#[tokio::test]
async fn e2ee_jsonrpc_edge_cases_and_tool_annotations() {
    let cfg = Config {
        lumen_url: DEFAULT_LUMEN_URL.to_string(),
        recovery_key: None,
        passphrase: None,
        cf_access_client_id: None,
        cf_access_client_secret: None,
        cf_access_jwt: None,
        cf_authorization: None,
        upstream_proxy_url: None,
    };

    // Wrong jsonrpc version -> -32600
    let wrong_ver: Value = serde_json::from_str(
        &handle_jsonrpc(&cfg, r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(wrong_ver["error"]["code"], -32600);
    assert_eq!(wrong_ver["id"], 1);

    // Missing jsonrpc field -> -32600
    let missing_ver: Value = serde_json::from_str(
        &handle_jsonrpc(&cfg, r#"{"id":2,"method":"ping"}"#)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(missing_ver["error"]["code"], -32600);

    // Empty batch -> -32600
    let empty_batch: Value =
        serde_json::from_str(&handle_jsonrpc(&cfg, "[]").await.unwrap()).unwrap();
    assert_eq!(empty_batch["error"]["code"], -32600);

    // resources/templates/list -> returns template list
    let templates: Value = serde_json::from_str(
        &handle_jsonrpc(
            &cfg,
            r#"{"jsonrpc":"2.0","id":3,"method":"resources/templates/list"}"#,
        )
        .await
        .unwrap(),
    )
    .unwrap();
    let tpl_arr = templates["result"]["resourceTemplates"].as_array().unwrap();
    assert_eq!(tpl_arr.len(), 1);
    assert_eq!(tpl_arr[0]["uriTemplate"], "lumen://notes/{id}");

    // resources/read unknown URI -> -32002
    let not_found: Value = serde_json::from_str(
        &handle_jsonrpc(
            &cfg,
            r#"{"jsonrpc":"2.0","id":4,"method":"resources/read","params":{"uri":"lumen://unknown"}}"#,
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(not_found["error"]["code"], -32002);

    // Notification without id -> suppressed (None)
    assert!(handle_jsonrpc(
        &cfg,
        r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
    )
    .await
    .is_none());

    // Method starting with notifications/ WITH an id -> NOT suppressed (returns -32601)
    let notif_with_id: Value = serde_json::from_str(
        &handle_jsonrpc(
            &cfg,
            r#"{"jsonrpc":"2.0","id":5,"method":"notifications/initialized"}"#,
        )
        .await
        .unwrap(),
    )
    .unwrap();
    assert_eq!(notif_with_id["id"], 5);
    assert_eq!(notif_with_id["error"]["code"], -32601);

    // All tools expose complete ToolAnnotations
    let tools_resp: Value = serde_json::from_str(
        &handle_jsonrpc(&cfg, r#"{"jsonrpc":"2.0","id":6,"method":"tools/list"}"#)
            .await
            .unwrap(),
    )
    .unwrap();
    let tools = tools_resp["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 25);
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let ann = tool
            .get("annotations")
            .unwrap_or_else(|| panic!("tool {name} missing annotations"));
        for key in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(
                ann.get(key).and_then(Value::as_bool).is_some(),
                "tool {name} missing boolean annotation {key}"
            );
        }
    }
}
