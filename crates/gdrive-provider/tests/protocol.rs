use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use gdrive_provider::{
    DRIVE_FILE_SCOPE, GDriveClient, GDriveError, GDriveSyncAdapter, HttpMethod, HttpRequest,
    HttpResponse, HttpTransport, OAuthConfig, PkceChallenge, RESUMABLE_CHUNK_SIZE, TokenSet,
    build_authorization_url, escape_drive_query_literal, exchange_code, parse_http_date_ms,
    parse_rfc3339_ms, refresh_access_token, validate_callback, validate_drive_id,
    validate_upload_session_uri,
};
use sync_engine::SyncProvider;

#[derive(Clone)]
struct SharedMockTransport {
    responses: Arc<Mutex<VecDeque<Result<HttpResponse, GDriveError>>>>,
    recorded: Arc<Mutex<Vec<HttpRequest>>>,
}

impl SharedMockTransport {
    fn new(responses: Vec<Result<HttpResponse, GDriveError>>) -> Self {
        Self {
            responses: Arc::new(Mutex::new(responses.into())),
            recorded: Arc::new(Mutex::new(Vec::new())),
        }
    }

    fn recorded(&self) -> Vec<HttpRequest> {
        self.recorded.lock().expect("lock").clone()
    }

    fn assert_drained(&self) {
        assert!(
            self.responses.lock().expect("lock").is_empty(),
            "nem todas as respostas mockadas foram consumidas"
        );
    }
}

impl HttpTransport for SharedMockTransport {
    fn execute(&mut self, request: HttpRequest) -> Result<HttpResponse, GDriveError> {
        self.recorded.lock().expect("lock").push(request);
        self.responses
            .lock()
            .expect("lock")
            .pop_front()
            .unwrap_or_else(|| Err(GDriveError::Transport("sem resposta mockada".to_string())))
    }
}

fn json_ok(body: serde_json::Value) -> Result<HttpResponse, GDriveError> {
    Ok(HttpResponse {
        status: 200,
        headers: vec![(
            "Date".to_string(),
            "Sat, 26 Dec 2026 22:00:00 GMT".to_string(),
        )],
        body: serde_json::to_vec(&body).expect("json"),
    })
}

