//! Local accounts and storage. No Spotify credentials, upstream requests, or audio.
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use argon2::{
    Argon2,
    password_hash::{PasswordHasher, PasswordVerifier, phc::PasswordHash},
};
use axum::{
    Extension, Router,
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, OriginalUri, Query, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[path = "accounts/auth.rs"]
mod auth;
#[path = "accounts/library.rs"]
mod library;
#[path = "accounts/live.rs"]
mod live;
#[path = "accounts/s3.rs"]
mod s3;

pub struct Store {
    db: Mutex<Connection>,
    jobs: Arc<tokio::sync::Semaphore>,
    auth_attempts: Mutex<auth::Attempts>,
    trusted_proxies: Vec<std::net::IpAddr>,
    events: tokio::sync::broadcast::Sender<String>,
    streams: Arc<tokio::sync::Semaphore>,
    s3: Option<s3::S3>,
}

type ApiResult = Result<Value, ApiError>;
#[derive(Debug)]
struct ApiError(StatusCode, &'static str);
impl From<rusqlite::Error> for ApiError {
    fn from(error: rusqlite::Error) -> Self {
        eprintln!("account database error: {error}");
        Self(StatusCode::INTERNAL_SERVER_ERROR, "storage request failed")
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (self.0, axum::Json(json!({"error": self.1}))).into_response();
        if self.0 == StatusCode::TOO_MANY_REQUESTS && self.1 == auth::LIMITED {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, "60".parse().unwrap());
        }
        response
    }
}
fn bad(message: &'static str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, message)
}
fn unauthorized() -> ApiError {
    ApiError(
        StatusCode::UNAUTHORIZED,
        "invalid or expired Spotifree session",
    )
}
fn missing() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "not found")
}
fn conflict() -> ApiError {
    ApiError(
        StatusCode::CONFLICT,
        "playback changed; fetch /v1/me/player before updating",
    )
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
fn random_id() -> Result<String, ApiError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "secure random generator unavailable",
        )
    })?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn digest(token: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(token.as_bytes()))
}

impl Store {
    pub fn open(path: &str) -> rusqlite::Result<Self> {
        let mut db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA foreign_keys=ON; PRAGMA journal_mode=WAL;
            CREATE TABLE IF NOT EXISTS users (
                id TEXT PRIMARY KEY, username TEXT NOT NULL UNIQUE,
                password TEXT NOT NULL, created_at INTEGER NOT NULL);
            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY, token_hash TEXT NOT NULL UNIQUE,
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                device_name TEXT NOT NULL, expires_at INTEGER NOT NULL, last_seen INTEGER NOT NULL);
            CREATE INDEX IF NOT EXISTS sessions_user ON sessions(user_id);
            CREATE TABLE IF NOT EXISTS playlists (
                id TEXT PRIMARY KEY, user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                name TEXT NOT NULL, created_at INTEGER NOT NULL);
            CREATE INDEX IF NOT EXISTS playlists_user ON playlists(user_id, created_at);
            CREATE TABLE IF NOT EXISTS playlist_tracks (
                playlist_id TEXT NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
                track_id TEXT NOT NULL, metadata TEXT NOT NULL, added_at INTEGER NOT NULL,
                PRIMARY KEY(playlist_id, track_id));
            CREATE TABLE IF NOT EXISTS history (
                user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
                event_id TEXT NOT NULL, metadata TEXT NOT NULL, played_at INTEGER NOT NULL,
                PRIMARY KEY(user_id, event_id));
            CREATE INDEX IF NOT EXISTS history_user_time ON history(user_id, played_at DESC);
            CREATE TABLE IF NOT EXISTS playback (
                user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
                device_id TEXT REFERENCES sessions(id) ON DELETE SET NULL,
                revision INTEGER NOT NULL DEFAULT 0, state TEXT NOT NULL DEFAULT '{}', updated_at INTEGER NOT NULL);")?;
        let tx = db.transaction()?;
        for (column, definition) in [
            ("name", "TEXT NOT NULL DEFAULT ''"),
            ("avatar_url", "TEXT"),
            ("avatar_seed", "TEXT"),
            ("avatar_key", "TEXT"),
            ("history_count", "INTEGER NOT NULL DEFAULT 0"),
        ] {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('users') WHERE name=?)",
                [column],
                |row| row.get(0),
            )?;
            if !exists {
                tx.execute_batch(&format!(
                    "ALTER TABLE users ADD COLUMN {column} {definition};"
                ))?;
                if column == "name" {
                    tx.execute_batch("UPDATE users SET name=username;")?;
                } else if column == "history_count" {
                    tx.execute_batch(
                        "UPDATE users SET history_count=(SELECT count(*) FROM history WHERE user_id=users.id);",
                    )?;
                }
            }
        }
        library::migrate(&tx)?;
        tx.commit()?;
        Ok(Self {
            db: Mutex::new(db),
            jobs: Arc::new(tokio::sync::Semaphore::new(4)),
            auth_attempts: Mutex::new(auth::Attempts::default()),
            trusted_proxies: auth::trusted_proxies(),
            events: tokio::sync::broadcast::channel(256).0,
            streams: Arc::new(tokio::sync::Semaphore::new(256)),
            s3: s3::S3::from_env(),
        })
    }

    #[cfg(test)]
    fn with_s3(mut self, s3: Option<s3::S3>) -> Self {
        self.s3 = s3;
        self
    }
}

