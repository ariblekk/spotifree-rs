//! Compatibility bridge for legacy `/v1/auth/*` and `/v1/me` account endpoints.
//!
//! The web frontend now talks to PocketBase directly, but existing remote
//! clients still call the old Rust paths. This module keeps those paths stable
//! by proxying auth/profile requests to PocketBase. It never stores Spotify
//! credentials and never handles audio.
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::{
    Extension, Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

#[derive(Clone)]
pub struct Store {
    http: reqwest::Client,
    base: String,
    auth_attempts: Arc<Mutex<Attempts>>,
    trusted_proxies: Vec<IpAddr>,
}

#[derive(Default)]
struct Attempts(std::collections::HashMap<String, (Instant, u32)>);

const WINDOW: Duration = Duration::from_secs(60);
const LIMITED: &str = "too many authentication attempts; retry in one minute";

impl Attempts {
    fn check(&mut self, key: String, limit: u32, time: Instant) -> Result<(), ApiError> {
        if let Some((start, count)) = self.0.get_mut(&key) {
            if time.duration_since(*start) >= WINDOW {
                *start = time;
                *count = 0;
            }
            if *count >= limit {
                return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, LIMITED));
            }
            *count += 1;
            return Ok(());
        }
        if self.0.len() >= 4096 {
            self.0
                .retain(|_, (start, _)| time.duration_since(*start) < WINDOW);
            if self.0.len() >= 4096 {
                return Err(ApiError(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "authentication busy; retry later",
                ));
            }
        }
        self.0.insert(key, (time, 1));
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct ApiError(StatusCode, &'static str);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1}))).into_response()
    }
}

type ApiResult = Result<Json<Value>, ApiError>;

pub fn from_env() -> Option<Store> {
    let base = std::env::var("POCKETBASE_URL").ok()?;
    let base = base.trim().trim_end_matches('/').to_string();
    if base.is_empty() {
        return None;
    }
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .build()
        .ok()?;
    Some(Store {
        http,
        base,
        auth_attempts: Arc::new(Mutex::new(Attempts::default())),
        trusted_proxies: super::traffic::trusted_proxies(),
    })
}

pub fn router(store: Store) -> Router {
    Router::new()
        .route("/v1/auth/register", post(register))
        .route("/v1/auth/login", post(login))
        .route("/v1/auth/logout", post(logout))
        .route(
            "/v1/me",
            get(me).patch(patch_me).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/v1/me/password",
            post(change_password).layer(DefaultBodyLimit::max(64 * 1024)),
        )
        .route(
            "/v1/me/avatar",
            axum::routing::put(avatar_unsupported)
                .delete(avatar_unsupported)
                .layer(DefaultBodyLimit::max(64 * 1024)),
        )
        // Legacy account subresources (playlists/history/player/devices/etc.) were
        // backed by local SQLite before the PocketBase migration. Keep paths stable
        // so old clients get a clear JSON error instead of a 404/SPA HTML.
        .route("/v1/me/{*rest}", axum::routing::any(account_not_migrated))
        .with_state(store)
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
    for prefix in ["/v1/me/devices/", "/v1/me/player/commands/", "/v1/me/playlists/"] {
        if path.strip_prefix(prefix).is_some_and(|id| !id.is_empty()) {
            return true;
        }
    }
    false
}

fn bad(message: &'static str) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, message)
}

fn pb_unavailable() -> ApiError {
    ApiError(StatusCode::BAD_GATEWAY, "account service unavailable")
}

fn clean(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let token = raw.strip_prefix("Bearer ")?.trim();
    (!token.is_empty()).then(|| token.to_owned())
}

fn auth_required() -> ApiError {
    ApiError(StatusCode::UNAUTHORIZED, "authentication required")
}

fn client_ip(headers: &HeaderMap, peer: Option<IpAddr>, trusted: &[IpAddr]) -> String {
    let peer = peer.unwrap_or(IpAddr::from([0, 0, 0, 0]));
    if !trusted.is_empty() && trusted.contains(&peer) {
        if let Some(forwarded) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
            if let Some(first) = forwarded.split(',').next() {
                let first = first.trim();
                if first.parse::<IpAddr>().is_ok() {
                    return first.to_string();
                }
            }
        }
    }
    peer.to_string()
}