#[test]
fn oauth_pkce_callback_validation_and_token_exchange_refresh() {
    let pkce = PkceChallenge::generate().expect("pkce");
    assert_eq!(format!("{pkce:?}"), "PkceChallenge(<redacted>)");
    assert!(pkce.verifier().len() >= 43);

    let cfg = OAuthConfig::new(
        "cerne-desktop.apps.googleusercontent.com",
        "http://127.0.0.1:43123/callback",
    );
    let url = build_authorization_url(&cfg, &pkce).expect("auth url");
    assert!(url.contains("code_challenge_method=S256"));
    assert!(url.contains("access_type=offline"));
    assert!(url.contains("prompt=consent"));
    assert!(url.contains(
        &url::form_urlencoded::byte_serialize(DRIVE_FILE_SCOPE.as_bytes()).collect::<String>()
    ));

    // Callback válido
    let cb = format!(
        "http://127.0.0.1:43123/callback?code=auth-code-123&state={}",
        pkce.state()
    );
    let code = validate_callback(&cfg, &cb, pkce.state()).expect("valid callback");
    assert_eq!(code.as_str(), "auth-code-123");

    // `error` SEM `state` válido deve retornar InvalidOAuthState (não OAuthError)
    let forged_err = "http://127.0.0.1:43123/callback?error=access_denied&state=wrong";
    assert_eq!(
        validate_callback(&cfg, forged_err, pkce.state()),
        Err(GDriveError::InvalidOAuthState)
    );

    // `error` COM `state` válido sanitiza caracteres de controle
    let denied = format!(
        "http://127.0.0.1:43123/callback?error=access_denied%0Aevil&state={}",
        pkce.state()
    );
    match validate_callback(&cfg, &denied, pkce.state()) {
        Err(GDriveError::OAuthError(msg)) => assert!(!msg.contains('\n')),
        other => panic!("esperado OAuthError, obtido {other:?}"),
    }

    // Parâmetro duplicado rejeitado
    let dup_code = format!(
        "http://127.0.0.1:43123/callback?code=a&code=b&state={}",
        pkce.state()
    );
    assert!(matches!(
        validate_callback(&cfg, &dup_code, pkce.state()),
        Err(GDriveError::OAuthError(_))
    ));

    // Mismatch de redirect_uri (porta diferente) e fragmento rejeitados
    let wrong_port = format!(
        "http://127.0.0.1:9999/callback?code=a&state={}",
        pkce.state()
    );
    assert!(matches!(
        validate_callback(&cfg, &wrong_port, pkce.state()),
        Err(GDriveError::OAuthError(_))
    ));
    let with_frag = format!(
        "http://127.0.0.1:43123/callback?code=a&state={}#frag",
        pkce.state()
    );
    assert!(matches!(
        validate_callback(&cfg, &with_frag, pkce.state()),
        Err(GDriveError::OAuthError(_))
    ));
    assert!(matches!(
        validate_callback(&cfg, &cb, ""),
        Err(GDriveError::InvalidConfig(_))
    ));

    // Troca de código + refresh + invalid_grant
    let mut transport = SharedMockTransport::new(vec![
        json_ok(serde_json::json!({
            "access_token": "ya29.tok1",
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": "1//ref1",
            "scope": DRIVE_FILE_SCOPE
        })),
        json_ok(serde_json::json!({
            "access_token": "ya29.tok2",
            "token_type": "Bearer",
            "expires_in": 1800
        })),
        Ok(HttpResponse {
            status: 400,
            headers: Vec::new(),
            body: br#"{"error":"invalid_grant"}"#.to_vec(),
        }),
    ]);

    let tokens = exchange_code(&mut transport, &cfg, &pkce, &code, 1_000_000).expect("exchange");
    assert_eq!(tokens.access_token(), "ya29.tok1");
    assert_eq!(tokens.refresh_token(), Some("1//ref1"));
    assert!(!tokens.is_expired(1_000_000, 60_000));
    assert!(tokens.is_expired(4_550_000, 60_000));

    let refreshed =
        refresh_access_token(&mut transport, &cfg, "1//ref1", 5_000_000).expect("refresh");
    assert_eq!(refreshed.access_token(), "ya29.tok2");
    assert_eq!(refreshed.refresh_token(), Some("1//ref1"));

    assert!(matches!(
        refresh_access_token(&mut transport, &cfg, "1//revoked", 6_000_000),
        Err(GDriveError::InvalidGrant)
    ));
    transport.assert_drained();
}

