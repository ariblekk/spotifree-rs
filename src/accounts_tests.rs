//! Run against disposable DB only: TEST_DATABASE_URL=... cargo test postgres_contract -- --ignored
use super::*;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use tower::ServiceExt;
async fn call(
    app: &Router,
    path: &str,
    method: &str,
    body: Value,
    token: &str,
) -> (StatusCode, Value) {
    let mut req = Request::builder()
        .uri(path)
        .method(method)
        .header("content-type", "application/json");
    if !token.is_empty() {
        req = req.header("authorization", format!("Bearer {token}"));
    }
    let response = app
        .clone()
        .oneshot(
            req.body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "private, no-store"
    );
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 4 * 1024 * 1024)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| json!({"raw":String::from_utf8_lossy(&bytes)})),
    )
}
async fn ok(app: &Router, path: &str, method: &str, body: Value, token: &str) -> Value {
    let (status, body) = call(app, path, method, body, token).await;
    assert_eq!(status, StatusCode::OK, "{path}: {body}");
    body
}
#[tokio::test]
async fn missing_database_returns_private_service_error() {
    assert!(super::super::postgres::healthy(None).await);
    let closed = sqlx::postgres::PgPoolOptions::new()
        .connect_lazy("postgresql://unused@127.0.0.1/unused")
        .unwrap();
    closed.close().await;
    assert!(!super::super::postgres::healthy(Some(&closed)).await);
    let app: Router = router(None).layer(axum::Extension(ConnectInfo(
        "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
    )));
    let (status, body) = call(&app, "/v1/me", "GET", json!({}), "").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(body["error"], "account storage not configured");
}

#[tokio::test]
async fn retired_remote_routes_do_not_require_storage_or_auth() {
    let app: Router = router(None).layer(axum::Extension(ConnectInfo(
        "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
    )));
    for path in [
        "/v1/me/player",
        "/v1/me/player/",
        "/v1/me/player/device",
        "/v1/me/player/playing",
        "/v1/me/player/selection",
        "/v1/me/player/remote",
        "/v1/me/player/commands",
        "/v1/me/player/commands/old-id/ack",
    ] {
        for method in ["GET", "PUT", "POST", "PATCH", "DELETE"] {
            for token in ["", "expired-token"] {
                let (status, body) = call(&app, path, method, json!({}), token).await;
                assert_eq!(status, StatusCode::GONE, "{method} {path}");
                assert_eq!(body["code"], "remote_playback_deprecated");
                assert_eq!(body["deprecated"], true);
                assert_eq!(body["retryable"], false);
                assert!(body["error"].is_string());
                assert!(body.get("state").is_none());
            }
        }
    }
    for path in ["/v1/me/events", "/v1/me/playerish"] {
        assert_eq!(
            call(&app, path, "GET", json!({}), "").await.0,
            StatusCode::SERVICE_UNAVAILABLE
        );
    }
}