fn username_key(value: &str) -> String {
    let digest = Sha256::digest(value.trim().to_lowercase().as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn limit_auth(store: &Store, kind: &str, id: String, limit: u32) -> Result<(), ApiError> {
    let mut attempts = store
        .auth_attempts
        .lock()
        .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "storage unavailable"))?;
    attempts.check(format!("{kind}:{id}"), limit, Instant::now())
}

fn map_pb_error(status: StatusCode, body: &Value) -> ApiError {
    let message = body
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("account request failed")
        .to_ascii_lowercase();
    let mapped = match status {
        StatusCode::BAD_REQUEST if message.contains("password") => {
            (StatusCode::BAD_REQUEST, "invalid password")
        }
        StatusCode::BAD_REQUEST if message.contains("email") || message.contains("username") => {
            (StatusCode::BAD_REQUEST, "invalid account data")
        }
        StatusCode::UNAUTHORIZED => (StatusCode::UNAUTHORIZED, "invalid credentials"),
        StatusCode::FORBIDDEN => (StatusCode::FORBIDDEN, "forbidden"),
        StatusCode::NOT_FOUND => (StatusCode::NOT_FOUND, "not found"),
        StatusCode::CONFLICT => (StatusCode::CONFLICT, "username or email already exists"),
        StatusCode::TOO_MANY_REQUESTS => (StatusCode::TOO_MANY_REQUESTS, LIMITED),
        s if s.is_server_error() => (StatusCode::BAD_GATEWAY, "account service unavailable"),
        _ if message.contains("already") || message.contains("unique") => {
            (StatusCode::CONFLICT, "username or email already exists")
        }
        _ => (StatusCode::BAD_REQUEST, "account request failed"),
    };
    ApiError(mapped.0, mapped.1)
}

async fn read_json(response: reqwest::Response) -> Result<(StatusCode, Value), ApiError> {
    let status = response.status();
    let body = response.json::<Value>().await.unwrap_or_else(|_| json!({}));
    Ok((status, body))
}

fn user_json(record: &Value) -> Value {
    let username = clean(record.get("username")).or_else(|| clean(record.get("email")));
    let name = clean(record.get("name")).or_else(|| username.clone());
    json!({
        "id": record.get("id").cloned().unwrap_or(Value::Null),
        "username": username,
        "name": name,
        "email": record.get("email").cloned().unwrap_or(Value::Null),
        "avatar_url": record.get("avatarUrl").cloned().unwrap_or(Value::Null),
        "avatar": record.get("avatar").cloned().unwrap_or(Value::Null),
        "created": record.get("created").cloned().unwrap_or(Value::Null),
        "updated": record.get("updated").cloned().unwrap_or(Value::Null),
    })
}

fn auth_response(body: &Value) -> ApiResult {
    let token = clean(body.get("token")).ok_or(ApiError(
        StatusCode::BAD_GATEWAY,
        "account service unavailable",
    ))?;
    let record = body.get("record").cloned().unwrap_or_else(|| json!({}));
    Ok(Json(json!({
        "token": token,
        "user": user_json(&record),
        "record": record,
    })))
}

#[derive(Deserialize)]
struct RegisterBody {
    username: Option<String>,
    email: Option<String>,
    password: Option<String>,
    password_confirm: Option<String>,
    #[serde(rename = "passwordConfirm")]
    password_confirm_camel: Option<String>,
    name: Option<String>,
}

