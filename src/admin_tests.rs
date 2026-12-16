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
#[tokio::test]
#[ignore = "requires disposable PostgreSQL TEST_DATABASE_URL"]
async fn admin_upload_auth_csrf_replace_delete_and_persistence() {
    let (database, admin, schema) = super::super::postgres::test_pool().await;
    let key = [7u8; 32];
    let store = Arc::new(Store {
        storage: Some(super::super::lyrics_storage::Storage::new(database.clone())),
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
        store
            .storage
            .as_ref()
            .unwrap()
            .draft("abc123")
            .await
            .unwrap()
            .is_some(),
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
    // A failed draft deletion rolls back publication, preserving both versions.
    sqlx::raw_sql("CREATE FUNCTION reject_draft_delete() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'simulated delete failure'; END $$; CREATE TRIGGER reject_draft_delete BEFORE DELETE ON lyrics_drafts FOR EACH ROW EXECUTE FUNCTION reject_draft_delete();")
        .execute(&database).await.unwrap();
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
        500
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
    assert!(
        store
            .storage
            .as_ref()
            .unwrap()
            .draft("abc123")
            .await
            .unwrap()
            .is_some()
    );
    sqlx::raw_sql(
        "DROP TRIGGER reject_draft_delete ON lyrics_drafts; DROP FUNCTION reject_draft_delete();",
    )
    .execute(&database)
    .await
    .unwrap();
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
    assert!(
        store
            .storage
            .as_ref()
            .unwrap()
            .draft("abc123")
            .await
            .unwrap()
            .is_none()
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
    // Broken stored content must not silently fall back to a public provider.
    store
        .storage
        .as_ref()
        .unwrap()
        .save("abc123", "song.lrc", "no timestamps")
        .await
        .unwrap();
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
    super::super::postgres::close_test_pool(database, admin, &schema).await;
}
#[tokio::test]
async fn storage_errors_do_not_leak_database_secrets() {
    let error = super::super::lyrics_storage::Error::from(sqlx::Error::Protocol(
        "secret-password secret-token".into(),
    ));
    let response = storage_failure(error);
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let bytes = to_bytes(response.into_body(), MAX_BODY).await.unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(body["code"], "database_unavailable");
    assert!(!String::from_utf8_lossy(&bytes).contains("secret-"));
    assert_eq!(
        super::super::lyrics_storage::Error::NotConfigured
            .details()
            .0,
        StatusCode::SERVICE_UNAVAILABLE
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