#[test]
fn oauth_config_strict_allowlist_and_redaction() {
    for bad_uri in [
        "https://evil.example/cb",
        "ftp://127.0.0.1/cb",
        "mailto:test@example.com",
        "http://user:pass@127.0.0.1:8080/cb",
        "http://127.0.0.1:8080/cb#frag",
        "http://127.0.0.1:8080/cb?x=1",
    ] {
        let cfg = OAuthConfig::new("cid", bad_uri);
        assert!(
            matches!(cfg.validate(), Err(GDriveError::InvalidConfig(_))),
            "esperado erro para {bad_uri}"
        );
    }

    for good_uri in [
        "http://127.0.0.1:43123/callback",
        "http://[::1]:43123/callback",
        "com.cerne.app:/oauth2redirect",
    ] {
        let cfg = OAuthConfig::new("cid", good_uri);
        assert!(cfg.validate().is_ok(), "esperado ok para {good_uri}");
    }

    // HTTPS App Link autorizado explicitamente é aceito; client_secret é redigido em Debug.
    let mut app_link = OAuthConfig::new("cid", "https://app.cerne.org/oauth2/callback");
    app_link.allowed_https_app_link_host = Some("app.cerne.org".to_string());
    app_link.client_secret = Some(zeroize::Zeroizing::new("super-secret-desktop".to_string()));
    assert!(app_link.validate().is_ok());
    assert!(!format!("{app_link:?}").contains("super-secret-desktop"));

    let tokens = TokenSet::new(
        "ya29.supersecret".to_string(),
        Some("1//refreshsecret".to_string()),
        1_800_000_000_000,
    );
    let dbg = format!("{tokens:?}");
    assert!(!dbg.contains("supersecret"));
    assert!(!dbg.contains("refreshsecret"));
    assert!(dbg.contains("<redacted>"));

    // HttpRequest redige Authorization no Debug
    let req = HttpRequest {
        method: HttpMethod::Get,
        url: "https://www.googleapis.com/drive/v3/files".to_string(),
        headers: vec![(
            "Authorization".to_string(),
            "Bearer SECRET_TOKEN".to_string(),
        )],
        body: b"secret-body".to_vec(),
    };
    let req_dbg = format!("{req:?}");
    assert!(!req_dbg.contains("SECRET_TOKEN"));
    assert!(!req_dbg.contains("secret-body"));
    assert!(req_dbg.contains("<redacted>"));
}

#[test]
fn drive_id_and_session_uri_validation_and_dates() {
    assert!(validate_drive_id("abc_123-XYZ").is_ok());
    for bad_id in ["", ".", "..", "a/b", "a?b=1", "a#frag", "a b", "id\n"] {
        assert!(
            validate_drive_id(bad_id).is_err(),
            "esperado erro para {bad_id:?}"
        );
    }

    assert!(
        validate_upload_session_uri("https://www.googleapis.com/upload/drive/v3/files?upload_id=1")
            .is_ok()
    );
    for bad_loc in [
        "http://www.googleapis.com/upload/drive/v3/files?upload_id=1",
        "https://evil.example/upload/drive/v3/files?upload_id=1",
        "https://127.0.0.1/upload/drive/v3/files",
        "https://user@www.googleapis.com/upload/drive/v3/files",
        "https://www.googleapis.com/drive/v3/files",
        "https://www.googleapis.com/upload/drive/v3/files#frag",
    ] {
        assert!(
            validate_upload_session_uri(bad_loc).is_err(),
            "esperado erro para {bad_loc}"
        );
    }

    assert_eq!(
        escape_drive_query_literal("O'Reilly \\ Notes\n\r"),
        "O\\'Reilly \\\\ Notes"
    );

    assert_eq!(parse_http_date_ms("Thu, 01 Jan 1970 00:00:00 GMT"), Some(0));
    assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00Z"), Some(0));
    // Milissegundos preservados com precisão!
    assert_eq!(parse_rfc3339_ms("1970-01-01T00:01:05.123Z"), Some(65_123));
    assert_eq!(parse_rfc3339_ms("1970-01-01T00:00:00.5Z"), Some(500));
    // Datas impossíveis rejeitadas
    assert!(parse_http_date_ms("Sat, 31 Feb 2026 12:00:00 GMT").is_none());
    assert!(parse_http_date_ms("Sat, 29 Feb 2026 12:00:00 GMT").is_none());
    assert!(parse_http_date_ms("Foo, 01 Jan 2026 12:00:00 GMT").is_none());
    assert!(parse_rfc3339_ms("2026-13-01T00:00:00Z").is_none());
    assert!(parse_rfc3339_ms("2026-02-29T00:00:00Z").is_none());
    assert!(parse_rfc3339_ms("2024-02-29T00:00:00Z").is_some()); // bissexto válido
    assert!(parse_rfc3339_ms("2026-01-01T99:99:99Z").is_none());
}

