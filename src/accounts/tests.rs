use super::*;
fn call(db: &mut Connection, method: &str, path: &str, token: &str, body: Value) -> ApiResult {
    dispatch(db, method, path, Some(token), body, Page::default())
}
fn login(db: &mut Connection, name: &str) -> Value {
    let body = json!({"username":name,"password":"long-test-password","device_name":"PC"});
    if db
        .query_row("SELECT count(*) FROM users WHERE username=?", [name], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap()
        == 0
    {
        dispatch(
            db,
            "POST",
            "/v1/auth/register",
            None,
            body.clone(),
            Page::default(),
        )
        .unwrap();
    }
    dispatch(db, "POST", "/v1/auth/login", None, body, Page::default()).unwrap()
}
fn song(id: &str) -> Value {
    json!({"source":"youtube","id":id,"name":"Song","artists":["Artist","Artist"]})
}
#[test]
fn collections_stats_order_and_devices_are_private() {
    let store = Store::open(":memory:").unwrap();
    let mut db = store.db.lock().unwrap();
    let a = login(&mut db, "alice");
    let b = login(&mut db, "bob");
    let token = a["token"].as_str().unwrap();
    let other = b["token"].as_str().unwrap();
    for _ in 0..2 {
        call(
            &mut db,
            "PUT",
            "/v1/me/tracks",
            token,
            json!({"track":song("dQw4w9WgXcQ")}),
        )
        .unwrap();
    }
    let liked = call(&mut db, "GET", "/v1/me/tracks", token, json!({})).unwrap();
    assert_eq!(liked["items"].as_array().unwrap().len(), 1);
    assert_eq!(liked["items"][0]["track"]["source"], "youtube");
    assert_eq!(
        call(&mut db, "GET", "/v1/me/tracks", other, json!({})).unwrap()["items"],
        json!([])
    );
    let album = json!({"id":"4aawyAB9vmqN3uQ7FjRGTy","name":"Album","artists":["Artist"]});
    call(
        &mut db,
        "PUT",
        "/v1/me/albums",
        token,
        json!({"album":album}),
    )
    .unwrap();
    assert_eq!(
        call(&mut db, "GET", "/v1/me/albums", token, json!({})).unwrap()["items"][0]["album"]["name"],
        "Album"
    );
    for (event, id) in [
        ("event1", "dQw4w9WgXcQ"),
        ("event2", "dQw4w9WgXcQ"),
        ("event3", "abcdefghijk"),
        ("event3", "abcdefghijk"),
    ] {
        call(
            &mut db,
            "POST",
            "/v1/me/history",
            token,
            json!({"event_id":event,"track":song(id),"played_at":now()}),
        )
        .unwrap();
    }
    let paged_history = dispatch(
        &mut db,
        "GET",
        "/v1/me/history",
        Some(token),
        json!({}),
        Page {
            limit: Some(1),
            offset: Some(0),
        },
    )
    .unwrap();
    assert_eq!(paged_history["items"].as_array().unwrap().len(), 1);
    assert_eq!(paged_history["total"], 3);
    assert_eq!(
        call(&mut db, "GET", "/v1/me/history", other, json!({})).unwrap()["total"],
        0
    );
    let stats = call(&mut db, "GET", "/v1/me/stats", token, json!({})).unwrap();
    assert_eq!(stats["total_plays"], 3);
    assert_eq!(stats["top_tracks"][0]["play_count"], 2);
    assert_eq!(stats["top_artists"][0]["play_count"], 3);
    assert_eq!(
        call(&mut db, "GET", "/v1/me/stats", other, json!({})).unwrap()["total_plays"],
        0
    );
    call(&mut db, "DELETE", "/v1/me/history", token, json!({})).unwrap();
    assert_eq!(
        call(&mut db, "GET", "/v1/me/history", token, json!({})).unwrap()["total"],
        0
    );
    let list = call(
        &mut db,
        "POST",
        "/v1/me/playlists",
        token,
        json!({"name":"List","description":"Custom","image":"https://example.com/cover.jpg"}),
    )
    .unwrap();
    let path = format!("/v1/me/playlists/{}", list["id"].as_str().unwrap());
    for id in ["dQw4w9WgXcQ", "abcdefghijk", "12345678901"] {
        call(
            &mut db,
            "POST",
            &format!("{path}/tracks"),
            token,
            json!({"track":song(id)}),
        )
        .unwrap();
    }
    call(
        &mut db,
        "PUT",
        &format!("{path}/tracks/reorder"),
        token,
        json!({"range_start":0,"insert_before":3}),
    )
    .unwrap();
    let reordered = call(&mut db, "GET", &path, token, json!({})).unwrap();
    assert_eq!(reordered["items"][2]["track"]["id"], "dQw4w9WgXcQ");
    assert_eq!(reordered["description"], "Custom");
    let exported = call(&mut db, "GET", "/v1/me/export", token, json!({})).unwrap();
    assert_eq!(exported["profile"]["username"], "alice");
    assert_eq!(
        exported["playlists"][0]["tracks"].as_array().unwrap().len(),
        3
    );
    let kinds: Vec<&str> = exported["saved"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["kind"].as_str().unwrap())
        .collect();
    assert!(
        kinds.contains(&"track") && kinds.contains(&"album"),
        "{kinds:?}"
    );
    assert_eq!(exported["devices"].as_array().unwrap().len(), 1);
    assert!(exported["exported_at"].as_i64().unwrap() > 0);
    let text = exported.to_string();
    assert!(!text.contains("password"));
    assert!(!text.contains("token"));
    assert!(!text.contains("avatar_key"));
    assert!(
        call(&mut db, "GET", "/v1/me/export", other, json!({})).unwrap()["playlists"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        call(
            &mut db,
            "PUT",
            &format!("{path}/tracks/reorder"),
            token,
            json!({"range_start":99,"insert_before":0})
        )
        .is_err()
    );
    assert!(
        call(
            &mut db,
            "PUT",
            &format!("{path}/tracks/reorder"),
            other,
            json!({"range_start":0,"insert_before":0})
        )
        .is_err()
    );
    call(
        &mut db,
        "PATCH",
        &path,
        token,
        json!({"description":"Changed","image":null}),
    )
    .unwrap();
    assert!(
        call(
            &mut db,
            "PATCH",
            &path,
            token,
            json!({"image":"javascript:alert(1)"})
        )
        .is_err()
    );
    assert_eq!(
        call(&mut db, "GET", &path, token, json!({})).unwrap()["image"],
        Value::Null
    );
    let device_path = format!("/v1/me/devices/{}", a["device_id"].as_str().unwrap());
    assert!(call(&mut db, "DELETE", &device_path, other, json!({})).is_err());
    call(
        &mut db,
        "PATCH",
        &device_path,
        token,
        json!({"name":"My phone"}),
    )
    .unwrap();
    assert_eq!(
        call(&mut db, "GET", "/v1/me/devices", token, json!({})).unwrap()["items"][0]["name"],
        "My phone"
    );
    call(
        &mut db,
        "DELETE",
        "/v1/me/tracks",
        token,
        json!({"id":"dQw4w9WgXcQ"}),
    )
    .unwrap();
    call(
        &mut db,
        "DELETE",
        "/v1/me/albums",
        token,
        json!({"id":"4aawyAB9vmqN3uQ7FjRGTy"}),
    )
    .unwrap();
    assert_eq!(
        call(&mut db, "GET", "/v1/me/tracks", token, json!({})).unwrap()["items"],
        json!([])
    );
    assert!(track(&json!({"source":"youtube","id":"bad"})).is_err());
    assert!(track(&json!({"source":"other","id":"dQw4w9WgXcQ"})).is_err());
    assert!(track(&json!({"source":null,"id":"dQw4w9WgXcQ"})).is_err());
}
#[test]
fn offline_owner_is_released_so_other_devices_stop_mirroring() {
    let store = Store::open(":memory:").unwrap();
    let mut db = store.db.lock().unwrap();
    let pc = login(&mut db, "alice");
    let phone = login(&mut db, "alice");
    let p = phone["token"].as_str().unwrap();
    let c = pc["token"].as_str().unwrap();
    let state = json!({"track":song("dQw4w9WgXcQ"),"youtube_id":"dQw4w9WgXcQ","position_ms":5000,"playing":true,"queue":[],"volume":1.0,"shuffle":false,"repeat":"off"});
    call(
        &mut db,
        "PUT",
        "/v1/me/player",
        c,
        json!({"revision":0,"state":state}),
    )
    .unwrap();
    let owned = call(&mut db, "GET", "/v1/me/player", p, json!({})).unwrap();
    assert_eq!(owned["device_id"], pc["device_id"]);
    assert_eq!(owned["state"]["playing"], json!(true));

    // The PC stops pinging: after the online window the server must release ownership.
    db.execute(
        "UPDATE sessions SET last_seen=unixepoch()-600 WHERE id=?",
        [pc["device_id"].as_str().unwrap()],
    )
    .unwrap();
    let released = call(&mut db, "GET", "/v1/me/player", p, json!({})).unwrap();
    assert_eq!(released["device_id"], Value::Null);
    assert_eq!(released["state"]["playing"], json!(false));
    assert!(released["revision"].as_i64().unwrap() > owned["revision"].as_i64().unwrap());

    // Any device may now claim playback without a 409 from the dead owner.
    let claimed = call(
        &mut db,
        "PUT",
        "/v1/me/player/device",
        p,
        json!({"revision":released["revision"],"device_id":phone["device_id"]}),
    )
    .unwrap();
    assert_eq!(claimed["device_id"], phone["device_id"]);
}
#[test]
fn retired_commands_do_not_affect_device_handoff() {
    let store = Store::open(":memory:").unwrap();
    let mut db = store.db.lock().unwrap();
    let phone = login(&mut db, "alice");
    let pc = login(&mut db, "alice");
    let bob = login(&mut db, "bob");
    let p = phone["token"].as_str().unwrap();
    let c = pc["token"].as_str().unwrap();
    let state = json!({"track":song("dQw4w9WgXcQ"),"youtube_id":"dQw4w9WgXcQ","position_ms":12345,"playing":true,"queue":[],"volume":0.5,"shuffle":true,"repeat":"track"});
    call(
        &mut db,
        "PUT",
        "/v1/me/player",
        c,
        json!({"revision":0,"state":state}),
    )
    .unwrap();
    for (method, path) in [
        ("POST", "/v1/me/player/commands"),
        ("GET", "/v1/me/player/commands"),
        ("DELETE", "/v1/me/player/commands/old-command"),
    ] {
        assert_eq!(
            call(&mut db, method, path, p, json!({})).unwrap_err().0,
            StatusCode::GONE
        );
    }
    // Other accounts cannot receive playback ownership; stale transfers fail too.
    assert!(
        call(
            &mut db,
            "PUT",
            "/v1/me/player/device",
            p,
            json!({"revision":1,"device_id":bob["device_id"]})
        )
        .is_err()
    );
    assert_eq!(
        call(
            &mut db,
            "PUT",
            "/v1/me/player/device",
            p,
            json!({"revision":0,"device_id":phone["device_id"]})
        )
        .unwrap_err()
        .0,
        StatusCode::CONFLICT
    );
    call(
        &mut db,
        "PUT",
        "/v1/me/player/device",
        p,
        json!({"revision":1,"device_id":phone["device_id"]}),
    )
    .unwrap();
    let transferred = call(&mut db, "GET", "/v1/me/player", p, json!({})).unwrap();
    assert_eq!(transferred["device_id"], phone["device_id"]);
    let mut expected_state = state.clone();
    expected_state["track"] = track(&expected_state["track"]).unwrap();
    for (key, value) in [
        ("radio_enabled", json!(false)),
        ("radio_seed", Value::Null),
        ("remote_queue", json!(false)),
        ("remote_radio", json!(false)),
        ("transport", json!(false)),
        ("selection", json!(false)),
    ] {
        expected_state[key] = value;
    }
    assert_eq!(transferred["state"], expected_state);
    assert_eq!(transferred["revision"], 2);
    assert_eq!(
        call(
            &mut db,
            "PUT",
            "/v1/me/player",
            c,
            json!({"revision":2,"state":state})
        )
        .unwrap_err()
        .0,
        StatusCode::CONFLICT
    );
    let revoke = format!("/v1/me/devices/{}", phone["device_id"].as_str().unwrap());
    call(&mut db, "DELETE", &revoke, c, json!({})).unwrap();
    assert!(call(&mut db, "GET", "/v1/me", p, json!({})).is_err());
    let stopped = call(&mut db, "GET", "/v1/me/player", c, json!({})).unwrap();
    assert!(stopped["device_id"].is_null());
    assert_eq!(stopped["state"]["playing"], false);
}

#[test]
fn migration_preserves_legacy_playlist_order_and_metadata() {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE TABLE playlists(id TEXT PRIMARY KEY,user_id TEXT,name TEXT,created_at INTEGER);
        CREATE TABLE playlist_tracks(playlist_id TEXT,track_id TEXT,metadata TEXT,added_at INTEGER,PRIMARY KEY(playlist_id,track_id));
        INSERT INTO playlists VALUES('p','u','Old',123);
        INSERT INTO playlist_tracks VALUES('p','b','{}',2),('p','a','{}',1);").unwrap();
    for _ in 0..2 {
        library::migrate(&db).unwrap();
    }
    let ids: Vec<String> = db
        .prepare("SELECT track_id FROM playlist_tracks ORDER BY position")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(ids, vec!["a", "b"]);
    let description: String = db
        .query_row("SELECT description FROM playlists", [], |r| r.get(0))
        .unwrap();
    assert_eq!(description, "");
}

#[test]
fn favorite_artists_are_validated_paginated_private_and_persistent() {
    let path = std::env::temp_dir().join(format!("spotifree-artists-{}.db", random_id().unwrap()));
    let id = "06HL4z0CvFAxyc27GXpf02";
    let other_id = "1Xyo4u8uXC1ZmMpatF05PJ";
    let token;
    {
        let store = Store::open(path.to_str().unwrap()).unwrap();
        let mut db = store.db.lock().unwrap();
        let alice = login(&mut db, "alice");
        let bob = login(&mut db, "bob");
        token = alice["token"].as_str().unwrap().to_string();
        let other = bob["token"].as_str().unwrap();
        for body in [
            json!({}),
            json!({"artist":{"id":"bad","name":"Artist"}}),
            json!({"artist":{"id":id,"name":"   "}}),
            json!({"artist":{"id":id,"name":"Artist","image":"http://example.com/a.png"}}),
        ] {
            assert_eq!(
                call(&mut db, "PUT", "/v1/me/artists", &token, body)
                    .unwrap_err()
                    .0,
                StatusCode::BAD_REQUEST
            );
        }
        call(
            &mut db,
            "PUT",
            "/v1/me/artists",
            &token,
            json!({"artist":{"id":id,"name":"Original"}}),
        )
        .unwrap();
        db.execute(
            "UPDATE saved_items SET added_at=123 WHERE kind='artist'",
            [],
        )
        .unwrap();
        call(
            &mut db,
            "PUT",
            "/v1/me/artists",
            &token,
            json!({"artist":{"id":id,"name":"Updated","image":"https://example.com/a.png"}}),
        )
        .unwrap();
        let saved = call(&mut db, "GET", "/v1/me/artists", &token, json!({})).unwrap();
        assert_eq!(saved["items"].as_array().unwrap().len(), 1);
        assert_eq!(saved["items"][0]["added_at"], 123);
        assert_eq!(saved["items"][0]["artist"]["name"], "Updated");
        assert_eq!(
            saved["items"][0]["artist"]["uri"],
            format!("spotify:artist:{id}")
        );
        assert_eq!(
            call(&mut db, "GET", "/v1/me/artists", other, json!({})).unwrap()["items"],
            json!([])
        );
        call(&mut db, "DELETE", "/v1/me/artists", other, json!({"id":id})).unwrap();
        call(
            &mut db,
            "PUT",
            "/v1/me/artists",
            &token,
            json!({"artist":{"id":other_id,"name":"Another"}}),
        )
        .unwrap();
        let page = dispatch(
            &mut db,
            "GET",
            "/v1/me/artists",
            Some(&token),
            json!({}),
            Page {
                limit: Some(1),
                offset: Some(1),
            },
        )
        .unwrap();
        assert_eq!(page["items"].as_array().unwrap().len(), 1);
        assert_eq!(page["items"][0]["artist"]["id"], id);
    }
    {
        let store = Store::open(path.to_str().unwrap()).unwrap();
        let mut db = store.db.lock().unwrap();
        assert_eq!(
            call(&mut db, "GET", "/v1/me/artists", &token, json!({})).unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        for _ in 0..2 {
            call(
                &mut db,
                "DELETE",
                "/v1/me/artists",
                &token,
                json!({"id":id}),
            )
            .unwrap();
        }
        assert_eq!(
            call(&mut db, "GET", "/v1/me/artists", &token, json!({})).unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        call(
            &mut db,
            "DELETE",
            "/v1/me",
            &token,
            json!({"password":"long-test-password"}),
        )
        .unwrap();
        let remaining: i64 = db
            .query_row(
                "SELECT count(*) FROM saved_items WHERE kind='artist'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
    }
    std::fs::remove_file(path).unwrap();
}

async fn next_event(response: &mut reqwest::Response, buffer: &mut String) -> String {
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let Some(end) = buffer.find("\n\n") {
                return buffer.drain(..end + 2).collect();
            }
            buffer.push_str(&String::from_utf8_lossy(
                &response.chunk().await.unwrap().expect("stream ended"),
            ));
        }
    })
    .await
    .expect("event timed out")
}
#[tokio::test]
async fn sse_pushes_changes_reconnects_and_closes_on_revoke() {
    let store = Arc::new(Store::open(":memory:").unwrap());
    let (a, b, pc) = {
        let mut db = store.db.lock().unwrap();
        (
            login(&mut db, "alice"),
            login(&mut db, "bob"),
            login(&mut db, "alice"),
        )
    };
    let app: Router = router(store.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let client = reqwest::Client::new();
    let token = a["token"].as_str().unwrap();
    assert_eq!(
        client
            .get(format!("{base}/v1/me/events"))
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let mut stream = client
        .get(format!("{base}/v1/me/events"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    assert_eq!(stream.status(), StatusCode::OK);
    assert!(
        stream.headers()[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    assert_eq!(stream.headers()[header::CACHE_CONTROL], "private, no-store");
    let mut buffer = String::new();
    assert!(
        next_event(&mut stream, &mut buffer)
            .await
            .contains("event: sync")
    );
    let _ = store.events.send(
        authenticate(&store.db.lock().unwrap(), b["token"].as_str().unwrap())
            .unwrap()
            .0,
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), stream.chunk())
            .await
            .is_err()
    );
    assert!(
        client
            .put(format!("{base}/v1/me/tracks"))
            .bearer_auth(token)
            .json(&json!({"track":song("dQw4w9WgXcQ")}))
            .send()
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(
        next_event(&mut stream, &mut buffer)
            .await
            .contains("event: change")
    );
    let state = json!({"track":song("dQw4w9WgXcQ"),"youtube_id":"dQw4w9WgXcQ","position_ms":0,"playing":true,"queue":[]});
    client
        .put(format!("{base}/v1/me/player"))
        .bearer_auth(token)
        .json(&json!({"revision":0,"state":state}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert!(
        next_event(&mut stream, &mut buffer)
            .await
            .contains("event: change")
    );
    for (method, path) in [
        (Method::POST, "/v1/me/player/commands"),
        (Method::GET, "/v1/me/player/commands"),
        (Method::DELETE, "/v1/me/player/commands/old-command"),
    ] {
        assert_eq!(
            client
                .request(method, format!("{base}{path}"))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::GONE
        );
    }
    let mut target_stream = client
        .get(format!("{base}/v1/me/events"))
        .bearer_auth(pc["token"].as_str().unwrap())
        .send()
        .await
        .unwrap();
    let mut target_buffer = String::new();
    next_event(&mut target_stream, &mut target_buffer).await;
    client
        .put(format!("{base}/v1/me/player/device"))
        .bearer_auth(token)
        .json(&json!({"revision":1,"device_id":pc["device_id"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    let pushed = next_event(&mut stream, &mut buffer).await;
    assert!(pushed.contains(pc["device_id"].as_str().unwrap()));
    assert!(!pushed.contains("commands"));
    let target_event = next_event(&mut target_stream, &mut target_buffer).await;
    assert!(
        target_event.contains("event: change")
            && target_event.contains(pc["device_id"].as_str().unwrap())
    );
    let mut reconnect = client
        .get(format!("{base}/v1/me/events"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    let resync = next_event(&mut reconnect, &mut String::new()).await;
    assert!(resync.contains("event: sync") && resync.contains(pc["device_id"].as_str().unwrap()));
    assert!(!resync.contains("commands"));
    client
        .delete(format!(
            "{base}/v1/me/devices/{}",
            a["device_id"].as_str().unwrap()
        ))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert!(
        next_event(&mut stream, &mut buffer)
            .await
            .contains("event: revoked")
    );
    task.abort();
}

#[test]
fn profile_avatar_fields_password_change_and_account_delete() {
    let store = Store::open(":memory:").unwrap();
    let mut db = store.db.lock().unwrap();
    let phone = login(&mut db, "alice");
    let pc = login(&mut db, "alice");
    let p = phone["token"].as_str().unwrap();
    let c = pc["token"].as_str().unwrap();

    // Update avatar_url and avatar_seed via PATCH /v1/me
    assert!(call(&mut db, "PATCH", "/v1/me", p, json!({})).is_err());
    assert!(
        call(
            &mut db,
            "PATCH",
            "/v1/me",
            p,
            json!({"avatar_url":"javascript:alert(1)"})
        )
        .is_err()
    );
    assert!(call(&mut db, "PATCH", "/v1/me", p, json!({"avatar_seed":"   "})).is_err());
    let updated = call(
        &mut db,
        "PATCH",
        "/v1/me",
        p,
        json!({"avatar_url":"https://cdn.example.com/a.png","avatar_seed":"  seed-123  "}),
    )
    .unwrap();
    assert_eq!(updated["avatar_url"], "https://cdn.example.com/a.png");
    assert_eq!(updated["avatar_seed"], "seed-123");

    let cleared = call(
        &mut db,
        "PATCH",
        "/v1/me",
        p,
        json!({"avatar_url":null,"avatar_seed":null}),
    )
    .unwrap();
    assert!(cleared["avatar_url"].is_null());
    assert!(cleared["avatar_seed"].is_null());

    // Change password: wrong current fails, short fails, valid revokes other sessions
    assert_eq!(
        call(
            &mut db,
            "PATCH",
            "/v1/me/password",
            p,
            json!({"current_password":"wrong-password","new_password":"brand-new-password-1"})
        )
        .unwrap_err()
        .0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        call(
            &mut db,
            "PATCH",
            "/v1/me/password",
            p,
            json!({"current_password":"long-test-password","new_password":"short"})
        )
        .unwrap_err()
        .0,
        StatusCode::BAD_REQUEST
    );
    call(
        &mut db,
        "PATCH",
        "/v1/me/password",
        p,
        json!({"current_password":"long-test-password","new_password":"brand-new-password-1"}),
    )
    .unwrap();
    assert!(call(&mut db, "GET", "/v1/me", p, json!({})).is_ok());
    assert_eq!(
        call(&mut db, "GET", "/v1/me", c, json!({})).unwrap_err().0,
        StatusCode::UNAUTHORIZED
    );
    // Old password rejected, new password accepted
    assert!(
        dispatch(
            &mut db,
            "POST",
            "/v1/auth/login",
            None,
            json!({"username":"alice","password":"long-test-password","device_name":"PC"}),
            Page::default()
        )
        .is_err()
    );
    let relogin = dispatch(
        &mut db,
        "POST",
        "/v1/auth/login",
        None,
        json!({"username":"alice","password":"brand-new-password-1","device_name":"PC"}),
        Page::default(),
    )
    .unwrap();
    let c2 = relogin["token"].as_str().unwrap();

    // Change password with revoke_other_sessions: false keeps other session
    call(
        &mut db,
        "PATCH",
        "/v1/me/password",
        p,
        json!({"current_password":"brand-new-password-1","new_password":"brand-new-password-2","revoke_other_sessions":false}),
    )
    .unwrap();
    assert!(call(&mut db, "GET", "/v1/me", c2, json!({})).is_ok());

    // Add playlist + track + history, then DELETE /v1/me cascades everything
    call(
        &mut db,
        "POST",
        "/v1/me/playlists",
        p,
        json!({"name":"Temp"}),
    )
    .unwrap();
    call(
        &mut db,
        "PUT",
        "/v1/me/tracks",
        p,
        json!({"track":song("dQw4w9WgXcQ")}),
    )
    .unwrap();
    assert_eq!(
        call(
            &mut db,
            "DELETE",
            "/v1/me",
            p,
            json!({"password":"wrong-password"})
        )
        .unwrap_err()
        .0,
        StatusCode::UNAUTHORIZED
    );
    call(
        &mut db,
        "DELETE",
        "/v1/me",
        p,
        json!({"password":"brand-new-password-2"}),
    )
    .unwrap();
    assert_eq!(
        call(&mut db, "GET", "/v1/me", p, json!({})).unwrap_err().0,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM users", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM playlists", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM saved_items", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn minio_rejects_ambiguous_endpoints_and_signed_redirects() {
    for endpoint in [
        "https://user:secret@example.com",
        "https://example.com?x=1",
        "https://example.com#x",
    ] {
        assert!(
            minio::Minio::new(endpoint, "avatars", "key", "secret", "us-east-1", None).is_err()
        );
    }
    let redirected = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let app = Router::new()
        .route(
            "/avatars/probe",
            axum::routing::any(|| async {
                axum::response::Redirect::temporary("/redirect-target")
            }),
        )
        .route(
            "/redirect-target",
            axum::routing::any({
                let redirected = redirected.clone();
                move || {
                    redirected.store(true, std::sync::atomic::Ordering::SeqCst);
                    async { StatusCode::OK }
                }
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let minio =
        minio::Minio::new(&endpoint, "avatars", "key", "secret", "us-east-1", None).unwrap();
    assert_eq!(
        minio
            .put("probe", Bytes::from_static(b"data"), "image/png")
            .await
            .unwrap_err()
            .0,
        StatusCode::BAD_GATEWAY
    );
    minio.delete("probe").await;
    assert!(!redirected.load(std::sync::atomic::Ordering::SeqCst));
    task.abort();
}

#[tokio::test]
async fn avatar_upload_rechecks_revoked_sessions_and_bounds_inflight_work() {
    let started = Arc::new(tokio::sync::Notify::new());
    let resume = Arc::new(tokio::sync::Notify::new());
    let deleted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let mock = Router::new().fallback({
        let (started, resume, deleted) = (started.clone(), resume.clone(), deleted.clone());
        move |method: Method| {
            let (started, resume, deleted) = (started.clone(), resume.clone(), deleted.clone());
            async move {
                if method == Method::PUT {
                    started.notify_one();
                    resume.notified().await;
                } else if method == Method::DELETE {
                    deleted.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                StatusCode::OK
            }
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let mock_task = tokio::spawn(async move { axum::serve(listener, mock).await.unwrap() });
    let minio =
        minio::Minio::new(&endpoint, "avatars", "key", "secret", "us-east-1", None).unwrap();
    let store = Arc::new(Store::open(":memory:").unwrap().with_minio(Some(minio)));
    let account = login(&mut store.db.lock().unwrap(), "alice");
    let app: Router = router(store.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/v1/me/avatar", listener.local_addr().unwrap());
    let api_task = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let upload = tokio::spawn(async move {
        reqwest::Client::new()
            .put(url)
            .bearer_auth(account["token"].as_str().unwrap())
            .body(b"\x89PNG\r\n\x1a\n1234".to_vec())
            .send()
            .await
            .unwrap()
    });
    tokio::time::timeout(Duration::from_secs(3), started.notified())
        .await
        .unwrap();
    assert_eq!(store.jobs.available_permits(), 3);
    store
        .db
        .lock()
        .unwrap()
        .execute("DELETE FROM sessions", [])
        .unwrap();
    resume.notify_one();
    let response = tokio::time::timeout(Duration::from_secs(3), upload)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(deleted.load(std::sync::atomic::Ordering::SeqCst));
    let avatar: Option<String> = store
        .db
        .lock()
        .unwrap()
        .query_row("SELECT avatar_url FROM users", [], |r| r.get(0))
        .unwrap();
    assert_eq!(avatar, None);
    assert_eq!(store.jobs.available_permits(), 4);
    api_task.abort();
    mock_task.abort();
}

#[tokio::test]
async fn minio_avatar_upload_replace_delete_and_account_cleanup() {
    use std::collections::HashMap;
    // Image magic byte checks
    assert_eq!(
        minio::detect_image(b"\x89PNG\r\n\x1a\nxxxx").unwrap(),
        ("image/png", "png")
    );
    assert_eq!(
        minio::detect_image(&[0xFF, 0xD8, 0xFF, 0xE0]).unwrap(),
        ("image/jpeg", "jpg")
    );
    assert_eq!(
        minio::detect_image(b"RIFF1234WEBPxxxx").unwrap(),
        ("image/webp", "webp")
    );
    assert!(minio::detect_image(b"").is_err());
    assert!(minio::detect_image(b"<svg onload=alert(1)>").is_err());

    // Mock MinIO HTTP server recording stored objects and verifying SigV4 headers
    let objects: Arc<Mutex<HashMap<String, (String, Vec<u8>)>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let objects_srv = objects.clone();
    let mock_app = Router::new().fallback(
        move |method: Method, uri: axum::http::Uri, headers: HeaderMap, body: Bytes| {
            let objects = objects_srv.clone();
            async move {
                let auth = headers
                    .get(header::AUTHORIZATION)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                assert!(
                    auth.starts_with("AWS4-HMAC-SHA256 Credential=testkey/"),
                    "missing SigV4: {auth}"
                );
                assert!(headers.get("x-amz-date").is_some());
                assert!(headers.get("x-amz-content-sha256").is_some());
                let path = uri.path().to_string();
                let mut map = objects.lock().unwrap();
                match method {
                    Method::PUT => {
                        let ct = headers
                            .get(header::CONTENT_TYPE)
                            .and_then(|v| v.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        map.insert(path, (ct, body.to_vec()));
                        StatusCode::OK
                    }
                    Method::DELETE => {
                        map.remove(&path);
                        StatusCode::NO_CONTENT
                    }
                    _ => StatusCode::METHOD_NOT_ALLOWED,
                }
            }
        },
    );
    let mock_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let minio_endpoint = format!("http://{}", mock_listener.local_addr().unwrap());
    let mock_task =
        tokio::spawn(async move { axum::serve(mock_listener, mock_app).await.unwrap() });

    let minio = minio::Minio::new(
        &minio_endpoint,
        "spotifree-avatars",
        "testkey",
        "testsecret",
        "us-east-1",
        Some("https://cdn.example.com/spotifree-avatars"),
    )
    .unwrap();

    // First verify unconfigured MinIO returns 503
    let unconfigured = Arc::new(Store::open(":memory:").unwrap().with_minio(None));
    let u_token = {
        let mut db = unconfigured.db.lock().unwrap();
        login(&mut db, "alice")["token"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let u_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let u_base = format!("http://{}", u_listener.local_addr().unwrap());
    let u_task =
        tokio::spawn(async move { axum::serve(u_listener, router(unconfigured)).await.unwrap() });
    let client = reqwest::Client::new();
    assert_eq!(
        client
            .put(format!("{u_base}/v1/me/avatar"))
            .bearer_auth(&u_token)
            .body(b"\x89PNG\r\n\x1a\n1234".to_vec())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    u_task.abort();

    // Now test configured MinIO
    let store = Arc::new(Store::open(":memory:").unwrap().with_minio(Some(minio)));
    let token = {
        let mut db = store.db.lock().unwrap();
        login(&mut db, "alice")["token"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let api_task = tokio::spawn(async move {
        axum::serve(
            listener,
            router(store).into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap()
    });

    // Reject SVG
    assert_eq!(
        client
            .put(format!("{base}/v1/me/avatar"))
            .bearer_auth(&token)
            .body(b"<svg/>".to_vec())
            .send()
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );

    // Upload PNG (>128 KiB to verify 2 MiB avatar body limit works!)
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.resize(200 * 1024, 0x42);
    let profile1: Value = client
        .put(format!("{base}/v1/me/avatar"))
        .bearer_auth(&token)
        .body(png)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let url1 = profile1["avatar_url"].as_str().unwrap().to_string();
    assert!(url1.starts_with("https://cdn.example.com/spotifree-avatars/avatars/"));
    assert!(url1.ends_with(".png"));
    assert_eq!(objects.lock().unwrap().len(), 1);
    assert_eq!(
        objects.lock().unwrap().values().next().unwrap().0,
        "image/png"
    );

    // Re-upload JPEG -> old PNG deleted, JPEG stored
    let profile2: Value = client
        .post(format!("{base}/v1/me/avatar"))
        .bearer_auth(&token)
        .body(vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10])
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let url2 = profile2["avatar_url"].as_str().unwrap().to_string();
    assert!(url2.ends_with(".jpg"));
    assert_ne!(url1, url2);
    assert_eq!(objects.lock().unwrap().len(), 1);
    assert_eq!(
        objects.lock().unwrap().values().next().unwrap().0,
        "image/jpeg"
    );

    // PATCH /v1/me sending the SAME avatar_url + new name must NOT delete the MinIO object
    client
        .patch(format!("{base}/v1/me"))
        .bearer_auth(&token)
        .json(&json!({"name":"Ari","avatar_url":url2}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(objects.lock().unwrap().len(), 1);

    // DELETE /v1/me/avatar clears avatar_url and removes object from MinIO
    let cleared: Value = client
        .delete(format!("{base}/v1/me/avatar"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(cleared["avatar_url"].is_null());
    assert_eq!(objects.lock().unwrap().len(), 0);

    // Upload WebP then DELETE /v1/me -> account deleted AND MinIO object cleaned up
    client
        .put(format!("{base}/v1/me/avatar"))
        .bearer_auth(&token)
        .body(b"RIFF1234WEBPdata".to_vec())
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(objects.lock().unwrap().len(), 1);
    client
        .delete(format!("{base}/v1/me"))
        .bearer_auth(&token)
        .json(&json!({"password":"long-test-password"}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    assert_eq!(objects.lock().unwrap().len(), 0);

    api_task.abort();
    mock_task.abort();
}
