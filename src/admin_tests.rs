use super::*;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use tower::ServiceExt;

async fn call(
    app: &Router,
    method: &str,
    path: &str,
    body: serde_json::Value,
    cookie: &str,
    csrf: &str,
) -> Response {
    app.clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::COOKIE, cookie)
                .header("x-admin-request", "1")
                .header("x-admin-csrf", csrf)
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}
async fn mock_save(
    data: Arc<Mutex<Option<(String, String)>>>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> StatusCode {
    assert_eq!(headers["authorization"], "Bearer pb-secret");
    assert!(
        headers["content-type"]
            .to_str()
            .unwrap()
            .starts_with("multipart/form-data; boundary=")
    );
    let body = String::from_utf8(body.to_vec()).unwrap();
    assert!(body.contains("name=\"file\""));
    assert!(body.contains("abc123"));
    let (filename, text) = if body.contains("Replacement") {
        ("new.txt", "Replacement")
    } else {
        ("song.lrc", "[00:01.00]Hello\n[00:02.00]World")
    };
    *data.lock().unwrap() = Some((filename.into(), text.into()));
    StatusCode::OK
}
#[tokio::test]
async fn admin_upload_auth_csrf_replace_delete_and_persistence() {
    let data = Arc::new(Mutex::new(None::<(String, String)>));
    let draft = Arc::new(Mutex::new(None::<serde_json::Value>));
    let mock = Router::new()
        .route("/api/collections/lyrics_drafts/records", get({
            let draft = draft.clone(); move |headers: HeaderMap| { let draft = draft.clone(); async move {
                assert_eq!(headers["authorization"], "Bearer pb-secret");
                Json(serde_json::json!({"items": draft.lock().unwrap().clone().into_iter().collect::<Vec<_>>()}))
            }}
        }).post({
            let draft = draft.clone(); move |headers: HeaderMap, Json(mut body): Json<serde_json::Value>| { let draft = draft.clone(); async move {
                assert_eq!(headers["authorization"], "Bearer pb-secret");
                body["id"] = "draft123".into(); *draft.lock().unwrap() = Some(body);
                StatusCode::NO_CONTENT
            }}
        }))
        .route("/api/collections/lyrics_drafts/records/draft123", axum::routing::patch({
            let draft = draft.clone(); move |headers: HeaderMap, Json(mut body): Json<serde_json::Value>| { let draft = draft.clone(); async move {
                assert_eq!(headers["authorization"], "Bearer pb-secret");
                body["id"] = "draft123".into(); *draft.lock().unwrap() = Some(body);
                StatusCode::NO_CONTENT
            }}
        }).delete({
            let draft = draft.clone(); move |headers: HeaderMap| { let draft = draft.clone(); async move {
                assert_eq!(headers["authorization"], "Bearer pb-secret");
                *draft.lock().unwrap() = None; StatusCode::NO_CONTENT
            }}
        }))
        .route("/api/collections/_superusers/auth-with-password", post(|| async { Json(serde_json::json!({"token":"pb-secret"})) }))
        .route("/api/collections/lyrics/records", get({
            let data = data.clone(); move || { let data = data.clone(); async move {
                let items = data.lock().unwrap().as_ref().map(|(filename, _)| serde_json::json!({
                    "id":"record123", "track_id":"abc123", "filename":filename, "file":"lyrics_file.txt"
                })).into_iter().collect::<Vec<_>>();
                Json(serde_json::json!({"items":items, "totalPages":1}))
            }}
        }).post({ let data = data.clone(); move |headers: HeaderMap, body: axum::body::Bytes| {
            let data = data.clone(); async move { mock_save(data, headers, body).await }
        }}))
        .route("/api/collections/lyrics/records/record123", axum::routing::patch({
            let data = data.clone(); move |headers: HeaderMap, body: axum::body::Bytes| {
                let data = data.clone(); async move { mock_save(data, headers, body).await }
            }
        }).delete({ let data = data.clone(); move |headers: HeaderMap| { let data = data.clone(); async move {
            assert_eq!(headers["authorization"], "Bearer pb-secret");
            *data.lock().unwrap() = None; StatusCode::NO_CONTENT
        }}}))
        .route("/api/files/lyrics/record123/lyrics_file.txt", get({
            let data = data.clone(); move || { let data = data.clone(); async move {
                data.lock().unwrap().as_ref().unwrap().1.clone()
            }}
        }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async {
        axum::serve(listener, mock).await.unwrap();
    });
    let key = [7u8; 32];
    let store = Arc::new(Store {
        storage: Some(
            super::super::lyrics_storage::Storage::new(
                &base,
                Some(("pb@example.com".into(), "pb-password".into())),
            )
            .unwrap(),
        ),
        credentials: Some(Credentials {
            key,
            digest: credential_mac(&key, "admin@example.com", "test-password-123456")
                .finalize()
                .into_bytes()
                .to_vec(),
        }),
        sessions: Mutex::new(HashMap::new()),
        attempts: Mutex::new((Instant::now(), 0)),
        writes: AsyncMutex::new(()),
        secure: true,
    });
    let app: Router = router(store.clone());
    let upload =
        serde_json::json!({"filename":"song.lrc", "text":"[00:01.00]Hello\n[00:02.00]World"});
    assert_eq!(
        call(
            &app,
            "PUT",
            "/admin/api/lyrics/abc123",
            upload.clone(),
            "",
            ""
        )
        .await
        .status(),
        401
    );
    assert_eq!(
        call(
            &app,
            "POST",
            "/admin/api/login",
            serde_json::json!({"email":"admin@example.com","password":"wrong"}),
            "",
            ""
        )
        .await
        .status(),
        401
    );
    let response = call(
        &app,
        "POST",
        "/admin/api/login",
        serde_json::json!({"email":"admin@example.com","password":"test-password-123456"}),
        "",
        "",
    )
    .await;
    assert_eq!(response.status(), 200);
    let set_cookie = response.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_string();
    assert!(
        set_cookie.contains("HttpOnly")
            && set_cookie.contains("SameSite=Strict")
            && set_cookie.contains("Secure")
    );
    let cookie = set_cookie.split(';').next().unwrap();
    let body: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), MAX_BODY).await.unwrap()).unwrap();
    let csrf = body["csrf"].as_str().unwrap();
    assert_eq!(
        call(
            &app,
            "PUT",
            "/admin/api/lyrics/abc123",
            upload.clone(),
            cookie,
            "wrong"
        )
        .await
        .status(),
        401
    );
    assert_eq!(
        call(
            &app,
            "PUT",
            "/admin/api/lyrics/abc123",
            upload,
            cookie,
            csrf
        )
        .await
        .status(),
        204
    );
    let lyrics = store
        .lyrics("abc123")
        .await
        .unwrap()
        .unwrap()
        .lyrics
        .unwrap();
    assert_eq!(lyrics.source, "blexsy");
    assert_eq!(lyrics.plain.as_deref(), Some("Hello\nWorld"));
    assert_eq!(lyrics.kind, "synced");
    // Draft save never changes public lyrics; publishing requires admin CSRF.
    let draft_body = serde_json::json!({"filename":"new.txt","text":"Replacement"});
    for (method, path) in [
        ("PUT", "/admin/api/drafts/abc123"),
        ("POST", "/admin/api/lyrics/abc123/publish"),
    ] {
        assert_eq!(
            call(&app, method, path, draft_body.clone(), "", "")
                .await
                .status(),
            401
        );
        assert_eq!(
            call(&app, method, path, draft_body.clone(), cookie, "wrong")
                .await
                .status(),
            401
        );
    }
    assert_eq!(
        call(
            &app,
            "PUT",
            "/admin/api/drafts/abc123",
            serde_json::json!({"filename":"empty.txt","text":""}),
            cookie,
            csrf
        )
        .await
        .status(),
        204
    );
    assert_eq!(
        call(
            &app,
            "POST",
            "/admin/api/lyrics/abc123/publish",
            serde_json::Value::Null,
            cookie,
            csrf
        )
        .await
        .status(),
        400
    );
    assert!(
        draft.lock().unwrap().is_some(),
        "failed publish preserves draft"
    );
    assert_eq!(
        call(
            &app,
            "PUT",
            "/admin/api/drafts/abc123",
            draft_body,
            cookie,
            csrf
        )
        .await
        .status(),
        204
    );
    assert_eq!(
        store
            .lyrics("abc123")
            .await
            .unwrap()
            .unwrap()
            .lyrics
            .unwrap()
            .plain
            .as_deref(),
        Some("Hello\nWorld")
    );
    let response = call(
        &app,
        "GET",
        "/admin/api/lyrics/abc123",
        serde_json::Value::Null,
        cookie,
        "",
    )
    .await;
    let private: serde_json::Value =
        serde_json::from_slice(&to_bytes(response.into_body(), MAX_BODY).await.unwrap()).unwrap();
    assert_eq!(private["draft"], true);
    assert_eq!(private["text"], "Replacement");
    assert_eq!(
        call(
            &app,
            "POST",
            "/admin/api/lyrics/abc123/publish",
            serde_json::Value::Null,
            cookie,
            csrf
        )
        .await
        .status(),
        204
    );
    assert!(draft.lock().unwrap().is_none());
    assert_eq!(
        store
            .lyrics("abc123")
            .await
            .unwrap()
            .unwrap()
            .lyrics
            .unwrap()
            .plain
            .as_deref(),
        Some("Replacement")
    );
    let response = call(
        &app,
        "GET",
        "/admin/api/lyrics",
        serde_json::Value::Null,
        cookie,
        "",
    )
    .await;
    assert_eq!(response.status(), 200);
    let list: Vec<serde_json::Value> =
        serde_json::from_slice(&to_bytes(response.into_body(), MAX_BODY).await.unwrap()).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        call(
            &app,
            "PUT",
            "/admin/api/lyrics/abc123",
            serde_json::json!({"filename":"new.txt","text":"Replacement"}),
            cookie,
            csrf
        )
        .await
        .status(),
        204
    );
    assert_eq!(
        store
            .lyrics("abc123")
            .await
            .unwrap()
            .unwrap()
            .lyrics
            .unwrap()
            .plain
            .as_deref(),
        Some("Replacement")
    );
    // Invalid upload must not lose previous lyrics.
    assert_eq!(
        call(
            &app,
            "PUT",
            "/admin/api/lyrics/abc123",
            serde_json::json!({"filename":"bad.lrc","text":"No timestamp"}),
            cookie,
            csrf
        )
        .await
        .status(),
        400
    );
    assert_eq!(
        store
            .lyrics("abc123")
            .await
            .unwrap()
            .unwrap()
            .lyrics
            .unwrap()
            .plain
            .as_deref(),
        Some("Replacement")
    );
    assert!(store.lyrics("../secret").await.is_err());
    assert_eq!(
        call(
            &app,
            "DELETE",
            "/admin/api/lyrics/abc123",
            serde_json::Value::Null,
            cookie,
            csrf
        )
        .await
        .status(),
        204
    );
    assert!(store.lyrics("abc123").await.unwrap().is_none());
    // Broken remote content must not silently fall back to a public provider.
    *data.lock().unwrap() = Some(("song.lrc".into(), "no timestamps".into()));
    assert!(store.lyrics("abc123").await.is_err());
    assert_eq!(
        call(
            &app,
            "POST",
            "/admin/api/logout",
            serde_json::Value::Null,
            cookie,
            csrf
        )
        .await
        .status(),
        204
    );
    assert_eq!(
        call(
            &app,
            "GET",
            "/admin/api/session",
            serde_json::Value::Null,
            cookie,
            ""
        )
        .await
        .status(),
        401
    );
    for _ in 0..8 {
        let _ = call(
            &app,
            "POST",
            "/admin/api/login",
            serde_json::json!({"email":"bad","password":"bad"}),
            "",
            "",
        )
        .await;
    }
    assert_eq!(
        call(
            &app,
            "POST",
            "/admin/api/login",
            serde_json::json!({"email":"bad","password":"bad"}),
            "",
            ""
        )
        .await
        .status(),
        429
    );
    task.abort();
}
#[tokio::test]
async fn storage_errors_are_actionable_and_do_not_leak_upstream_secrets() {
    use super::super::lyrics_storage::Storage;
    let statuses = Arc::new(Mutex::new((200u16, 200u16, 200u16)));
    let mock = Router::new()
        .route(
            "/api/collections/_superusers/auth-with-password",
            post({
                let statuses = statuses.clone();
                move || {
                    let statuses = statuses.clone();
                    async move {
                        let status = statuses.lock().unwrap().0;
                        if status == 200 {
                            Json(serde_json::json!({"token":"secret-token"})).into_response()
                        } else {
                            (
                                StatusCode::from_u16(status).unwrap(),
                                "secret-password secret-token",
                            )
                                .into_response()
                        }
                    }
                }
            }),
        )
        .route(
            "/api/collections/lyrics/records",
            get({
                let statuses = statuses.clone();
                move || {
                    let statuses = statuses.clone();
                    async move {
                        let status = statuses.lock().unwrap().1;
                        if status == 200 {
                            Json(serde_json::json!({"items":[], "totalPages":0})).into_response()
                        } else {
                            (
                                StatusCode::from_u16(status).unwrap(),
                                "secret-password secret-token",
                            )
                                .into_response()
                        }
                    }
                }
            })
            .post({
                let statuses = statuses.clone();
                move || {
                    let statuses = statuses.clone();
                    async move {
                        (
                            StatusCode::from_u16(statuses.lock().unwrap().2).unwrap(),
                            "secret-password secret-token",
                        )
                    }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async {
        axum::serve(listener, mock).await.unwrap();
    });
    for (configured, credentials, upstream, status, code) in [
        (
            false,
            false,
            (200, 200, 200),
            503,
            "pocketbase_not_configured",
        ),
        (
            true,
            false,
            (200, 200, 200),
            503,
            "pocketbase_credentials_missing",
        ),
        (true, true, (400, 200, 200), 502, "pocketbase_auth_failed"),
        (true, true, (401, 200, 200), 502, "pocketbase_auth_failed"),
        (
            true,
            true,
            (200, 404, 200),
            502,
            "pocketbase_collection_missing",
        ),
        (true, true, (200, 403, 200), 502, "pocketbase_access_denied"),
        (
            true,
            true,
            (200, 200, 400),
            422,
            "pocketbase_upload_rejected",
        ),
        (
            true,
            true,
            (200, 200, 413),
            422,
            "pocketbase_upload_rejected",
        ),
        (true, true, (200, 200, 401), 502, "pocketbase_auth_failed"),
        (true, true, (200, 200, 409), 409, "lyrics_conflict"),
        (true, true, (200, 200, 500), 503, "pocketbase_unavailable"),
        (true, true, (200, 429, 200), 503, "pocketbase_unavailable"),
    ] {
        *statuses.lock().unwrap() = upstream;
        let storage = configured.then(|| {
            Storage::new(
                &base,
                credentials.then(|| ("test@example.com".into(), "secret-password".into())),
            )
            .unwrap()
        });
        let store = Arc::new(Store {
            storage,
            credentials: None,
            sessions: Mutex::new(HashMap::from([(
                "test-session".into(),
                Session {
                    csrf: "test-csrf".into(),
                    expires: Instant::now() + SESSION_TTL,
                },
            )])),
            attempts: Mutex::new((Instant::now(), 0)),
            writes: AsyncMutex::new(()),
            secure: true,
        });
        let app: Router = router(store);
        let response = call(
            &app,
            "PUT",
            "/admin/api/lyrics/abc123",
            serde_json::json!({"filename":"song.txt","text":"Hello"}),
            "spotifree_admin=test-session",
            "test-csrf",
        )
        .await;
        assert_eq!(response.status().as_u16(), status, "{code}");
        let bytes = to_bytes(response.into_body(), MAX_BODY).await.unwrap();
        let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(body["code"], code);
        assert!(!body["error"].as_str().unwrap().is_empty());
        assert!(!String::from_utf8_lossy(&bytes).contains("secret-"));
        // No session: storage configuration details must remain private.
        assert_eq!(
            call(
                &app,
                "PUT",
                "/admin/api/lyrics/abc123",
                serde_json::json!({"filename":"song.txt","text":"Hello"}),
                "",
                ""
            )
            .await
            .status(),
            401
        );
    }
    // Public collection works, but admin list needs the missing private drafts collection.
    *statuses.lock().unwrap() = (200, 200, 200);
    let store = Arc::new(Store {
        storage: Some(
            Storage::new(
                &base,
                Some(("test@example.com".into(), "secret-password".into())),
            )
            .unwrap(),
        ),
        credentials: None,
        sessions: Mutex::new(HashMap::from([(
            "test-session".into(),
            Session {
                csrf: "test-csrf".into(),
                expires: Instant::now() + SESSION_TTL,
            },
        )])),
        attempts: Mutex::new((Instant::now(), 0)),
        writes: AsyncMutex::new(()),
        secure: true,
    });
    assert!(store.storage.as_ref().unwrap().list().await.is_ok());
    let app: Router = router(store);
    let response = call(
        &app,
        "GET",
        "/admin/api/lyrics",
        serde_json::Value::Null,
        "spotifree_admin=test-session",
        "",
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let bytes = to_bytes(response.into_body(), MAX_BODY).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["code"], "pocketbase_draft_collection_missing");
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .contains("update_collections.py")
    );
    assert!(!String::from_utf8_lossy(&bytes).contains("secret-"));
    task.abort();
    // A closed listener gives deterministic connection failure, without network access.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let storage = Storage::new(&base, None).unwrap();
    assert_eq!(
        storage.find("abc123").await.err().unwrap().details().1,
        "pocketbase_connection_failed"
    );
}

#[tokio::test]
async fn user_tokens_cannot_write_lyrics_and_contributor_routes_are_removed() {
    let store = Arc::new(Store {
        storage: None,
        credentials: None,
        sessions: Mutex::new(HashMap::new()),
        attempts: Mutex::new((Instant::now(), 0)),
        writes: AsyncMutex::new(()),
        secure: true,
    });
    let app: Router = router(store);
    for method in ["PUT", "DELETE"] {
        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(method)
                    .uri("/admin/api/lyrics/abc123")
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::AUTHORIZATION, "Bearer blexsy-user-token")
                    .header("x-admin-request", "1")
                    .body(Body::from(r#"{"filename":"song.txt","text":"Hello"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
    for path in ["/admin/api/submissions", "/admin/api/submissions/abc123"] {
        assert_eq!(
            call(&app, "GET", path, serde_json::Value::Null, "", "")
                .await
                .status(),
            StatusCode::NOT_FOUND
        );
    }
    for path in [
        "/dashboard",
        "/dashboard/",
        "/dashboard/index.html",
        "/contribute/api/submissions",
    ] {
        let response = super::super::reject_unknown_api(path)
            .expect("retired routes must not serve stale frontend files");
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}

#[test]
fn uploads_reject_unsafe_and_invalid_content() {
    assert!(parse("../song.txt", "words").is_err());
    assert!(parse("song.html", "words").is_err());
    assert!(parse("song.txt", "\0").is_err());
    assert!(parse("song.lrc", "words").is_err());
    assert!(parse("song.txt", &"x".repeat(256 * 1024 + 1)).is_err());
    assert_eq!(
        parse("song.txt", "  hello  ").unwrap().plain.as_deref(),
        Some("hello")
    );
    assert_eq!(
        super::super::cache_control("/admin/api/login"),
        "private, no-store"
    );
    assert_eq!(
        super::super::cache_control("/v1/track/abc123/lyrics"),
        "private, no-store"
    );
}