#[test]
fn list_children_paginates_and_detects_token_cycle() {
    let transport = SharedMockTransport::new(vec![
        json_ok(serde_json::json!({
            "nextPageToken": "page-2",
            "files": [
                {"id": "f1", "name": "a.txt", "parents": ["p1"], "size": "12", "createdTime": "2026-01-01T00:00:00.001Z"}
            ]
        })),
        json_ok(serde_json::json!({
            "files": [
                {"id": "f2", "name": "b.txt", "parents": ["p1"], "size": "34", "createdTime": "2026-01-02T00:00:00.002Z"}
            ]
        })),
    ]);
    let mut client = GDriveClient::new(transport.clone(), "tok".to_string());
    let files = client.list_children_all_pages("p1").expect("list");
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].size, 12);
    assert_eq!(files[1].size, 34);
    transport.assert_drained();

    // Ciclo de nextPageToken falha imediatamente
    let cycle_transport = SharedMockTransport::new(vec![
        json_ok(serde_json::json!({ "nextPageToken": "p1", "files": [] })),
        json_ok(serde_json::json!({ "nextPageToken": "p1", "files": [] })),
    ]);
    let mut cycle_client = GDriveClient::new(cycle_transport, "tok".to_string());
    assert!(matches!(
        cycle_client.list_children_all_pages("root"),
        Err(GDriveError::InvalidResponse(_))
    ));
}

#[test]
fn ensure_folder_paginates_and_missing_created_time_never_wins() {
    let transport = SharedMockTransport::new(vec![
        json_ok(serde_json::json!({
            "nextPageToken": "p2",
            "files": [
                {"id": "no-date", "name": "Cerne", "parents": ["root"]},
                {"id": "newer-id", "name": "Cerne", "parents": ["root"], "createdTime": "2026-05-01T09:00:00.200Z"}
            ]
        })),
        json_ok(serde_json::json!({
            "files": [
                {"id": "oldest-id", "name": "Cerne", "parents": ["root"], "createdTime": "2026-05-01T09:00:00.100Z"}
            ]
        })),
    ]);
    let mut client = GDriveClient::new(transport.clone(), "tok".to_string());
    let root = client.ensure_folder(None, "Cerne").expect("root");
    assert_eq!(root, "oldest-id");
    transport.assert_drained();
}