pub fn router<S: Clone + Send + Sync + 'static>(store: Arc<Store>) -> Router<S> {
    let json_routes = Router::new()
        .route("/v1/auth/register", post(handle))
        .route("/v1/auth/login", post(handle))
        .route("/v1/auth/logout", post(handle))
        .route("/v1/me", get(handle).patch(handle).delete(handle))
        .route("/v1/me/password", axum::routing::patch(handle))
        .route("/v1/me/playlists", get(handle).post(handle))
        .route(
            "/v1/me/playlists/{id}",
            get(handle).patch(handle).delete(handle),
        )
        .route("/v1/me/playlists/{id}/tracks", post(handle))
        .route(
            "/v1/me/playlists/{id}/tracks/{track}",
            axum::routing::delete(handle),
        )
        .route("/v1/me/history", get(handle).post(handle).delete(handle))
        .route("/v1/me/devices", get(handle))
        .route("/v1/me/player", get(handle).put(handle))
        .route("/v1/me/player/device", put(handle))
        .route("/v1/me/player/selection", put(handle))
        .route("/v1/me/player/playing", put(handle))
        .route("/v1/me/player/remote", put(handle))
        .route("/v1/me/tracks", get(handle).put(handle).delete(handle))
        .route("/v1/me/albums", get(handle).put(handle).delete(handle))
        .route("/v1/me/artists", get(handle).put(handle).delete(handle))
        .route("/v1/me/stats", get(handle))
        .route("/v1/me/export", get(handle))
        .route("/v1/me/playlists/{id}/tracks/reorder", put(handle))
        .route(
            "/v1/me/devices/{id}",
            axum::routing::patch(handle).delete(handle),
        )
        .route("/v1/me/player/commands", get(handle).post(handle))
        .route("/v1/me/player/commands/{id}", axum::routing::delete(handle))
        .route("/v1/me/events", get(live::events))
        .layer(DefaultBodyLimit::max(128 * 1024));
    let avatar_routes = Router::new()
        .route(
            "/v1/me/avatar",
            put(s3::upload_avatar)
                .post(s3::upload_avatar)
                .delete(s3::delete_avatar),
        )
        .layer(DefaultBodyLimit::max(s3::MAX_AVATAR_BYTES));
    json_routes.merge(avatar_routes).with_state(store)
}

pub fn known_path(path: &str) -> bool {
    if matches!(
        path,
        "/v1/auth/register"
            | "/v1/auth/login"
            | "/v1/auth/logout"
            | "/v1/me"
            | "/v1/me/password"
            | "/v1/me/avatar"
            | "/v1/me/playlists"
            | "/v1/me/history"
            | "/v1/me/devices"
            | "/v1/me/player"
            | "/v1/me/player/device"
            | "/v1/me/player/selection"
            | "/v1/me/player/playing"
            | "/v1/me/player/remote"
            | "/v1/me/tracks"
            | "/v1/me/albums"
            | "/v1/me/artists"
            | "/v1/me/stats"
            | "/v1/me/export"
            | "/v1/me/events"
            | "/v1/me/player/commands"
    ) {
        return true;
    }
    for prefix in ["/v1/me/devices/", "/v1/me/player/commands/"] {
        if let Some(id) = path.strip_prefix(prefix) {
            return identifier(id);
        }
    }
    let Some(tail) = path.strip_prefix("/v1/me/playlists/") else {
        return false;
    };
    let parts: Vec<_> = tail.split('/').collect();
    match parts.as_slice() {
        [id] | [id, "tracks"] => identifier(id),
        [id, "tracks", track] => identifier(id) && identifier(track),
        _ => false,
    }
}

#[derive(Default, Deserialize)]
struct Page {
    limit: Option<usize>,
    offset: Option<usize>,
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| v.len() <= 128)
        .map(str::to_string)
}

async fn handle(
    State(store): State<Arc<Store>>,
    method: Method,
    OriginalUri(uri): OriginalUri,
    Query(page): Query<Page>,
    peer: Option<Extension<ConnectInfo<std::net::SocketAddr>>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<axum::Json<Value>, ApiError> {
    let path = uri.path().to_string();
    let token = bearer(&headers);
    let input = if body.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(&body).map_err(|_| bad("invalid JSON"))?
    };
    if path == "/v1/auth/login"
        || path == "/v1/auth/register"
        || path == "/v1/me/password"
        || (path == "/v1/me" && method == Method::DELETE)
    {
        let mut attempts = store
            .auth_attempts
            .lock()
            .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "storage unavailable"))?;
        let peer = peer
            .ok_or(ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "client address unavailable",
            ))?
            .0
            .0;
        let ip = auth::client_ip(peer.ip(), &headers, &store.trusted_proxies);
        let time = Instant::now();
        attempts.check(format!("ip:{ip}"), 30, time)?;
        if path == "/v1/auth/login" {
            attempts.check(format!("login:{}", username(&input)?), 10, time)?;
        }
    }
    let permit = store
        .jobs
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError(StatusCode::TOO_MANY_REQUESTS, "storage busy; retry later"))?;
    let store_bg = store.clone();
    let (result, cleanup_key) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut db = store_bg
            .db
            .lock()
            .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "storage unavailable"))?;
        let mut user = token
            .as_deref()
            .and_then(|t| authenticate(&db, t).ok())
            .map(|a| a.0);
        let mut cleanup_key = None;
        let result = dispatch_with_cleanup(
            &mut db,
            method.as_str(),
            &path,
            token.as_deref(),
            input,
            page,
            &mut cleanup_key,
        );
        if path == "/v1/auth/login" {
            user = result
                .as_ref()
                .ok()
                .and_then(|v| v["token"].as_str())
                .and_then(|t| authenticate(&db, t).ok())
                .map(|a| a.0);
        }
        if result.is_ok() && method != Method::GET {
            if let Some(user) = user {
                let _ = store_bg.events.send(user);
            }
        }
        Ok::<(ApiResult, Option<String>), ApiError>((result, cleanup_key))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage task failed"))??;
    if let (Some(s3), Some(key)) = (&store.s3, cleanup_key) {
        s3.delete(&key).await;
    }
    result.map(axum::Json)
}