#[tokio::test]
#[ignore = "requires disposable PostgreSQL TEST_DATABASE_URL; creates isolated schema"]
async fn postgres_contract() {
    let (pool, admin, schema) = super::super::postgres::test_pool().await;
    assert!(super::super::postgres::healthy(Some(&pool)).await);
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT tablename FROM pg_tables WHERE schemaname=current_schema() ORDER BY tablename",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        tables,
        [
            "_sqlx_migrations",
            "account_devices",
            "account_records",
            "account_sessions",
            "accounts",
            "auth_attempts",
            "lyrics_drafts",
            "published_lyrics"
        ]
    );
    let app: Router = router(Some(pool.clone())).layer(axum::Extension(ConnectInfo(
        "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
    )));
    assert_eq!(
        call(&app, "/v1/me", "GET", json!({}), "").await.0,
        StatusCode::UNAUTHORIZED
    );
    let credentials =
        json!({"username":"alice","password":"password-123456","device_name":"Phone"});
    let alice = ok(&app, "/v1/auth/register", "POST", credentials.clone(), "").await;
    let token = alice["token"].as_str().unwrap();
    for path in ["/v1/me/password", "/v1/me/avatar"] {
        let (status, body) = call(&app, path, "POST", json!({}), token).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED, "{path}: {body}");
    }
    assert_eq!(alice["user"]["id"], alice["id"]);
    assert_eq!(alice["token_type"], "Bearer");
    assert!((alice["expires_at"].as_i64().unwrap() - now() - 30 * 86400).abs() < 3);
    assert_eq!(
        call(&app, "/v1/auth/register", "POST", credentials.clone(), "")
            .await
            .0,
        StatusCode::CONFLICT
    );
    assert_eq!(
        ok(&app, "/v1/me", "GET", json!({}), token).await["username"],
        "alice"
    );
    assert_eq!(ok(&app,"/v1/me","PATCH",json!({"name":"Alice Edited","avatar_seed":"seed","avatar_url":"https://example.com/avatar.png"}),token).await["name"],"Alice Edited");
    assert_eq!(
        call(
            &app,
            "/v1/me",
            "PATCH",
            json!({"name":"é".repeat(51)}),
            token
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(&app, "/v1/me/tracks?limit=101", "GET", json!({}), token)
            .await
            .0,
        StatusCode::BAD_REQUEST
    );
    let png = b"\x89PNG\r\n\x1a\nraw";
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/me/avatar")
                .method("PUT")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(png.as_slice()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/v1/me/avatar")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(
        to_bytes(response.into_body(), 100).await.unwrap().as_ref(),
        png
    );
    ok(&app, "/v1/me/avatar", "DELETE", json!({}), token).await;
    let track = json!({"id":"23NgAzXBCwZdtwBn5hQzD5","name":"Song","artists":["Singer"]});
    for _ in 0..2 {
        ok(&app, "/v1/me/tracks", "PUT", json!({"track":track}), token).await;
    }
    let saved = ok(&app, "/v1/me/tracks", "GET", json!({}), token).await;
    assert_eq!(saved["items"].as_array().unwrap().len(), 1);
    assert_eq!(saved["items"][0]["track"]["name"], "Song");
    let list = ok(
        &app,
        "/v1/me/playlists",
        "POST",
        json!({"name":"Mix"}),
        token,
    )
    .await;
    let path = format!("/v1/me/playlists/{}", list["id"].as_str().unwrap());
    ok(
        &app,
        &format!("{path}/tracks"),
        "POST",
        json!({"track":track}),
        token,
    )
    .await;
    let bob = ok(
        &app,
        "/v1/auth/register",
        "POST",
        json!({"username":"bob","password":"password-123456"}),
        "",
    )
    .await;
    assert_eq!(
        call(
            &app,
            &path,
            "GET",
            json!({}),
            bob["token"].as_str().unwrap()
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    let second = json!({"id":"4uLU6hMCjMI75M1A2tKUQC","name":"Second","artists":["Singer"]});
    ok(
        &app,
        &format!("{path}/tracks"),
        "POST",
        json!({"track":second}),
        token,
    )
    .await;
    ok(
        &app,
        &format!("{path}/tracks/reorder"),
        "PUT",
        json!({"range_start":0,"insert_before":2}),
        token,
    )
    .await;
    assert_eq!(
        ok(&app, &path, "GET", json!({}), token).await["items"][0]["track"]["name"],
        "Second"
    );
    for _ in 0..2 {
        ok(
            &app,
            "/v1/me/history",
            "POST",
            json!({"event_id":"event1","track":track}),
            token,
        )
        .await;
    }
    assert_eq!(
        ok(&app, "/v1/me/history", "GET", json!({}), token).await["total"],
        1
    );
    assert_eq!(
        ok(&app, "/v1/me/stats", "GET", json!({}), token).await["total_plays"],
        1
    );
    let pc = ok(
        &app,
        "/v1/auth/login",
        "POST",
        json!({"username":"ALICE","password":"password-123456","device_name":"PC"}),
        "",
    )
    .await;
    let legacy =
        record(json!({"device":pc["device_id"],"state":{"playing":true},"revision":4})).unwrap();
    let mut legacy = legacy;
    let mut connection = pool.acquire().await.unwrap();
    save(
        &mut connection,
        alice["id"].as_str().unwrap(),
        "playback",
        &mut legacy,
    )
    .await
    .unwrap();
    drop(connection);
    for path in [
        "/v1/me/player",
        "/v1/me/player/device",
        "/v1/me/player/playing",
        "/v1/me/player/selection",
        "/v1/me/player/remote",
        "/v1/me/player/commands",
    ] {
        let (status, body) = call(
            &app,
            path,
            "PUT",
            json!({"revision":4,"state":{"playing":false}}),
            token,
        )
        .await;
        assert_eq!(status, StatusCode::GONE);
        assert_eq!(body["code"], "remote_playback_deprecated");
    }
    let events = ok(&app, "/v1/me/events", "GET", json!({}), token).await;
    let events = events["raw"].as_str().unwrap();
    assert!(events.contains("event: sync"));
    assert!(!events.contains("\"player\""));
    let export = ok(&app, "/v1/me/export", "GET", json!({}), token).await;
    assert_eq!(export["profile"]["name"], "Alice Edited");
    assert!(export.get("player").is_none());
    ok(
        &app,
        "/v1/me/password",
        "PATCH",
        json!({"current_password":"password-123456","new_password":"new-password-123456"}),
        token,
    )
    .await;
    assert_eq!(
        call(
            &app,
            "/v1/me",
            "GET",
            json!({}),
            pc["token"].as_str().unwrap()
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
    ok(&app, "/v1/auth/logout", "POST", json!({}), token).await;
    let stored: Value = sqlx::query_scalar(
        "SELECT data FROM account_records WHERE user_id=$1 AND collection='playback' AND id=$2",
    )
    .bind(alice["id"].as_str().unwrap())
    .bind(&legacy.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        stored, legacy.data,
        "Retired playback must not mutate during SSE, export, password change, or logout"
    );
    assert_eq!(
        call(&app, "/v1/me", "GET", json!({}), token).await.0,
        StatusCode::UNAUTHORIZED
    );
    let storage = super::super::lyrics_storage::Storage::new(pool.clone());
    storage
        .save_draft("abc123", "song.lrc", "[00:01.00]Draft")
        .await
        .unwrap();
    assert!(storage.find("abc123").await.unwrap().is_none());
    assert_eq!(
        storage.draft("abc123").await.unwrap().unwrap().text,
        "[00:01.00]Draft"
    );
    storage
        .save("abc123", "song.lrc", "[00:01.00]Published")
        .await
        .unwrap();
    let row = storage.find("abc123").await.unwrap().unwrap();
    assert_eq!(storage.text(&row).await.unwrap(), "[00:01.00]Published");
    storage.delete_draft("abc123").await.unwrap();
    assert!(storage.draft("abc123").await.unwrap().is_none());
    assert_eq!(storage.list().await.unwrap().len(), 1);
    storage.delete("abc123").await.unwrap();
    for _ in 0..10 {
        assert_eq!(
            call(
                &app,
                "/v1/auth/login",
                "POST",
                json!({"username":"unknown","password":"wrong-password"}),
                ""
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(
        call(
            &app,
            "/v1/auth/login",
            "POST",
            json!({"username":"unknown","password":"wrong-password"}),
            ""
        )
        .await
        .0,
        StatusCode::TOO_MANY_REQUESTS
    );
    super::super::postgres::close_test_pool(pool, admin, &schema).await;
}