#[test]
fn upload_resumable_honors_308_partial_range_and_verifies_requests() {
    // 300 KiB payload; servidor confirma apenas 100 KiB no 1º 308 -> 2º PUT recomeça de 100 KiB!
    let payload = vec![0xABu8; RESUMABLE_CHUNK_SIZE + 1024];
    let session = "https://www.googleapis.com/upload/drive/v3/files?upload_id=sess-1";
    let transport = SharedMockTransport::new(vec![
        Ok(HttpResponse {
            status: 200,
            headers: vec![("Location".to_string(), session.to_string())],
            body: Vec::new(),
        }),
        // 1º PUT envia 0..262143, servidor só confirma até 102399
        Ok(HttpResponse {
            status: 308,
            headers: vec![("Range".to_string(), "bytes=0-102399".to_string())],
            body: Vec::new(),
        }),
        // 2º PUT envia 102400..263167 (160768 bytes) e completa
        json_ok(serde_json::json!({
            "id": "file-99",
            "name": "blob.bin",
            "parents": ["blobs-dir"],
            "size": payload.len().to_string(),
            "createdTime": "2026-06-01T00:00:00Z"
        })),
        // Upload vazio (0 B) via PATCH em existing_id
        Ok(HttpResponse {
            status: 200,
            headers: vec![(
                "Location".to_string(),
                "https://www.googleapis.com/upload/drive/v3/files/file-99?upload_id=sess-2"
                    .to_string(),
            )],
            body: Vec::new(),
        }),
        json_ok(serde_json::json!({
            "id": "file-99",
            "name": "blob.bin",
            "parents": ["blobs-dir"],
            "size": "0"
        })),
    ]);

    let mut client = GDriveClient::new(transport.clone(), "tok".to_string());
    let meta = client
        .upload_resumable(
            "blobs-dir",
            None,
            "blob.bin",
            "application/octet-stream",
            &payload,
        )
        .expect("multichunk upload");
    assert_eq!(meta.id, "file-99");
    assert_eq!(meta.size, payload.len() as u64);

    let empty_meta = client
        .upload_resumable(
            "blobs-dir",
            Some("file-99"),
            "blob.bin",
            "application/octet-stream",
            &[],
        )
        .expect("empty patch upload");
    assert_eq!(empty_meta.size, 0);

    let reqs = transport.recorded();
    assert_eq!(reqs.len(), 5);
    assert_eq!(reqs[0].method, HttpMethod::Post);
    assert_eq!(reqs[1].method, HttpMethod::Put);
    assert_eq!(reqs[1].body.len(), RESUMABLE_CHUNK_SIZE);
    // 2º PUT retomou exatamente em 102400!
    assert_eq!(reqs[2].body.len(), payload.len() - 102_400);
    assert!(reqs[2].headers.iter().any(|(k, v)| {
        k == "Content-Range"
            && v == &format!("bytes 102400-{}/{}", payload.len() - 1, payload.len())
    }));
    assert_eq!(reqs[3].method, HttpMethod::Patch);
    assert!(reqs[4].headers.iter().any(|(k, _)| k == "Content-Type"));
    transport.assert_drained();

    // Location hostil deve ser rejeitada antes de qualquer PUT
    let ssrf_transport = SharedMockTransport::new(vec![Ok(HttpResponse {
        status: 200,
        headers: vec![(
            "Location".to_string(),
            "https://attacker.example/steal".to_string(),
        )],
        body: Vec::new(),
    })]);
    let mut ssrf_client = GDriveClient::new(ssrf_transport.clone(), "tok".to_string());
    assert!(matches!(
        ssrf_client.upload_resumable("p1", None, "a.bin", "application/octet-stream", b"hi"),
        Err(GDriveError::InvalidResponse(_))
    ));
    assert_eq!(ssrf_transport.recorded().len(), 1);
}

#[test]
fn download_range_requires_206_content_range_and_bounds() {
    let transport = SharedMockTransport::new(vec![
        // 206 válido [0, 4)
        Ok(HttpResponse {
            status: 206,
            headers: vec![
                ("Content-Range".to_string(), "bytes 0-3/100".to_string()),
                (
                    "Date".to_string(),
                    "Sat, 26 Dec 2026 22:00:00 GMT".to_string(),
                ),
            ],
            body: b"CVHD".to_vec(),
        }),
        // 200 OK em download_range deve ser rejeitado!
        Ok(HttpResponse {
            status: 200,
            headers: Vec::new(),
            body: b"FULL_FILE_CONTENT".to_vec(),
        }),
        // 206 com Content-Range divergente rejeitado
        Ok(HttpResponse {
            status: 206,
            headers: vec![("Content-Range".to_string(), "bytes 5-8/100".to_string())],
            body: b"XXXX".to_vec(),
        }),
    ]);

    let mut client = GDriveClient::new(transport.clone(), "tok".to_string());
    assert!(matches!(
        client.download_range("f1", 10, 10, 1024),
        Err(GDriveError::InvalidConfig(_))
    ));
    assert!(matches!(
        client.download_range("f1", 0, 2048, 1024),
        Err(GDriveError::ResponseTooLarge { max_bytes: 1024 })
    ));

    let hdr = client.download_range("f1", 0, 4, 1024).expect("range 206");
    assert_eq!(hdr, b"CVHD");

    assert!(matches!(
        client.download_range("f1", 0, 4, 1024),
        Err(GDriveError::InvalidResponse(_))
    ));
    assert!(matches!(
        client.download_range("f1", 0, 4, 1024),
        Err(GDriveError::InvalidResponse(_))
    ));
    transport.assert_drained();
}