fn text<'a>(data: &'a Value, field: &str, max: usize) -> Result<&'a str, ApiError> {
    data.get(field)
        .and_then(Value::as_str)
        .filter(|v| !v.trim().is_empty() && v.len() <= max && !v.chars().any(char::is_control))
        .ok_or_else(|| bad("missing or invalid text field"))
}
fn username(input: &Value) -> Result<String, ApiError> {
    let value = text(input, "username", 32)?.to_ascii_lowercase();
    if value.len() < 3
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(bad("username must be 3-32 letters, digits, or underscores"));
    }
    Ok(value)
}
fn identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 64
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
fn track(data: &Value) -> Result<Value, ApiError> {
    let id = text(data, "id", 22)?;
    let source = data
        .get("source")
        .map_or(Some("spotify"), Value::as_str)
        .ok_or_else(|| bad("invalid track source"))?;
    match source {
        "spotify" if id.len() == 22 && id.bytes().all(|b| b.is_ascii_alphanumeric()) => {}
        "youtube" if id.len() == 11 && identifier(id) => {}
        _ => {
            return Err(bad(
                "source must be spotify (22-character ID) or youtube (11-character ID)",
            ));
        }
    }
    let name = text(data, "name", 500)?;
    let artists = data["artists"]
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 30)
        .ok_or_else(|| bad("artists must be a nonempty array"))?;
    if artists.iter().any(|v| {
        v.as_str()
            .is_none_or(|s| s.trim().is_empty() || s.len() > 300 || s.chars().any(char::is_control))
    }) {
        return Err(bad("invalid artist name"));
    }
    for field in ["album", "image"] {
        if !data[field].is_null()
            && data[field]
                .as_str()
                .is_none_or(|s| s.len() > 2048 || s.chars().any(char::is_control))
        {
            return Err(bad("invalid album or image"));
        }
    }
    if let Some(image) = data["image"].as_str() {
        if reqwest::Url::parse(image)
            .ok()
            .is_none_or(|url| url.scheme() != "https" || url.host_str().is_none())
        {
            return Err(bad("image must be an HTTPS URL"));
        }
    }
    if !data["duration_ms"].is_null() && data["duration_ms"].as_u64().is_none_or(|n| n > 86_400_000)
    {
        return Err(bad("invalid duration_ms"));
    }
    Ok(
        json!({"id":id,"source":source,"uri":if source == "spotify" {format!("spotify:track:{id}")} else {format!("youtube:video:{id}")},"name":name,"artists":artists,"album":data["album"],"image":data["image"],"duration_ms":data["duration_ms"]}),
    )
}
fn rows(db: &Connection, sql: &str, user: &str, limit: i64, offset: i64) -> ApiResult {
    let mut stmt = db.prepare(sql)?;
    let values = stmt
        .query_map(params![user, limit, offset], |row| row.get::<_, String>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    let values = values
        .into_iter()
        .map(|s| serde_json::from_str::<Value>(&s))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "stored data invalid"))?;
    Ok(json!({"items":values,"limit":limit,"offset":offset}))
}
fn profile(db: &Connection, user: &str) -> ApiResult {
    Ok(db.query_row(
        "SELECT id,username,name,avatar_url,avatar_seed,created_at FROM users WHERE id=?",
        [user],
        |row| {
            Ok(json!({
                "id": row.get::<_, String>(0)?,
                "username": row.get::<_, String>(1)?,
                "name": row.get::<_, String>(2)?,
                "avatar_url": row.get::<_, Option<String>>(3)?,
                "avatar_seed": row.get::<_, Option<String>>(4)?,
                "created_at": row.get::<_, i64>(5)?,
            }))
        },
    )?)
}

/// Everything the account stores, minus secrets. One JSON document built by
/// SQLite: the password hash and session token digests never leave the table,
/// and the S3 object key (`avatar_key`) stays server-side.
fn export(db: &Connection, user: &str) -> ApiResult {
    let raw: String = db.query_row(
        "SELECT json_object(
            'profile', json((SELECT json_object('id',id,'username',username,'name',name,
                'avatar_url',avatar_url,'avatar_seed',avatar_seed,'created_at',created_at)
                FROM users WHERE id=?1)),
            'playlists', json((SELECT coalesce(json_group_array(json_object(
                'id',p.id,'name',p.name,'description',p.description,'image',p.image,
                'created_at',p.created_at,
                'tracks',json((SELECT coalesce(json_group_array(json_object(
                    'track',json(t.metadata),'added_at',t.added_at,'position',t.position)),
                    json('[]')) FROM playlist_tracks t WHERE t.playlist_id=p.id)))),
                json('[]')) FROM playlists p WHERE p.user_id=?1)),
            'history', json((SELECT coalesce(json_group_array(json_object(
                'event_id',h.event_id,'track',json(h.metadata),'played_at',h.played_at)),
                json('[]')) FROM history h WHERE h.user_id=?1)),
            'saved', json((SELECT coalesce(json_group_array(json_object(
                'kind',s.kind,'id',s.item_id,'item',json(s.metadata),'added_at',s.added_at)),
                json('[]')) FROM saved_items s WHERE s.user_id=?1)),
            'devices', json((SELECT coalesce(json_group_array(json_object(
                'id',d.id,'device_name',d.device_name,'expires_at',d.expires_at,
                'last_seen',d.last_seen)), json('[]')) FROM sessions d WHERE d.user_id=?1)),
            'player', json((SELECT json_object('revision',revision,'state',json(state),
                'updated_at',updated_at) FROM playback WHERE user_id=?1)))",
        [user],
        |row| row.get(0),
    )?;
    let mut document: Value = serde_json::from_str(&raw)
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "stored data invalid"))?;
    document["exported_at"] = json!(now());
    Ok(document)
}

fn verify_user_password(db: &Connection, user: &str, password: &str) -> Result<(), ApiError> {
    let hash: String = db.query_row("SELECT password FROM users WHERE id=?", [user], |r| {
        r.get(0)
    })?;
    let parsed = PasswordHash::new(&hash)
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "stored password invalid"))?;
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .map_err(|_| ApiError(StatusCode::UNAUTHORIZED, "password is incorrect"))
}

fn player(db: &Connection, user: &str) -> ApiResult {
    let (mut device, mut revision, state, mut updated): (Option<String>, i64, String, i64) = db
        .query_row(
            "SELECT device_id, revision, state, updated_at FROM playback WHERE user_id=?",
            [user],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
    let mut state: Value = serde_json::from_str(&state)
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "stored playback invalid"))?;

    // A device that stopped pinging (app closed, sleep, network gone) must not keep owning
    // playback. Release it so other devices are not stuck mirroring a dead player.
    if let Some(dev_id) = device.clone() {
        let is_online: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND expires_at>? AND last_seen>=?)",
                params![dev_id, now(), now() - 60],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if !is_online {
            state["playing"] = json!(false);
            let stamp = now();
            let _ = db.execute(
                "UPDATE playback SET device_id=NULL, revision=revision+1, state=json_set(state,'$.playing',json('false')), updated_at=? WHERE user_id=?",
                params![stamp, user],
            );
            device = None;
            revision += 1;
            updated = stamp;
        }
    }

    Ok(
        json!({"device_id":device,"revision":revision,"state":state,"updated_at":updated,"server_time":now()}),
    )
}
fn session(db: &mut Connection, user: &str, device_name: &str) -> ApiResult {
    let token = random_id()?;
    let device = random_id()?;
    let expires = now() + 30 * 86400;
    let tx = db.transaction()?;
    tx.execute("UPDATE playback SET revision=revision+1,state=json_set(state,'$.playing',json('false')),updated_at=? WHERE device_id IN (SELECT id FROM sessions WHERE expires_at<=?)",params![now(),now()])?;
    tx.execute("DELETE FROM sessions WHERE expires_at<=?", [now()])?;
    // Bound outstanding sessions per account; users can logout before adding another device.
    let count: i64 = tx.query_row(
        "SELECT count(*) FROM sessions WHERE user_id=?",
        [user],
        |r| r.get(0),
    )?;
    if count >= 20 {
        return Err(bad("too many sessions; logout an existing device first"));
    }
    tx.execute(
        "INSERT INTO sessions VALUES(?,?,?,?,?,?)",
        params![device, digest(&token), user, device_name, expires, now()],
    )?;
    tx.commit()?;
    Ok(json!({"token":token,"token_type":"Bearer","expires_at":expires,"device_id":device}))
}