async fn register(
    State(store): State<Store>,
    Extension(peer): Extension<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Json(body): Json<RegisterBody>,
) -> ApiResult {
    let ip = client_ip(&headers, Some(peer.0.ip()), &store.trusted_proxies);
    limit_auth(&store, "register", ip, 10)?;

    let password = body.password.clone().unwrap_or_default();
    if password.chars().count() < 8 {
        return Err(bad("password must be at least 8 characters"));
    }
    let password_confirm = body
        .password_confirm
        .clone()
        .or(body.password_confirm_camel.clone())
        .unwrap_or_else(|| password.clone());
    let username = body
        .username
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let email = body
        .email
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned);

    // PocketBase users auth collection requires email; accept legacy username-only
    // clients by synthesizing a stable local email when needed.
    let email = email
        .or_else(|| {
            username.as_ref().map(|u| {
                let safe: String = u
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect();
                format!("{}@users.local.invalid", safe.to_lowercase())
            })
        })
        .ok_or(bad("username or email required"))?;

    let mut pb_body = json!({
        "email": email,
        "password": password,
        "passwordConfirm": password_confirm,
    });
    if let Some(username) = username.clone() {
        pb_body["username"] = Value::String(username.clone());
        pb_body["name"] = Value::String(body.name.clone().unwrap_or(username));
    } else if let Some(name) = body.name.clone() {
        pb_body["name"] = Value::String(name);
    }

    let resp = store
        .http
        .post(format!("{}/api/collections/users/records", store.base))
        .json(&pb_body)
        .send()
        .await
        .map_err(|_| pb_unavailable())?;
    let (status, value) = read_json(resp).await?;
    if !status.is_success() {
        return Err(map_pb_error(status, &value));
    }

    // keep legacy behavior: register returns a session
    let identity = clean(value.get("email"))
        .or_else(|| clean(value.get("username")))
        .unwrap_or(email);
    let login = store
        .http
        .post(format!(
            "{}/api/collections/users/auth-with-password",
            store.base
        ))
        .json(&json!({"identity": identity, "password": password}))
        .send()
        .await
        .map_err(|_| pb_unavailable())?;
    let (login_status, login_value) = read_json(login).await?;
    if !login_status.is_success() {
        // account was created; return a minimal success shape
        return Ok(Json(json!({"user": user_json(&value)})));
    }
    auth_response(&login_value)
}

#[derive(Deserialize)]
struct LoginBody {
    identity: Option<String>,
    username: Option<String>,
    email: Option<String>,
    password: Option<String>,
}

async fn login(
    State(store): State<Store>,
    Extension(peer): Extension<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Json(body): Json<LoginBody>,
) -> ApiResult {
    let ip = client_ip(&headers, Some(peer.0.ip()), &store.trusted_proxies);
    limit_auth(&store, "login-ip", ip, 20)?;

    let identity = body
        .identity
        .or(body.email)
        .or(body.username)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .ok_or(bad("identity required"))?;
    let password = body.password.unwrap_or_default();
    if password.is_empty() {
        return Err(bad("password required"));
    }
    limit_auth(&store, "login-id", username_key(&identity), 10)?;

    let resp = store
        .http
        .post(format!(
            "{}/api/collections/users/auth-with-password",
            store.base
        ))
        .json(&json!({"identity": identity, "password": password}))
        .send()
        .await
        .map_err(|_| pb_unavailable())?;
    let (status, value) = read_json(resp).await?;
    if !status.is_success() {
        return Err(map_pb_error(status, &value));
    }
    auth_response(&value)
}

async fn logout() -> ApiResult {
    // PocketBase auth is stateless JWT; clients drop the token.
    Ok(Json(json!({"ok": true})))
}

async fn me(State(store): State<Store>, headers: HeaderMap) -> ApiResult {
    let token = bearer(&headers).ok_or_else(auth_required)?;
    let resp = store
        .http
        .post(format!("{}/api/collections/users/auth-refresh", store.base))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .send()
        .await
        .map_err(|_| pb_unavailable())?;
    let (status, value) = read_json(resp).await?;
    if !status.is_success() {
        return Err(match status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => auth_required(),
            _ => map_pb_error(status, &value),
        });
    }
    let record = value.get("record").cloned().unwrap_or_else(|| json!({}));
    Ok(Json(json!({
        "user": user_json(&record),
        "record": record,
        "token": value.get("token").cloned().unwrap_or(Value::Null)
    })))
}