#[test]
fn changes_errors_and_sync_adapter() {
    let transport = SharedMockTransport::new(vec![
        json_ok(serde_json::json!({ "startPageToken": "start-1" })),
        json_ok(serde_json::json!({
            "nextPageToken": "c2",
            "changes": [
                {"fileId": "f1", "removed": false, "file": {"name": "a.md", "trashed": false}}
            ]
        })),
        json_ok(serde_json::json!({
            "newStartPageToken": "start-next",
            "changes": [
                {"fileId": "f2", "removed": true}
            ]
        })),
        Ok(HttpResponse {
            status: 400,
            headers: Vec::new(),
            body: br#"{"error":{"errors":[{"reason":"invalidPageToken"}]}}"#.to_vec(),
        }),
        Ok(HttpResponse {
            status: 403,
            headers: Vec::new(),
            body: br#"{"error":{"errors":[{"reason":"storageQuotaExceeded"}]}}"#.to_vec(),
        }),
        Ok(HttpResponse {
            status: 429,
            headers: vec![("Retry-After".to_string(), "15".to_string())],
            body: Vec::new(),
        }),
    ]);

    let mut client = GDriveClient::new(transport.clone(), "tok".to_string());
    let start = client.get_start_page_token().expect("start token");
    assert_eq!(start, "start-1");

    let page = client.list_changes(&start).expect("changes");
    assert_eq!(page.new_start_page_token, "start-next");
    assert_eq!(page.changes.len(), 2);

    assert_eq!(
        client.list_changes("bad-tok"),
        Err(GDriveError::TokenOrSessionExpired)
    );
    assert_eq!(
        client.download_bytes("f1"),
        Err(GDriveError::StorageQuotaExceeded)
    );
    assert_eq!(
        client.download_bytes("f1"),
        Err(GDriveError::RateLimited {
            retry_after_secs: Some(15)
        })
    );
    transport.assert_drained();

    // SyncProvider adapter (Sync + server_time_ms)
    let adapter_transport = SharedMockTransport::new(vec![json_ok(serde_json::json!({
        "files": [{"id": "cat-1", "name": "dev1.bin", "parents": ["catalog"], "size": "10"}]
    }))]);
    let adapter = GDriveSyncAdapter::new(GDriveClient::new(adapter_transport, "tok".to_string()));
    assert!(adapter.server_time_ms().is_err()); // antes da 1ª req
    let listed = adapter.list_children("catalog").expect("adapter list");
    assert_eq!(listed.len(), 1);
    assert!(adapter.server_time_ms().expect("server time") > 0);
}

#[test]
fn loopback_oauth_server_receives_and_validates_code() {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    use gdrive_provider::LoopbackOAuthServer;

    let server = LoopbackOAuthServer::bind().expect("bind loopback");
    let redirect = server.redirect_uri().to_string();
    let cfg = OAuthConfig::new("cid", redirect.clone());
    let pkce = PkceChallenge::generate().expect("pkce");
    let expected_state = pkce.state().to_string();

    let addr = redirect
        .strip_prefix("http://")
        .unwrap()
        .strip_suffix("/callback")
        .unwrap()
        .to_string();
    let state_for_client = expected_state.clone();
    let client_thread = std::thread::spawn(move || {
        let mut stream = TcpStream::connect(&addr).expect("connect");
        let req = format!(
            "GET /callback?code=loopback-code-99&state={state_for_client} HTTP/1.1\r\nHost: {addr}\r\n\r\n"
        );
        stream.write_all(req.as_bytes()).unwrap();
        let mut resp = String::new();
        let _ = stream.read_to_string(&mut resp);
        assert!(resp.starts_with("HTTP/1.1 200 OK"));
    });

    let code = server
        .wait_for_code(&cfg, &expected_state, Duration::from_secs(5))
        .expect("code");
    assert_eq!(code.as_str(), "loopback-code-99");
    client_thread.join().unwrap();
}