fn authenticate(db: &Connection, token: &str) -> Result<(String, String), ApiError> {
    db.query_row(
        "SELECT user_id,id FROM sessions WHERE token_hash=? AND expires_at>?",
        params![digest(token), now()],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()?
    .ok_or_else(unauthorized)
}

fn dispatch(
    db: &mut Connection,
    method: &str,
    path: &str,
    token: Option<&str>,
    input: Value,
    page: Page,
) -> ApiResult {
    let mut ignored = None;
    dispatch_with_cleanup(db, method, path, token, input, page, &mut ignored)
}

fn dispatch_with_cleanup(
    db: &mut Connection,
    method: &str,
    path: &str,
    token: Option<&str>,
    input: Value,
    page: Page,
    cleanup_key: &mut Option<String>,
) -> ApiResult {
    if path == "/v1/auth/register" || path == "/v1/auth/login" {
        let username = username(&input)?;
        let password = text(&input, "password", 128)?;
        if password.len() < 12 {
            return Err(bad("password must be 12-128 bytes"));
        }
        let device_name = text(&input, "device_name", 80)?;
        if path.ends_with("register") {
            let name = if input.get("name").is_some() {
                text(&input, "name", 100)?.trim()
            } else {
                &username
            };
            let hash = Argon2::default()
                .hash_password(password.as_bytes())
                .map_err(|_| {
                    ApiError(StatusCode::INTERNAL_SERVER_ERROR, "password hashing failed")
                })?
                .to_string();
            let id = random_id()?;
            let tx = db.transaction()?;
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM users WHERE username=?)",
                [&username],
                |r| r.get(0),
            )?;
            if exists {
                return Err(ApiError(StatusCode::CONFLICT, "username unavailable"));
            }
            tx.execute(
                "INSERT INTO users(id,username,password,created_at,name) VALUES(?,?,?,?,?)",
                params![id, username, hash, now(), name],
            )?;
            tx.execute(
                "INSERT INTO playback(user_id,updated_at) VALUES(?,?)",
                params![id, now()],
            )?;
            tx.commit()?;
            return Ok(json!({"id":id,"username":username,"name":name}));
        }
        let account: Option<(String, String)> = db
            .query_row(
                "SELECT id,password FROM users WHERE username=?",
                [&username],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((id, hash)) = account else {
            // Keep unknown-user requests on the expensive password-hash path too.
            let _ = Argon2::default().hash_password(password.as_bytes());
            return Err(unauthorized());
        };
        let parsed = PasswordHash::new(&hash)
            .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "stored password invalid"))?;
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .map_err(|_| unauthorized())?;
        return session(db, &id, device_name);
    }
    let (user, device) = authenticate(db, token.ok_or_else(unauthorized)?)?;
    db.execute("UPDATE playback SET revision=revision+1,state=json_set(state,'$.playing',json('false')),updated_at=? WHERE device_id IN (SELECT id FROM sessions WHERE expires_at<=?)", params![now(),now()])?;
    db.execute("DELETE FROM sessions WHERE expires_at<=?", [now()])?;
    db.execute(
        "UPDATE sessions SET last_seen=? WHERE id=?",
        params![now(), device],
    )?;
    let limit = page.limit.unwrap_or(20).clamp(1, 100) as i64;
    let offset = page.offset.unwrap_or(0).min(100_000) as i64;
    if let Some(result) = library::dispatch(db, method, path, &user, &input, limit, offset) {
        return result;
    }
    match (method, path) {
        ("POST", "/v1/auth/logout") => {
            let tx = db.transaction()?;
            tx.execute("UPDATE playback SET revision=revision+1, state=json_set(state,'$.playing',json('false')),updated_at=? WHERE user_id=? AND device_id=?",params![now(),user,device])?;
            tx.execute("DELETE FROM sessions WHERE id=?", [&device])?;
            tx.commit()?;
            Ok(json!({"ok":true}))
        }
        ("GET", "/v1/me") => profile(db, &user),
        ("GET", "/v1/me/export") => export(db, &user),
        ("PATCH", "/v1/me") => {
            let has_name = input.get("name").is_some();
            let has_avatar_url = input.get("avatar_url").is_some();
            let has_avatar_seed = input.get("avatar_seed").is_some();
            if !has_name && !has_avatar_url && !has_avatar_seed {
                return Err(bad("name, avatar_url, or avatar_seed required"));
            }
            let name = if has_name {
                Some(text(&input, "name", 100)?.trim().to_string())
            } else {
                None
            };
            let avatar_url = if let Some(v) = input.get("avatar_url") {
                library::image(v)?;
                Some(v.as_str().map(str::to_string))
            } else {
                None
            };
            let avatar_seed = if let Some(v) = input.get("avatar_seed") {
                if v.is_null() {
                    Some(None)
                } else {
                    Some(Some(text(&input, "avatar_seed", 100)?.trim().to_string()))
                }
            } else {
                None
            };
            let tx = db.transaction()?;
            if let Some(name) = name {
                tx.execute("UPDATE users SET name=? WHERE id=?", params![name, user])?;
            }
            if let Some(new_url) = avatar_url {
                let (cur_url, cur_key): (Option<String>, Option<String>) = tx.query_row(
                    "SELECT avatar_url, avatar_key FROM users WHERE id=?",
                    [&user],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                if cur_url != new_url {
                    tx.execute(
                        "UPDATE users SET avatar_url=?, avatar_key=NULL WHERE id=?",
                        params![new_url, user],
                    )?;
                    *cleanup_key = cur_key;
                }
            }
            if let Some(seed) = avatar_seed {
                tx.execute(
                    "UPDATE users SET avatar_seed=? WHERE id=?",
                    params![seed, user],
                )?;
            }
            let out = profile(&tx, &user)?;
            tx.commit()?;
            Ok(out)
        }
        ("PATCH", "/v1/me/password") => {
            let current = text(&input, "current_password", 128)?;
            let next = text(&input, "new_password", 128)?;
            if next.len() < 12 {
                return Err(bad("password must be 12-128 bytes"));
            }
            let revoke_other = input
                .get("revoke_other_sessions")
                .map_or(Some(true), Value::as_bool)
                .ok_or_else(|| bad("revoke_other_sessions must be boolean"))?;
            verify_user_password(db, &user, current)?;
            let hash = Argon2::default()
                .hash_password(next.as_bytes())
                .map_err(|_| {
                    ApiError(StatusCode::INTERNAL_SERVER_ERROR, "password hashing failed")
                })?
                .to_string();
            let tx = db.transaction()?;
            tx.execute(
                "UPDATE users SET password=? WHERE id=?",
                params![hash, user],
            )?;
            if revoke_other {
                tx.execute(
                    "UPDATE playback SET revision=revision+1,state=json_set(state,'$.playing',json('false')),updated_at=? WHERE user_id=? AND device_id IS NOT NULL AND device_id!=?",
                    params![now(), user, device],
                )?;
                tx.execute(
                    "DELETE FROM sessions WHERE user_id=? AND id!=?",
                    params![user, device],
                )?;
            }
            tx.commit()?;
            Ok(json!({"ok":true}))
        }
        ("DELETE", "/v1/me") => {
            let password = text(&input, "password", 128)?;
            verify_user_password(db, &user, password)?;
            let tx = db.transaction()?;
            let key: Option<String> =
                tx.query_row("SELECT avatar_key FROM users WHERE id=?", [&user], |r| {
                    r.get(0)
                })?;
            tx.execute("DELETE FROM users WHERE id=?", [&user])?;
            tx.commit()?;
            *cleanup_key = key;
            Ok(json!({"ok":true}))
        }
        ("GET", "/v1/me/history") => {
            let mut page_out = rows(
                db,
                "SELECT json_object('event_id',event_id,'track',json(metadata),'played_at',played_at) FROM history WHERE user_id=? ORDER BY played_at DESC,event_id LIMIT ? OFFSET ?",
                &user,
                limit,
                offset,
            )?;
            // ponytail: O(1) maintained counter on users; add per-period rollup tables if ranged history counts are ever needed.
            let total: i64 =
                db.query_row("SELECT history_count FROM users WHERE id=?", [&user], |r| {
                    r.get(0)
                })?;
            page_out["total"] = json!(total);
            Ok(page_out)
        }
        ("POST", "/v1/me/history") => {
            let id = text(&input, "event_id", 64)?;
            if !identifier(id) {
                return Err(bad("invalid event_id"));
            }
            let metadata = track(&input["track"])?;
            let played = input["played_at"]
                .as_i64()
                .filter(|n| *n > 0 && *n <= now() + 300)
                .ok_or_else(|| bad("played_at must be Unix seconds, not in the future"))?;
            let tx = db.transaction()?;
            let inserted = tx.execute(
                "INSERT INTO history VALUES(?,?,?,?) ON CONFLICT(user_id,event_id) DO NOTHING",
                params![user, id, metadata.to_string(), played],
            )?;
            if inserted > 0 {
                tx.execute(
                    "UPDATE users SET history_count=history_count+1 WHERE id=?",
                    [&user],
                )?;
            }
            tx.commit()?;
            Ok(json!({"ok":true}))
        }
        ("DELETE", "/v1/me/history") => {
            let tx = db.transaction()?;
            tx.execute("DELETE FROM history WHERE user_id=?", [&user])?;
            tx.execute("UPDATE users SET history_count=0 WHERE id=?", [&user])?;
            tx.commit()?;
            Ok(json!({"ok":true}))
        }
        ("GET", "/v1/me/devices") => rows(
            db,
            "SELECT json_object('id',id,'name',device_name,'last_seen',last_seen,'online',json(CASE WHEN last_seen>=unixepoch()-60 THEN 'true' ELSE 'false' END)) FROM sessions WHERE user_id=? AND expires_at>unixepoch() ORDER BY last_seen DESC,id LIMIT ? OFFSET ?",
            &user,
            limit,
            offset,
        ),
        ("GET", "/v1/me/player") => player(db, &user),
        ("PUT", "/v1/me/player/remote") => {
            let target = text(&input, "device_id", 64)?;
            let tx = db.transaction()?;
            let current = player(&tx, &user)?;
            if current["device_id"].as_str() != Some(target)
                || current["revision"] != input["revision"]
            {
                return Err(conflict());
            }
            let online: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND user_id=? AND expires_at>? AND last_seen>=?)", params![target,user,now(),now()-60], |r| r.get(0))?;
            if !online {
                return Err(bad("target device is offline"));
            }
            let state = current["state"].clone();
            if !state.is_object() {
                return Err(conflict());
            }
            let mut fresh = serde_json::Map::new();
            for (key, value) in state.as_object().cloned().unwrap_or_default() {
                fresh.insert(key, value);
            }
            fresh.insert("selection".into(), json!(false));
            fresh.insert("transport".into(), json!(false));
            fresh.insert("remote_queue".into(), json!(false));
            fresh.insert("remote_radio".into(), json!(false));
            let mut state = Value::Object(fresh);
            let mut applied = false;
            if let Some(queue) = input.get("queue") {
                let queue = queue
                    .as_array()
                    .filter(|q| q.len() <= 100)
                    .ok_or_else(|| bad("queue must be an array of at most 100 tracks"))?;
                state["queue"] = json!(queue.iter().map(track).collect::<Result<Vec<_>, _>>()?);
                state["remote_queue"] = json!(true);
                applied = true;
            }
            if let Some(seed) = input.get("radio_seed") {
                state["track"] = track(seed)?;
                state["queue"] = json!([]);
                state["youtube_id"] = Value::Null;
                state["position_ms"] = json!(0);
                state["playing"] = json!(true);
                state["radio_enabled"] = json!(true);
                state["radio_seed"] = seed.clone();
                state["remote_radio"] = json!(true);
                applied = true;
            }
            if !applied {
                return Err(bad("nothing to update"));
            }
            tx.execute(
                "UPDATE playback SET state=?, revision=revision+1, updated_at=? WHERE user_id=?",
                params![state.to_string(), now(), user],
            )?;
            let result = player(&tx, &user)?;
            tx.commit()?;
            Ok(result)
        }
        ("PUT", "/v1/me/player/selection" | "/v1/me/player/playing") => {
            let target = text(&input, "device_id", 64)?;
            let tx = db.transaction()?;
            let current = player(&tx, &user)?;
            if current["device_id"].as_str() != Some(target)
                || current["revision"] != input["revision"]
            {
                return Err(conflict());
            }
            let online: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND user_id=? AND expires_at>? AND last_seen>=?)", params![target,user,now(),now()-60], |r| r.get(0))?;
            if !online {
                return Err(bad("target device is offline"));
            }
            let mut state = current["state"].clone();
            if path.ends_with("/playing") {
                let playing = input["playing"]
                    .as_bool()
                    .ok_or_else(|| bad("playing must be boolean"))?;
                if !state["track"].is_object() {
                    return Err(conflict());
                }
                if state["playing"] == true {
                    let elapsed = (now() - current["updated_at"].as_i64().unwrap_or(now())).max(0);
                    state["position_ms"] = json!(
                        (state["position_ms"].as_i64().unwrap_or(0) + elapsed * 1000)
                            .min(86_400_000)
                    );
                }
                state["transport"] = json!(true);
                state["playing"] = json!(playing);
            } else {
                let song = track(&input["track"])?;
                let queue = input["queue"]
                    .as_array()
                    .filter(|q| q.len() <= 100)
                    .ok_or_else(|| bad("invalid queue"))?
                    .iter()
                    .map(track)
                    .collect::<Result<Vec<_>, _>>()?;
                state["transport"] = json!(false);
                state["selection"] = json!(true);
                state["remote_queue"] = json!(false);
                state["remote_radio"] = json!(false);
                state["track"] = song;
                state["queue"] = json!(queue);
                state["youtube_id"] = Value::Null;
                state["position_ms"] = json!(0);
                state["playing"] = json!(true);
                state["radio_enabled"] = json!(false);
                state["radio_seed"] = Value::Null;
            }
            tx.execute(
                "UPDATE playback SET state=?, revision=revision+1, updated_at=? WHERE user_id=?",
                params![state.to_string(), now(), user],
            )?;
            let result = player(&tx, &user)?;
            tx.commit()?;
            Ok(result)
        }
        ("PUT", "/v1/me/player") | ("PUT", "/v1/me/player/device") => {
            let revision = input["revision"]
                .as_i64()
                .filter(|n| *n >= 0 && *n < i64::MAX)
                .ok_or_else(|| bad("revision required"))?;
            let tx = db.transaction()?;
            if path.ends_with("/device") {
                let target = text(&input, "device_id", 64)?;
                let online: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM sessions WHERE id=? AND user_id=? AND expires_at>? AND last_seen>=?)",params![target,user,now(),now()-60],|r|r.get(0))?;
                if !online {
                    return Err(bad("target device is offline or not yours"));
                }
                if tx.execute("UPDATE playback SET device_id=?,revision=revision+1,updated_at=? WHERE user_id=? AND revision=?",params![target,now(),user,revision])? != 1 { return Err(conflict()); }
            } else {
                let state = &input["state"];
                let metadata = track(&state["track"])?;
                let video = text(state, "youtube_id", 11)?;
                if video.len() != 11 || !identifier(video) {
                    return Err(bad("invalid youtube_id"));
                }
                let position = state["position_ms"]
                    .as_u64()
                    .filter(|n| *n <= 86_400_000)
                    .ok_or_else(|| bad("invalid position_ms"))?;
                let playing = state["playing"]
                    .as_bool()
                    .ok_or_else(|| bad("playing must be boolean"))?;
                let queue = state["queue"]
                    .as_array()
                    .filter(|q| q.len() <= 100)
                    .ok_or_else(|| bad("queue must be an array of at most 100 tracks"))?;
                let queue = queue.iter().map(track).collect::<Result<Vec<_>, _>>()?;
                let volume = state
                    .get("volume")
                    .map_or(Some(1.0), Value::as_f64)
                    .filter(|n| *n >= 0.0 && *n <= 1.0)
                    .ok_or_else(|| bad("volume must be 0..1"))?;
                let shuffle = state
                    .get("shuffle")
                    .map_or(Some(false), Value::as_bool)
                    .ok_or_else(|| bad("shuffle must be boolean"))?;
                let repeat = state
                    .get("repeat")
                    .map_or(Some("off"), Value::as_str)
                    .filter(|s| matches!(*s, "off" | "track" | "context"))
                    .ok_or_else(|| bad("invalid repeat"))?;
                let radio_enabled = state["radio_enabled"].as_bool().unwrap_or(false);
                let radio_seed = state.get("radio_seed").cloned().unwrap_or(Value::Null);
                let state = json!({"track":metadata,"youtube_id":video,"position_ms":position,"playing":playing,"queue":queue,"volume":volume,"shuffle":shuffle,"repeat":repeat,"radio_enabled":radio_enabled,"radio_seed":radio_seed,"remote_queue":false,"remote_radio":false,"transport":false,"selection":false});
                if tx.execute("UPDATE playback SET device_id=?,revision=revision+1,state=?,updated_at=? WHERE user_id=? AND revision=? AND (device_id IS NULL OR device_id=?)",params![device,state.to_string(),now(),user,revision,device])? != 1 { return Err(conflict()); }
            }
            let result = player(&tx, &user)?;
            tx.commit()?;
            Ok(result)
        }
        _ => Err(missing()),
    }
}