#[derive(Deserialize)]
struct PatchMe {
    name: Option<String>,
    username: Option<String>,
    email: Option<String>,
}

async fn patch_me(State(store): State<Store>, headers: HeaderMap, Json(body): Json<PatchMe>) -> ApiResult {
    let token = bearer(&headers).ok_or_else(auth_required)?;
    // resolve current user id
    let me_resp = store
        .http
        .post(format!("{}/api/collections/users/auth-refresh", store.base))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .send()
        .await
        .map_err(|_| pb_unavailable())?;
    let (me_status, me_value) = read_json(me_resp).await?;
    if !me_status.is_success() {
        return Err(auth_required());
    }
    let id = clean(me_value.get("record").and_then(|r| r.get("id")))
        .ok_or(ApiError(StatusCode::BAD_GATEWAY, "account service unavailable"))?;

    let mut patch = serde_json::Map::new();
    if let Some(name) = body.name.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
        patch.insert("name".to_string(), Value::String(name));
    }
    if let Some(username) = body
        .username
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
    {
        patch.insert("username".to_string(), Value::String(username));
    }
    if let Some(email) = body.email.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
        patch.insert("email".to_string(), Value::String(email));
    }
    if patch.is_empty() {
        return Err(bad("nothing to update"));
    }

    let resp = store
        .http
        .patch(format!("{}/api/collections/users/records/{id}", store.base))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&Value::Object(patch))
        .send()
        .await
        .map_err(|_| pb_unavailable())?;
    let (status, value) = read_json(resp).await?;
    if !status.is_success() {
        return Err(map_pb_error(status, &value));
    }
    Ok(Json(json!({"user": user_json(&value), "record": value})))
}

#[derive(Deserialize)]
struct PasswordBody {
    #[serde(alias = "oldPassword")]
    old_password: Option<String>,
    #[serde(alias = "newPassword")]
    password: Option<String>,
    #[serde(alias = "passwordConfirm")]
    password_confirm: Option<String>,
}

async fn change_password(State(store): State<Store>, headers: HeaderMap, Json(body): Json<PasswordBody>) -> ApiResult {
    let token = bearer(&headers).ok_or_else(auth_required)?;
    let password = body.password.unwrap_or_default();
    if password.chars().count() < 8 {
        return Err(bad("password must be at least 8 characters"));
    }
    let confirm = body.password_confirm.unwrap_or_else(|| password.clone());
    let old = body.old_password.unwrap_or_default();
    if old.is_empty() {
        return Err(bad("old password required"));
    }

    let me_resp = store
        .http
        .post(format!("{}/api/collections/users/auth-refresh", store.base))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .send()
        .await
        .map_err(|_| pb_unavailable())?;
    let (me_status, me_value) = read_json(me_resp).await?;
    if !me_status.is_success() {
        return Err(auth_required());
    }
    let id = clean(me_value.get("record").and_then(|r| r.get("id")))
        .ok_or(ApiError(StatusCode::BAD_GATEWAY, "account service unavailable"))?;

    let resp = store
        .http
        .patch(format!("{}/api/collections/users/records/{id}", store.base))
        .header(header::AUTHORIZATION, format!("Bearer {token}"))
        .json(&json!({
            "oldPassword": old,
            "password": password,
            "passwordConfirm": confirm,
        }))
        .send()
        .await
        .map_err(|_| pb_unavailable())?;
    let (status, value) = read_json(resp).await?;
    if !status.is_success() {
        return Err(map_pb_error(status, &value));
    }
    Ok(Json(json!({"ok": true})))
}

async fn avatar_unsupported() -> Response {
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({"error":"avatar upload is handled by PocketBase; use the PocketBase users record/avatar endpoint"})),
    )
        .into_response()
}

async fn account_not_migrated() -> Response {
    (
        StatusCode::NOT_IMPLEMENTED,
        Json(json!({"error":"this legacy account endpoint is not bridged yet; use PocketBase collections directly"})),
    )
        .into_response()
}