#[cfg(test)]
#[path = "accounts/tests.rs"]
mod feature_tests;

#[cfg(test)]
mod tests {
    use super::*;
    fn call(
        db: &mut Connection,
        method: &str,
        path: &str,
        token: Option<&str>,
        data: Value,
    ) -> ApiResult {
        dispatch(db, method, path, token, data, Page::default())
    }
    fn song() -> Value {
        json!({"id":"23NgAzXBCwZdtwBn5hQzD5","name":"Song","artists":["Artist"],"duration_ms":200000})
    }
    #[test]
    fn accounts_isolate_data_and_transfer_rejects_stale_writers() {
        let store = Store::open(":memory:").unwrap();
        let mut db = store.db.lock().unwrap();
        let credentials =
            json!({"username":"alice","password":"long-test-password","device_name":"Phone"});
        call(
            &mut db,
            "POST",
            "/v1/auth/register",
            None,
            credentials.clone(),
        )
        .unwrap();
        assert!(
            call(
                &mut db,
                "POST",
                "/v1/auth/login",
                None,
                json!({"username":"alice","password":"wrong-password","device_name":"PC"})
            )
            .is_err()
        );
        let phone = call(&mut db, "POST", "/v1/auth/login", None, credentials.clone()).unwrap();
        let pc = call(&mut db, "POST", "/v1/auth/login", None, credentials).unwrap();
        let a = phone["token"].as_str().unwrap();
        let b = pc["token"].as_str().unwrap();
        let stored: String = db
            .query_row(
                "SELECT token_hash FROM sessions WHERE id=?",
                [phone["device_id"].as_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        assert_ne!(stored, a);
        let playlist = call(
            &mut db,
            "POST",
            "/v1/me/playlists",
            Some(a),
            json!({"name":"Favourites"}),
        )
        .unwrap();
        let path = format!("/v1/me/playlists/{}", playlist["id"].as_str().unwrap());
        call(
            &mut db,
            "POST",
            &format!("{path}/tracks"),
            Some(a),
            json!({"track":song()}),
        )
        .unwrap();
        assert_eq!(
            call(&mut db, "GET", &path, Some(b), json!({})).unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        call(
            &mut db,
            "POST",
            "/v1/auth/register",
            None,
            json!({"username":"bob","password":"long-test-password","device_name":"Other"}),
        )
        .unwrap();
        let other = call(
            &mut db,
            "POST",
            "/v1/auth/login",
            None,
            json!({"username":"bob","password":"long-test-password","device_name":"Other"}),
        )
        .unwrap();
        assert_eq!(
            call(&mut db, "GET", &path, other["token"].as_str(), json!({}))
                .unwrap_err()
                .0,
            StatusCode::NOT_FOUND
        );
        let history = json!({"event_id":"play-1","track":song(),"played_at":now()});
        for _ in 0..2 {
            call(&mut db, "POST", "/v1/me/history", Some(a), history.clone()).unwrap();
        }
        assert_eq!(
            call(&mut db, "GET", "/v1/me/history", Some(a), json!({})).unwrap()["items"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let state = json!({"track":song(),"youtube_id":"dQw4w9WgXcQ","position_ms":12000,"playing":true,"queue":[]});
        call(
            &mut db,
            "PUT",
            "/v1/me/player",
            Some(a),
            json!({"revision":0,"state":state}),
        )
        .unwrap();
        assert!(
            call(
                &mut db,
                "PUT",
                "/v1/me/player/device",
                Some(a),
                json!({"revision":1,"device_id":other["device_id"]})
            )
            .is_err()
        );
        let moved = call(
            &mut db,
            "PUT",
            "/v1/me/player/device",
            Some(a),
            json!({"revision":1,"device_id":pc["device_id"]}),
        )
        .unwrap();
        assert_eq!(moved["state"]["position_ms"], 12000);
        // Selection from another session changes the song, never the output device.
        let request = json!({"revision":2,"device_id":pc["device_id"],"track":song(),"queue":[]});
        let selected = call(
            &mut db,
            "PUT",
            "/v1/me/player/selection",
            Some(a),
            request.clone(),
        )
        .unwrap();
        assert_eq!(selected["device_id"], pc["device_id"]);
        assert_eq!(selected["state"]["selection"], true);
        assert!(call(&mut db, "PUT", "/v1/me/player/selection", Some(a), request).is_err());
        for (revision, playing) in [(3, false), (4, true)] {
            let result = call(
                &mut db,
                "PUT",
                "/v1/me/player/playing",
                Some(a),
                json!({"revision":revision,"device_id":pc["device_id"],"playing":playing}),
            )
            .unwrap();
            assert_eq!(result["device_id"], pc["device_id"]);
            assert_eq!(result["state"]["playing"], playing);
        }
        // Remote edits update queue and radio without moving the output device.
        let edited_queue = call(
            &mut db,
            "PUT",
            "/v1/me/player/remote",
            Some(a),
            json!({"revision":5,"device_id":pc["device_id"],"queue":[song()]}),
        )
        .unwrap();
        assert_eq!(edited_queue["device_id"], pc["device_id"]);
        assert_eq!(
            edited_queue["state"]["queue"].as_array().map(Vec::len),
            Some(1)
        );
        assert_eq!(edited_queue["state"]["remote_queue"], true);
        let radio = call(
            &mut db,
            "PUT",
            "/v1/me/player/remote",
            Some(a),
            json!({"revision":6,"device_id":pc["device_id"],"radio_seed":song()}),
        )
        .unwrap();
        assert_eq!(radio["state"]["radio_enabled"], true);
        assert_eq!(radio["state"]["remote_radio"], true);
        assert_eq!(radio["state"]["playing"], true);
        assert!(
            call(
                &mut db,
                "PUT",
                "/v1/me/player/remote",
                Some(a),
                json!({"revision":6,"device_id":pc["device_id"],"queue":[]})
            )
            .is_err()
        );
        assert!(
            call(
                &mut db,
                "PUT",
                "/v1/me/player/remote",
                Some(a),
                json!({"revision":7,"device_id":pc["device_id"]})
            )
            .is_err()
        );
        assert!(
            call(
                &mut db,
                "PUT",
                "/v1/me/player",
                Some(a),
                json!({"revision":2,"state":state})
            )
            .is_err()
        );
        call(
            &mut db,
            "PUT",
            "/v1/me/player",
            Some(b),
            json!({"revision":7,"state":state}),
        )
        .unwrap();
        call(&mut db, "POST", "/v1/auth/logout", Some(b), json!({})).unwrap();
        assert!(call(&mut db, "GET", "/v1/me", Some(b), json!({})).is_err());
        assert!(
            call(&mut db, "GET", "/v1/me/player", Some(a), json!({})).unwrap()["device_id"]
                .is_null()
        );
        assert!(track(&json!({"id":"../bad"})).is_err());
        assert!(call(&mut db, "GET", "/v1/me", None, json!({})).is_err());
        db.execute(
            "UPDATE sessions SET expires_at=0 WHERE id=?",
            [phone["device_id"].as_str().unwrap()],
        )
        .unwrap();
        assert!(call(&mut db, "GET", "/v1/me", Some(a), json!({})).is_err());
    }

    #[tokio::test]
    async fn http_routes_require_local_bearer_sessions() {
        let store = Arc::new(Store::open(":memory:").unwrap());
        let app: Router = router(store.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let client = reqwest::Client::new();
        assert_eq!(
            client
                .get(format!("{base}/v1/me"))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let data = json!({"username":"http_test","name":"  Ari Haryanto  ","password":"long-test-password","device_name":"PC"});
        assert!(
            client
                .post(format!("{base}/v1/auth/register"))
                .json(&data)
                .send()
                .await
                .unwrap()
                .status()
                .is_success()
        );
        let login: Value = client
            .post(format!("{base}/v1/auth/login"))
            .json(&data)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let profile: Value = client
            .get(format!("{base}/v1/me"))
            .bearer_auth(login["token"].as_str().unwrap())
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(profile["username"], "http_test");
        assert_eq!(profile["name"], "Ari Haryanto");
        let token = login["token"].as_str().unwrap();
        for method in [Method::GET, Method::PUT, Method::DELETE] {
            assert_eq!(
                client
                    .request(method, format!("{base}/v1/me/artists"))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::UNAUTHORIZED
            );
        }
        let artist = json!({"id":"06HL4z0CvFAxyc27GXpf02","name":"Taylor Swift"});
        client
            .put(format!("{base}/v1/me/artists"))
            .bearer_auth(token)
            .json(&json!({"artist":artist}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let artists: Value = client
            .get(format!("{base}/v1/me/artists?limit=1&offset=0"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(artists["items"][0]["artist"]["id"], artist["id"]);
        client
            .delete(format!("{base}/v1/me/artists"))
            .bearer_auth(token)
            .json(&json!({"id":artist["id"]}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        let updated: Value = client
            .patch(format!("{base}/v1/me"))
            .bearer_auth(token)
            .json(&json!({"name":"Éna 🌙"}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(updated["name"], "Éna 🌙");
        assert_eq!(updated["username"], "http_test");
        for name in [
            json!("  "),
            json!(null),
            json!(42),
            json!("a".repeat(101)),
            json!("bad\nname"),
        ] {
            assert_eq!(
                client
                    .patch(format!("{base}/v1/me"))
                    .bearer_auth(token)
                    .json(&json!({"name":name}))
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::BAD_REQUEST
            );
        }
        assert_eq!(
            client
                .patch(format!("{base}/v1/me"))
                .json(&json!({"name":"No auth"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        let saved: Value = client
            .get(format!("{base}/v1/me"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(saved["name"], "Éna 🌙");

        let playlist: Value = client
            .post(format!("{base}/v1/me/playlists"))
            .bearer_auth(token)
            .json(&json!({"name":"Private playlist"}))
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        let other = {
            let mut db = store.db.lock().unwrap();
            let credentials = json!({"username":"other_user","password":"long-test-password","device_name":"Other"});
            call(
                &mut db,
                "POST",
                "/v1/auth/register",
                None,
                credentials.clone(),
            )
            .unwrap();
            call(&mut db, "POST", "/v1/auth/login", None, credentials).unwrap()
        };
        let path = format!(
            "{base}/v1/me/playlists/{}",
            playlist["id"].as_str().unwrap()
        );
        for (method, url, body) in [
            (Method::GET, path.clone(), json!({})),
            (Method::PATCH, path.clone(), json!({"name":"Stolen"})),
            (Method::DELETE, path.clone(), json!({})),
            (
                Method::POST,
                format!("{path}/tracks"),
                json!({"track":song()}),
            ),
        ] {
            assert_eq!(
                client
                    .request(method, url)
                    .bearer_auth(other["token"].as_str().unwrap())
                    .json(&body)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::NOT_FOUND
            );
        }
        let untouched: Value = client
            .get(&path)
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(untouched["name"], "Private playlist");
        assert!(untouched["items"].as_array().unwrap().is_empty());

        for invalid in ["", "invalid-token"] {
            assert_eq!(
                client
                    .get(format!("{base}/v1/me"))
                    .bearer_auth(invalid)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::UNAUTHORIZED
            );
        }
        client
            .post(format!("{base}/v1/auth/logout"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .error_for_status()
            .unwrap();
        assert_eq!(
            client
                .get(format!("{base}/v1/me"))
                .bearer_auth(token)
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        store
            .db
            .lock()
            .unwrap()
            .execute(
                "UPDATE sessions SET expires_at=0 WHERE id=?",
                [other["device_id"].as_str().unwrap()],
            )
            .unwrap();
        assert_eq!(
            client
                .get(format!("{base}/v1/me"))
                .bearer_auth(other["token"].as_str().unwrap())
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        server.abort();
    }

    #[test]
    fn legacy_database_migrates_names_without_losing_accounts() {
        let path = std::env::temp_dir().join(format!("spotifree-{}.db", random_id().unwrap()));
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch("CREATE TABLE users(id TEXT PRIMARY KEY,username TEXT NOT NULL UNIQUE,password TEXT NOT NULL,created_at INTEGER NOT NULL);
                CREATE TABLE history(user_id TEXT NOT NULL,event_id TEXT NOT NULL,metadata TEXT NOT NULL,played_at INTEGER NOT NULL,PRIMARY KEY(user_id,event_id));
                INSERT INTO users VALUES('legacy-id','legacy','unchanged-password-hash',123);
                INSERT INTO history VALUES('legacy-id','e1','{}',100),('legacy-id','e2','{}',200);").unwrap();
        }
        for expected in ["legacy", "Legacy User"] {
            let store = Store::open(path.to_str().unwrap()).unwrap();
            let db = store.db.lock().unwrap();
            assert_eq!(profile(&db, "legacy-id").unwrap()["name"], expected);
            let history_count: i64 = db
                .query_row(
                    "SELECT history_count FROM users WHERE id='legacy-id'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(history_count, 2);
            let password: String = db
                .query_row("SELECT password FROM users WHERE id='legacy-id'", [], |r| {
                    r.get(0)
                })
                .unwrap();
            assert_eq!(password, "unchanged-password-hash");
            db.execute(
                "UPDATE users SET name='Legacy User' WHERE id='legacy-id'",
                [],
            )
            .unwrap();
        }
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn file_database_survives_reopen() {
        let path = std::env::temp_dir().join(format!("spotifree-{}.db", random_id().unwrap()));
        {
            let store = Store::open(path.to_str().unwrap()).unwrap();
            let mut db = store.db.lock().unwrap();
            call(
                &mut db,
                "POST",
                "/v1/auth/register",
                None,
                json!({"username":"persist","password":"long-test-password","device_name":"PC"}),
            )
            .unwrap();
        }
        {
            let store = Store::open(path.to_str().unwrap()).unwrap();
            let mut db = store.db.lock().unwrap();
            let login = call(
                &mut db,
                "POST",
                "/v1/auth/login",
                None,
                json!({"username":"persist","password":"long-test-password","device_name":"PC"}),
            )
            .unwrap();
            assert_eq!(
                call(&mut db, "GET", "/v1/me", login["token"].as_str(), json!({})).unwrap()["name"],
                "persist"
            );
        }
        std::fs::remove_file(path).unwrap();
    }
}
