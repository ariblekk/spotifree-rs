//! Legacy account API backed by PostgreSQL. User-row locks serialize owned writes.
#[cfg(test)]
#[path = "accounts_tests.rs"]
mod tests;
use super::postgres::{now, random_id};
use axum::{
    Json, Router,
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, OriginalUri, State},
    http::{HeaderMap, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool, Row};
use std::{net::SocketAddr, sync::Arc};

type Result<T> = std::result::Result<T, ApiError>;
#[derive(Debug)]
struct ApiError(StatusCode, &'static str);
impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        eprintln!("account database operation failed: {error}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "account storage request failed",
        )
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (self.0, Json(json!({"error": self.1}))).into_response();
        if self.0 == StatusCode::TOO_MANY_REQUESTS {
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
fn unauth() -> ApiError {
    ApiError(StatusCode::UNAUTHORIZED, "invalid credentials")
}
fn missing() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "not found")
}
fn conflict(message: &'static str) -> ApiError {
    ApiError(StatusCode::CONFLICT, message)
}
fn generated() -> Result<String> {
    random_id().map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "random source unavailable",
        )
    })
}
fn digest(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
fn text(value: &Value, max: usize, empty: bool) -> Result<String> {
    let value = value.as_str().ok_or_else(|| bad("invalid text"))?;
    if value.len() > max
        || (!empty && value.trim().is_empty())
        || value.chars().any(char::is_control)
    {
        return Err(bad("invalid text"));
    }
    Ok(value.trim().into())
}
fn id(value: &Value) -> Result<String> {
    let value = value.as_str().ok_or_else(|| bad("invalid id"))?;
    if value.is_empty()
        || value.len() > 200
        || !value
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(bad("invalid id"));
    }
    Ok(value.into())
}
fn url(value: &Value) -> Result<Value> {
    if value.is_null() || value.as_str() == Some("") {
        return Ok(Value::Null);
    }
    let value = value.as_str().ok_or_else(|| bad("invalid HTTPS URL"))?;
    let parsed = reqwest::Url::parse(value).map_err(|_| bad("invalid HTTPS URL"))?;
    if value.len() > 2048
        || value.chars().any(char::is_whitespace)
        || parsed.scheme() != "https"
        || parsed.host_str().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(bad("invalid HTTPS URL"));
    }
    Ok(json!(value))
}
fn password(value: &Value) -> Result<String> {
    let value = value
        .as_str()
        .ok_or_else(|| bad("password must be 8-128 bytes"))?;
    if !(8..=128).contains(&value.len()) || value.contains('\0') {
        return Err(bad("password must be 8-128 bytes"));
    }
    Ok(value.into())
}
fn integer(value: &Value, max: i64, message: &'static str) -> Result<i64> {
    value
        .as_i64()
        .filter(|v| (0..=max).contains(v))
        .ok_or_else(|| bad(message))
}
fn track(value: &Value) -> Result<Value> {
    if !value.is_object() {
        return Err(bad("invalid track"));
    }
    let source = value
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or("spotify");
    let key = id(&value["id"])?;
    if !((source == "spotify" && key.len() == 22 && key.bytes().all(|c| c.is_ascii_alphanumeric()))
        || (source == "youtube" && key.len() == 11))
    {
        return Err(bad("invalid track id/source"));
    }
    let artists = artists(&value["artists"])?;
    let duration = if value["duration_ms"].is_null() {
        Value::Null
    } else {
        json!(integer(
            &value["duration_ms"],
            86_400_000,
            "invalid duration_ms"
        )?)
    };
    Ok(
        json!({"id": key, "source": source, "uri": format!("{}:{}:{}", source, if source == "spotify" {"track"} else {"video"}, key), "name": text(&value["name"],300,false)?, "artists": artists, "album": if value["album"].is_null() {Value::Null} else {json!(text(&value["album"],300,false)?)}, "image": url(&value["image"])?, "duration_ms": duration}),
    )
}
fn artists(value: &Value) -> Result<Vec<String>> {
    let list = value
        .as_array()
        .filter(|a| !a.is_empty() && a.len() <= 50)
        .ok_or_else(|| bad("invalid artists"))?;
    list.iter().map(|v| text(v, 300, false)).collect()
}
fn metadata(kind: &str, value: &Value) -> Result<Value> {
    if kind == "track" {
        return track(value);
    }
    let key = id(&value["id"])?;
    if key.len() != 22 || !key.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return Err(bad("invalid item id"));
    }
    let mut out = json!({"id": key, "name": text(&value["name"],300,false)?, "uri": format!("spotify:{kind}:{key}"), "image": url(&value["image"])?});
    if kind == "album" {
        out["artists"] = json!(artists(&value["artists"])?);
    }
    Ok(out)
}
#[derive(Clone)]
pub struct Store {
    pool: PgPool,
    trusted_proxies: Vec<std::net::IpAddr>,
    password_slots: Arc<tokio::sync::Semaphore>,
}
impl Store {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            trusted_proxies: super::traffic::trusted_proxies(),
            password_slots: Arc::new(tokio::sync::Semaphore::new(4)),
        }
    }
    async fn hash(&self, secret: String) -> Result<String> {
        let slot = self
            .password_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                ApiError(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "authentication busy; retry later",
                )
            })?;
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            use argon2::{Argon2, PasswordHasher, password_hash::SaltString};
            let mut salt = [0u8; 16];
            getrandom::fill(&mut salt).map_err(|_| bad("password hashing failed"))?;
            let salt = SaltString::encode_b64(&salt).map_err(|_| bad("password hashing failed"))?;
            Argon2::default()
                .hash_password(secret.as_bytes(), &salt)
                .map(|v| v.to_string())
                .map_err(|_| bad("password hashing failed"))
        })
        .await
        .map_err(|_| bad("password hashing failed"))?
    }
    async fn verify(&self, secret: String, hash: String) -> Result<bool> {
        let slot = self
            .password_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| {
                ApiError(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "authentication busy; retry later",
                )
            })?;
        tokio::task::spawn_blocking(move || {
            let _slot = slot;
            use argon2::{Argon2, PasswordHash, PasswordVerifier};
            PasswordHash::new(&hash).ok().is_some_and(|hash| {
                Argon2::default()
                    .verify_password(secret.as_bytes(), &hash)
                    .is_ok()
            })
        })
        .await
        .map_err(|_| unauth())
    }
}
pub fn known_path(path: &str) -> bool {
    matches!(
        path,
        "/v1/auth/register" | "/v1/auth/login" | "/v1/auth/logout" | "/v1/me"
    ) || path.starts_with("/v1/me/")
}
pub fn router<S: Clone + Send + Sync + 'static>(pool: Option<PgPool>) -> Router<S> {
    Router::new()
        .route("/v1/auth/{action}", any(handle))
        .route("/v1/me", any(handle))
        .route("/v1/me/{*rest}", any(handle))
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .with_state(pool.map(Store::new))
}
#[derive(sqlx::FromRow)]
struct User {
    id: String,
    username: String,
    password_hash: String,
    name: String,
    avatar_url: Option<String>,
    avatar_seed: Option<String>,
    avatar: Option<Vec<u8>>,
    avatar_type: Option<String>,
    created_at: i64,
}
impl User {
    fn profile(&self) -> Value {
        json!({"id":self.id,"username":self.username,"name":self.name,"avatar_url":if self.avatar.is_some() {Some("/v1/me/avatar")} else {self.avatar_url.as_deref()},"avatar_seed":self.avatar_seed,"created_at":self.created_at})
    }
}
#[derive(sqlx::FromRow)]
struct Device {
    id: String,
    name: String,
    last_seen: i64,
}
impl Device {
    fn json(&self) -> Value {
        json!({"id":self.id,"name":self.name,"last_seen":self.last_seen,"online":now()-self.last_seen < 60})
    }
}
#[derive(Clone, sqlx::FromRow)]
struct Record {
    id: String,
    data: Value,
    created_at: i64,
    updated_at: i64,
}
async fn records(
    db: &mut PgConnection,
    user: &str,
    collection: &str,
    limit: i64,
    offset: i64,
) -> Result<Vec<Record>> {
    Ok(sqlx::query_as("SELECT id,data,created_at,updated_at FROM account_records WHERE user_id=$1 AND collection=$2 ORDER BY created_at,id LIMIT $3 OFFSET $4").bind(user).bind(collection).bind(limit).bind(offset).fetch_all(db).await?)
}
async fn owned(db: &mut PgConnection, user: &str, collection: &str, key: &str) -> Result<Record> {
    id(&json!(key))?;
    sqlx::query_as("SELECT id,data,created_at,updated_at FROM account_records WHERE user_id=$1 AND collection=$2 AND id=$3").bind(user).bind(collection).bind(key).fetch_optional(db).await?.ok_or_else(missing)
}
async fn save(
    db: &mut PgConnection,
    user: &str,
    collection: &str,
    record: &mut Record,
) -> Result<()> {
    record.updated_at = now();
    sqlx::query("INSERT INTO account_records(collection,id,user_id,data,created_at,updated_at) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(collection,id) DO UPDATE SET data=EXCLUDED.data,updated_at=EXCLUDED.updated_at WHERE account_records.user_id=EXCLUDED.user_id")
        .bind(collection).bind(&record.id).bind(user).bind(&record.data).bind(record.created_at).bind(record.updated_at).execute(db).await?;
    Ok(())
}
fn record(data: Value) -> Result<Record> {
    Ok(Record {
        id: generated()?,
        data,
        created_at: now(),
        updated_at: now(),
    })
}
async fn erase(db: &mut PgConnection, user: &str, collection: &str, key: &str) -> Result<()> {
    sqlx::query("DELETE FROM account_records WHERE user_id=$1 AND collection=$2 AND id=$3")
        .bind(user)
        .bind(collection)
        .bind(key)
        .execute(db)
        .await?;
    Ok(())
}
async fn all(db: &mut PgConnection, user: &str, collection: &str) -> Result<Vec<Record>> {
    let rows = records(db, user, collection, 100001, 0).await?;
    if rows.len() > 100000 {
        return Err(ApiError(
            StatusCode::PAYLOAD_TOO_LARGE,
            "account too large for synchronous export/statistics",
        ));
    }
    Ok(rows)
}
async fn device(db: &mut PgConnection, user: &str, key: &str) -> Result<Device> {
    id(&json!(key))?;
    sqlx::query_as("SELECT id,name,last_seen FROM account_devices WHERE user_id=$1 AND id=$2")
        .bind(user)
        .bind(key)
        .fetch_optional(db)
        .await?
        .ok_or_else(missing)
}
async fn login(db: &mut PgConnection, user: &User, body: &Value) -> Result<Value> {
    let name = text(body.get("device_name").unwrap_or(&json!("Web")), 80, false)?;
    sqlx::query("DELETE FROM account_devices WHERE user_id=$1 AND id IN (SELECT device_id FROM account_sessions WHERE user_id=$1 AND expires_at <= $2)").bind(&user.id).bind(now()).execute(&mut *db).await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM account_sessions WHERE user_id=$1")
        .bind(&user.id)
        .fetch_one(&mut *db)
        .await?;
    if count >= 20 {
        return Err(ApiError(
            StatusCode::TOO_MANY_REQUESTS,
            "too many device sessions",
        ));
    }
    let key = generated()?;
    let token = format!("{}{}", generated()?, generated()?);
    let expires = now() + 30 * 86400;
    sqlx::query("INSERT INTO account_devices(id,user_id,name,last_seen) VALUES($1,$2,$3,$4)")
        .bind(&key)
        .bind(&user.id)
        .bind(name)
        .bind(now())
        .execute(&mut *db)
        .await?;
    sqlx::query(
        "INSERT INTO account_sessions(digest,user_id,device_id,expires_at) VALUES($1,$2,$3,$4)",
    )
    .bind(digest(&token))
    .bind(&user.id)
    .bind(&key)
    .bind(expires)
    .execute(db)
    .await?;
    let mut out = user.profile();
    out["user"] = user.profile();
    out["token"] = json!(token);
    out["token_type"] = json!("Bearer");
    out["device_id"] = json!(key);
    out["expires_at"] = json!(expires);
    Ok(out)
}
async fn rate(pool: &PgPool, ip: &str, name: Option<&str>) -> Result<()> {
    let mut tx = pool.begin().await?;
    // Serialize bucket allocation to enforce a bounded table across backend replicas.
    sqlx::query("SELECT pg_advisory_xact_lock(286547102)")
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM auth_attempts WHERE start_at <= $1")
        .bind(now() - 60)
        .execute(&mut *tx)
        .await?;
    for (key, max) in [
        (format!("ip:{ip}"), 30),
        (
            format!("name:{}", name.unwrap_or_default().to_lowercase()),
            10,
        ),
    ] {
        if max == 10 && name.is_none() {
            continue;
        }
        let key = digest(&key);
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM auth_attempts")
            .fetch_one(&mut *tx)
            .await?;
        if count >= 4096
            && !sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM auth_attempts WHERE key=$1)",
            )
            .bind(&key)
            .fetch_one(&mut *tx)
            .await?
        {
            return Err(ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "authentication busy; retry later",
            ));
        }
        let used: i32=sqlx::query_scalar("INSERT INTO auth_attempts(key,start_at,count) VALUES($1,$2,1) ON CONFLICT(key) DO UPDATE SET count=auth_attempts.count+1 RETURNING count").bind(key).bind(now()).fetch_one(&mut *tx).await?;
        if used > max {
            tx.commit().await?;
            return Err(ApiError(
                StatusCode::TOO_MANY_REQUESTS,
                "too many authentication attempts; retry in one minute",
            ));
        }
    }
    tx.commit().await?;
    Ok(())
}
async fn handle(
    State(store): State<Option<Store>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
    bytes: Bytes,
) -> Response {
    let mut response = if uri.path() == "/v1/me/player" || uri.path().starts_with("/v1/me/player/")
    {
        // Retired routes are static tombstones: no auth lookup, database writes, or retry loop.
        (
            StatusCode::GONE,
            Json(json!({
                "error": "Remote playback has been removed. Update your app and use local playback.",
                "code": "remote_playback_deprecated",
                "deprecated": true,
                "retryable": false
            })),
        ).into_response()
    } else {
        match store {
            Some(store) => run(&store, peer, &uri, method, &headers, bytes)
                .await
                .unwrap_or_else(IntoResponse::into_response),
            None => ApiError(
                StatusCode::SERVICE_UNAVAILABLE,
                "account storage not configured",
            )
            .into_response(),
        }
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    response
}
async fn run(
    store: &Store,
    peer: SocketAddr,
    uri: &axum::http::Uri,
    method: Method,
    headers: &HeaderMap,
    bytes: Bytes,
) -> Result<Response> {
    let path = uri.path();
    let mut body = json!({});
    if [Method::POST, Method::PUT, Method::PATCH, Method::DELETE].contains(&method)
        && path != "/v1/me/avatar"
    {
        if bytes.len() > 131072 {
            return Err(ApiError(
                StatusCode::PAYLOAD_TOO_LARGE,
                "JSON body exceeds 128 KiB",
            ));
        }
        if !bytes.is_empty() {
            body = serde_json::from_slice(&bytes).map_err(|_| bad("invalid JSON"))?;
        }
        if !body.is_object() {
            return Err(bad("JSON object required"));
        }
    }
    let mut limit = 20;
    let mut offset = 0;
    for (key, value) in reqwest::Url::parse(&format!("http://localhost{uri}"))
        .map_err(|_| bad("invalid query"))?
        .query_pairs()
    {
        if key == "limit" {
            limit = value
                .parse::<i64>()
                .map_err(|_| bad("invalid pagination"))?;
        }
        if key == "offset" {
            offset = value
                .parse::<i64>()
                .map_err(|_| bad("invalid pagination"))?;
        }
    }
    if !(1..=100).contains(&limit) || !(0..=100000).contains(&offset) {
        return Err(bad("invalid pagination"));
    }
    let login_path = path == "/v1/auth/login";
    if (path.starts_with("/v1/auth/") && path != "/v1/auth/logout")
        || path == "/v1/me/password"
        || (path == "/v1/me" && method == Method::DELETE)
    {
        let ip = super::traffic::client_ip(headers, peer.ip(), &store.trusted_proxies);
        rate(
            &store.pool,
            &ip,
            login_path.then(|| {
                body.get("username")
                    .or_else(|| body.get("identity"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
            }),
        )
        .await?;
    }
    let mut tx = store.pool.begin().await?;
    let out;
    if path == "/v1/auth/register" && method == Method::POST {
        let username = text(&body["username"], 32, false)?;
        if username.len() < 3
            || !username
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_')
        {
            return Err(bad("invalid username"));
        }
        let secret = password(&body["password"])?;
        for field in ["passwordConfirm", "password_confirm"] {
            if body.get(field).is_some_and(|v| v != &secret) {
                return Err(bad("password confirmation mismatch"));
            }
        }
        let hash = store.hash(secret).await?;
        let key = generated()?;
        let name = text(body.get("name").unwrap_or(&json!(username)), 100, false)?;
        let result=sqlx::query("INSERT INTO accounts(id,username,password_hash,name,created_at) VALUES($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING").bind(&key).bind(username).bind(hash).bind(name).bind(now()).execute(&mut *tx).await?;
        if result.rows_affected() == 0 {
            return Err(conflict("username already exists"));
        }
        let user: User = sqlx::query_as("SELECT * FROM accounts WHERE id=$1 FOR UPDATE")
            .bind(key)
            .fetch_one(&mut *tx)
            .await?;
        out = login(&mut tx, &user, &body).await?;
    } else if login_path && method == Method::POST {
        let username = text(
            body.get("username")
                .or_else(|| body.get("identity"))
                .or_else(|| body.get("email"))
                .unwrap_or(&Value::Null),
            254,
            false,
        )?;
        let secret = password(&body["password"])?;
        let user: Option<User> =
            sqlx::query_as("SELECT * FROM accounts WHERE lower(username)=lower($1) FOR UPDATE")
                .bind(username)
                .fetch_optional(&mut *tx)
                .await?;
        // Fixed Argon2 hash keeps password work for unknown users; no plaintext fallback.
        let dummy = "$argon2id$v=19$m=19456,t=2,p=1$c3BvdGlmcmVlLWR1bW15IQ$Y2bMtqHECAbfjY3/at9M9k2aQ5PYnHcY/BVHrZ6WVcA";
        let valid = store
            .verify(
                secret,
                user.as_ref()
                    .map(|u| u.password_hash.as_str())
                    .unwrap_or(dummy)
                    .into(),
            )
            .await?;
        let user = user.filter(|_| valid).ok_or_else(unauth)?;
        out = login(&mut tx, &user, &body).await?;
    } else {
        let token = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .filter(|v| !v.is_empty() && v.len() <= 4096)
            .ok_or(ApiError(
                StatusCode::UNAUTHORIZED,
                "authentication required",
            ))?;
        let session = sqlx::query(
            "SELECT user_id,device_id FROM account_sessions WHERE digest=$1 AND expires_at>$2",
        )
        .bind(digest(token))
        .bind(now())
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ApiError(
            StatusCode::UNAUTHORIZED,
            "invalid or expired session",
        ))?;
        let uid: String = session.get("user_id");
        let did: String = session.get("device_id");
        let mut user: User = sqlx::query_as("SELECT * FROM accounts WHERE id=$1 FOR UPDATE")
            .bind(&uid)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(unauth)?;
        // Recheck after acquiring lock: logout/password changes may have revoked it.
        if !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM account_sessions WHERE digest=$1 AND expires_at>$2)",
        )
        .bind(digest(token))
        .bind(now())
        .fetch_one(&mut *tx)
        .await?
        {
            return Err(unauth());
        }
        sqlx::query("UPDATE account_devices SET last_seen=$1 WHERE id=$2")
            .bind(now())
            .bind(&did)
            .execute(&mut *tx)
            .await?;
        if path == "/v1/auth/logout" && method == Method::POST {
            sqlx::query("DELETE FROM account_devices WHERE id=$1 AND user_id=$2")
                .bind(&did)
                .bind(&uid)
                .execute(&mut *tx)
                .await?;
            out = json!({"ok":true});
        } else if path == "/v1/me" {
            match method {
                Method::GET => out = user.profile(),
                Method::PATCH => {
                    if let Some(name) = body.get("name") {
                        user.name = text(name, 100, false)?;
                    }
                    if let Some(value) = body.get("avatar_url") {
                        user.avatar_url = url(value)?.as_str().map(str::to_string);
                        user.avatar = None;
                    }
                    if let Some(value) = body.get("avatar_seed") {
                        user.avatar_seed = if value.is_null() {
                            None
                        } else {
                            Some(text(value, 100, false)?)
                        };
                    }
                    if !["name", "avatar_url", "avatar_seed"]
                        .iter()
                        .any(|key| body.get(key).is_some())
                    {
                        return Err(bad("name, avatar_url, or avatar_seed required"));
                    }
                    sqlx::query("UPDATE accounts SET name=$1,avatar_url=$2,avatar_seed=$3,avatar=$4 WHERE id=$5").bind(&user.name).bind(&user.avatar_url).bind(&user.avatar_seed).bind(&user.avatar).bind(&uid).execute(&mut *tx).await?;
                    out = user.profile();
                }
                Method::DELETE => {
                    if !store
                        .verify(
                            body["password"].as_str().ok_or_else(unauth)?.into(),
                            user.password_hash,
                        )
                        .await?
                    {
                        return Err(unauth());
                    }
                    sqlx::query("DELETE FROM accounts WHERE id=$1")
                        .bind(&uid)
                        .execute(&mut *tx)
                        .await?;
                    out = json!({"ok":true});
                }
                _ => {
                    return Err(ApiError(
                        StatusCode::METHOD_NOT_ALLOWED,
                        "method not allowed",
                    ));
                }
            }
        } else if path == "/v1/me/password" {
            if method != Method::PATCH {
                return Err(ApiError(
                    StatusCode::METHOD_NOT_ALLOWED,
                    "method not allowed",
                ));
            }
            let current = body
                .get("current_password")
                .or_else(|| body.get("old_password"))
                .or_else(|| body.get("oldPassword"))
                .and_then(Value::as_str)
                .ok_or_else(unauth)?;
            let secret = password(
                body.get("new_password")
                    .or_else(|| body.get("newPassword"))
                    .or_else(|| body.get("password"))
                    .unwrap_or(&Value::Null),
            )?;
            if body.get("passwordConfirm").is_some_and(|v| v != &secret) {
                return Err(bad("password confirmation mismatch"));
            }
            if !store.verify(current.into(), user.password_hash).await? {
                return Err(unauth());
            }
            sqlx::query("UPDATE accounts SET password_hash=$1 WHERE id=$2")
                .bind(store.hash(secret).await?)
                .bind(&uid)
                .execute(&mut *tx)
                .await?;
            if body["revoke_other_sessions"] != false {
                sqlx::query("DELETE FROM account_devices WHERE user_id=$1 AND id<>$2")
                    .bind(&uid)
                    .bind(&did)
                    .execute(&mut *tx)
                    .await?;
            }
            out = json!({"ok":true});
        } else if path == "/v1/me/avatar" {
            if method == Method::GET {
                let bytes = user.avatar.ok_or_else(missing)?;
                let mime = user
                    .avatar_type
                    .unwrap_or("application/octet-stream".into());
                tx.commit().await?;
                return Ok(([(header::CONTENT_TYPE, mime)], bytes).into_response());
            }
            if method == Method::DELETE {
                user.avatar = None;
                user.avatar_url = None;
                user.avatar_type = None;
            } else if method == Method::PUT {
                let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
                    "image/png"
                } else if bytes.starts_with(b"\xff\xd8\xff") {
                    "image/jpeg"
                } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
                    "image/webp"
                } else {
                    return Err(bad("avatar must be PNG, JPEG, or WebP"));
                };
                user.avatar = Some(bytes.to_vec());
                user.avatar_type = Some(mime.into());
                user.avatar_url = None;
            } else {
                return Err(ApiError(
                    StatusCode::METHOD_NOT_ALLOWED,
                    "method not allowed",
                ));
            }
            sqlx::query("UPDATE accounts SET avatar=$1,avatar_type=$2,avatar_url=$3 WHERE id=$4")
                .bind(&user.avatar)
                .bind(&user.avatar_type)
                .bind(&user.avatar_url)
                .bind(&uid)
                .execute(&mut *tx)
                .await?;
            out = user.profile();
        } else {
            out = dispatch(&mut tx, &user, &method, path, &body, (limit, offset)).await?;
        }
    }
    tx.commit().await?;
    if path == "/v1/me/events" {
        return Ok((
            [(header::CONTENT_TYPE, "text/event-stream")],
            format!("retry: 3000\nevent: sync\ndata: {out}\n\n"),
        )
            .into_response());
    }
    Ok(Json(out).into_response())
}

async fn dispatch(
    db: &mut PgConnection,
    profile: &User,
    method: &Method,
    path: &str,
    body: &Value,
    (limit, offset): (i64, i64),
) -> Result<Value> {
    let user = profile.id.as_str();
    for (suffix, kind, collection) in [
        ("tracks", "track", "saved_tracks"),
        ("albums", "album", "saved_albums"),
        ("artists", "artist", "saved_artists"),
    ] {
        if path == format!("/v1/me/{suffix}") {
            if method == Method::GET {
                let rows=sqlx::query_as::<_,Record>("SELECT id,data,created_at,updated_at FROM account_records WHERE user_id=$1 AND collection=$2 ORDER BY created_at DESC,id DESC LIMIT $3 OFFSET $4").bind(user).bind(collection).bind(limit).bind(offset).fetch_all(db).await?;
                return Ok(
                    json!({"limit":limit,"offset":offset,"items":rows.iter().map(|r|json!({kind:r.data[kind],"added_at":r.created_at})).collect::<Vec<_>>()}),
                );
            }
            if method == Method::PUT || method == Method::DELETE {
                let value = if method == Method::PUT {
                    metadata(kind, &body[kind])?
                } else {
                    json!({"id":id(&body["id"])?})
                };
                let existing=sqlx::query_as::<_,Record>("SELECT id,data,created_at,updated_at FROM account_records WHERE user_id=$1 AND collection=$2 AND data->>'item_id'=$3").bind(user).bind(collection).bind(value["id"].as_str()).fetch_optional(&mut *db).await?;
                if method == Method::PUT {
                    let mut row = existing.unwrap_or(record(json!({"item_id":value["id"]}))?);
                    row.data[kind] = value;
                    save(db, user, collection, &mut row).await?;
                } else if let Some(row) = existing {
                    erase(db, user, collection, &row.id).await?;
                }
                return Ok(json!({"ok":true}));
            }
            return Err(ApiError(
                StatusCode::METHOD_NOT_ALLOWED,
                "method not allowed",
            ));
        }
    }
    if path == "/v1/me/playlists" || path.starts_with("/v1/me/playlists/") {
        return playlists(db, user, method, path, body, limit, offset).await;
    }
    if path == "/v1/me/history" {
        return history(db, user, method, body, limit, offset).await;
    }
    if path == "/v1/me/stats" && method == Method::GET {
        return stats(db, user, limit, offset).await;
    }
    if path == "/v1/me/devices" && method == Method::GET {
        let devices = sqlx::query_as::<_, Device>(
            "SELECT id,name,last_seen FROM account_devices WHERE user_id=$1 ORDER BY last_seen,id",
        )
        .bind(user)
        .fetch_all(db)
        .await?;
        return Ok(json!({"items":devices.iter().map(Device::json).collect::<Vec<_>>()}));
    }
    if let Some(key) = path.strip_prefix("/v1/me/devices/") {
        let mut target = device(db, user, key).await?;
        if method == Method::PATCH {
            target.name = text(&body["name"], 80, false)?;
            sqlx::query("UPDATE account_devices SET name=$1 WHERE id=$2 AND user_id=$3")
                .bind(&target.name)
                .bind(key)
                .bind(user)
                .execute(db)
                .await?;
            return Ok(target.json());
        }
        if method == Method::DELETE {
            sqlx::query("DELETE FROM account_devices WHERE id=$1 AND user_id=$2")
                .bind(key)
                .bind(user)
                .execute(db)
                .await?;
            return Ok(json!({"ok":true}));
        }
    }
    if path == "/v1/me/events" && method == Method::GET {
        return Ok(json!({"user_id":user}));
    }
    if path == "/v1/me/export" && method == Method::GET {
        let mut out = json!({"exported_at":now(),"profile":profile.profile(),"saved":{},"playlists":[],"history":[],"devices":[]});
        for (collection, kind) in [
            ("saved_tracks", "track"),
            ("saved_albums", "album"),
            ("saved_artists", "artist"),
        ] {
            out["saved"][format!("{kind}s")] = json!(
                all(db, user, collection)
                    .await?
                    .iter()
                    .map(|r| json!({kind:r.data[kind],"added_at":r.created_at}))
                    .collect::<Vec<_>>()
            );
        }
        let rows = all(db, user, "playlist_tracks").await?;
        let mut lists = Vec::new();
        for row in all(db, user, "playlists").await? {
            let mut list = playlist_json(&row);
            let mut tracks: Vec<_> = rows
                .iter()
                .filter(|r| r.data["playlist"] == row.id)
                .cloned()
                .collect();
            tracks.sort_by_key(|r| {
                (
                    r.data["position"].as_i64().unwrap_or(0),
                    r.created_at,
                    r.id.clone(),
                )
            });
            list["tracks"] = json!(tracks.iter().map(playlist_track).collect::<Vec<_>>());
            lists.push(list);
        }
        out["playlists"] = json!(lists);
        out["history"]=json!(all(db,user,"history").await?.iter().map(|r|json!({"event_id":r.data["event_id"],"track":r.data["track"],"played_at":r.data["played_at"]})).collect::<Vec<_>>());
        out["devices"] = json!(
            sqlx::query_as::<_, Device>(
                "SELECT id,name,last_seen FROM account_devices WHERE user_id=$1 ORDER BY id"
            )
            .bind(user)
            .fetch_all(db)
            .await?
            .iter()
            .map(Device::json)
            .collect::<Vec<_>>()
        );
        return Ok(out);
    }
    Err(ApiError(StatusCode::NOT_FOUND, "unknown account API path"))
}
fn playlist_json(row: &Record) -> Value {
    json!({"id":row.id,"name":row.data["name"],"description":row.data["description"],"image":row.data["cover_url"],"created_at":row.created_at})
}
fn playlist_track(row: &Record) -> Value {
    json!({"track":row.data["track"],"added_at":row.created_at,"position":row.data["position"]})
}
async fn playlists(
    db: &mut PgConnection,
    user: &str,
    method: &Method,
    path: &str,
    body: &Value,
    limit: i64,
    offset: i64,
) -> Result<Value> {
    if path == "/v1/me/playlists" {
        if method == Method::GET {
            let rows=sqlx::query_as::<_,Record>("SELECT id,data,created_at,updated_at FROM account_records WHERE user_id=$1 AND collection='playlists' ORDER BY created_at DESC,id DESC LIMIT $2 OFFSET $3").bind(user).bind(limit).bind(offset).fetch_all(db).await?;
            return Ok(
                json!({"limit":limit,"offset":offset,"items":rows.iter().map(playlist_json).collect::<Vec<_>>()}),
            );
        }
        if method == Method::POST {
            let mut row = record(
                json!({"name":text(&body["name"],100,false)?,"description":text(body.get("description").unwrap_or(&json!("")),2000,true)?,"cover_url":url(&body["image"])?}),
            )?;
            save(db, user, "playlists", &mut row).await?;
            return Ok(playlist_json(&row));
        }
        return Err(ApiError(
            StatusCode::METHOD_NOT_ALLOWED,
            "method not allowed",
        ));
    }
    let parts: Vec<_> = path
        .trim_start_matches("/v1/me/playlists/")
        .split('/')
        .collect();
    let mut row = owned(db, user, "playlists", parts[0]).await?;
    if parts.len() == 1 {
        if method == Method::GET {
            let mut out = playlist_json(&row);
            out["limit"] = json!(limit);
            out["offset"] = json!(offset);
            out["items"] = json!(
                playlist_rows(db, user, &row.id, limit, offset)
                    .await?
                    .iter()
                    .map(playlist_track)
                    .collect::<Vec<_>>()
            );
            return Ok(out);
        }
        if method == Method::DELETE {
            sqlx::query("DELETE FROM account_records WHERE user_id=$1 AND collection='playlist_tracks' AND data->>'playlist'=$2").bind(user).bind(&row.id).execute(&mut *db).await?;
            erase(db, user, "playlists", &row.id).await?;
            return Ok(json!({"ok":true}));
        }
        if method == Method::PATCH {
            if let Some(value) = body.get("name") {
                row.data["name"] = json!(text(value, 100, false)?);
            }
            if let Some(value) = body.get("description") {
                row.data["description"] = json!(text(value, 2000, true)?);
            }
            if let Some(value) = body.get("image") {
                row.data["cover_url"] = url(value)?;
            }
            if !["name", "description", "image"]
                .iter()
                .any(|key| body.get(key).is_some())
            {
                return Err(bad("nothing to update"));
            }
            save(db, user, "playlists", &mut row).await?;
            return Ok(playlist_json(&row));
        }
    }
    if parts.get(1) == Some(&"tracks") {
        if parts.len() == 2 && method == Method::POST {
            let value = track(&body["track"])?;
            let existing=sqlx::query_as::<_,Record>("SELECT id,data,created_at,updated_at FROM account_records WHERE user_id=$1 AND collection='playlist_tracks' AND data->>'playlist'=$2 AND data->>'item_id'=$3").bind(user).bind(&row.id).bind(value["id"].as_str()).fetch_optional(&mut *db).await?;
            let tail:Option<i64>=sqlx::query_scalar("SELECT max((data->>'position')::bigint) FROM account_records WHERE user_id=$1 AND collection='playlist_tracks' AND data->>'playlist'=$2").bind(user).bind(&row.id).fetch_one(&mut *db).await?;
            let mut item = existing.unwrap_or(record(
                json!({"playlist":row.id,"item_id":value["id"],"position":tail.unwrap_or(-1)+1}),
            )?);
            item.data["track"] = value;
            save(db, user, "playlist_tracks", &mut item).await?;
            return Ok(json!({"ok":true}));
        }
        if parts.len() == 3 && parts[2] == "reorder" && method == Method::PUT {
            let mut rows = playlist_rows(db, user, &row.id, 10000, 0).await?;
            if rows.len() == 10000 {
                return Err(bad("playlist too large to reorder"));
            }
            let start = integer(
                &body["range_start"],
                rows.len() as i64,
                "invalid reorder range",
            )? as usize;
            let length = integer(
                body.get("range_length").unwrap_or(&json!(1)),
                rows.len() as i64,
                "invalid reorder range",
            )? as usize;
            let before = integer(
                &body["insert_before"],
                rows.len() as i64,
                "invalid reorder range",
            )? as usize;
            if length == 0 || start + length > rows.len() {
                return Err(bad("invalid reorder range"));
            }
            if before < start || before > start + length {
                let moved: Vec<_> = rows.drain(start..start + length).collect();
                let index = if before > start {
                    before - length
                } else {
                    before
                };
                rows.splice(index..index, moved);
                for (position, row) in rows.iter_mut().enumerate() {
                    row.data["position"] = json!(position);
                    save(db, user, "playlist_tracks", row).await?;
                }
            }
            return Ok(json!({"ok":true}));
        }
        if parts.len() == 3 && method == Method::DELETE {
            let key = id(&json!(parts[2]))?;
            sqlx::query("DELETE FROM account_records WHERE user_id=$1 AND collection='playlist_tracks' AND data->>'playlist'=$2 AND data->>'item_id'=$3").bind(user).bind(&row.id).bind(key).execute(db).await?;
            return Ok(json!({"ok":true}));
        }
    }
    Err(ApiError(
        StatusCode::METHOD_NOT_ALLOWED,
        "method not allowed",
    ))
}
async fn playlist_rows(
    db: &mut PgConnection,
    user: &str,
    key: &str,
    limit: i64,
    offset: i64,
) -> Result<Vec<Record>> {
    Ok(sqlx::query_as("SELECT id,data,created_at,updated_at FROM account_records WHERE user_id=$1 AND collection='playlist_tracks' AND data->>'playlist'=$2 ORDER BY (data->>'position')::bigint,created_at,id LIMIT $3 OFFSET $4").bind(user).bind(key).bind(limit).bind(offset).fetch_all(db).await?)
}
async fn history(
    db: &mut PgConnection,
    user: &str,
    method: &Method,
    body: &Value,
    limit: i64,
    offset: i64,
) -> Result<Value> {
    if method == Method::GET {
        let total: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM account_records WHERE user_id=$1 AND collection='history'",
        )
        .bind(user)
        .fetch_one(&mut *db)
        .await?;
        let rows=sqlx::query_as::<_,Record>("SELECT id,data,created_at,updated_at FROM account_records WHERE user_id=$1 AND collection='history' ORDER BY (data->>'played_at')::bigint DESC,id DESC LIMIT $2 OFFSET $3").bind(user).bind(limit).bind(offset).fetch_all(db).await?;
        return Ok(
            json!({"total":total,"limit":limit,"offset":offset,"items":rows.iter().map(|r|json!({"event_id":r.data["event_id"],"track":r.data["track"],"played_at":r.data["played_at"]})).collect::<Vec<_>>()}),
        );
    }
    if method == Method::POST {
        let key = id(&body["event_id"])?;
        let value = track(&body["track"])?;
        let played = integer(
            body.get("played_at").unwrap_or(&json!(now())),
            now() + 300,
            "invalid played_at",
        )?;
        let row = record(json!({"event_id":key,"track":value,"played_at":played}))?;
        sqlx::query("INSERT INTO account_records(collection,id,user_id,data,created_at,updated_at) VALUES('history',$1,$2,$3,$4,$4) ON CONFLICT DO NOTHING").bind(&row.id).bind(user).bind(&row.data).bind(row.created_at).execute(&mut *db).await?;
        return Ok(json!({"ok":true}));
    }
    if method == Method::DELETE {
        sqlx::query("DELETE FROM account_records WHERE user_id=$1 AND collection='history'")
            .bind(user)
            .execute(db)
            .await?;
        return Ok(json!({"ok":true}));
    }
    Err(ApiError(
        StatusCode::METHOD_NOT_ALLOWED,
        "method not allowed",
    ))
}
async fn stats(db: &mut PgConnection, user: &str, limit: i64, offset: i64) -> Result<Value> {
    let rows = all(db, user, "history").await?;
    let mut tracks = std::collections::BTreeMap::<String, Value>::new();
    let mut artists = std::collections::BTreeMap::<String, i64>::new();
    for row in &rows {
        let value = &row.data["track"];
        let key = format!(
            "{}:{}",
            value["source"].as_str().unwrap_or("spotify"),
            value["id"].as_str().unwrap_or_default()
        );
        let entry = tracks
            .entry(key)
            .or_insert(json!({"track":value,"play_count":0,"last_played":0}));
        entry["play_count"] = json!(entry["play_count"].as_i64().unwrap_or(0) + 1);
        entry["last_played"] = json!(
            entry["last_played"]
                .as_i64()
                .unwrap_or(0)
                .max(row.data["played_at"].as_i64().unwrap_or(0))
        );
        if let Some(names) = value["artists"].as_array() {
            let names: std::collections::BTreeSet<_> =
                names.iter().filter_map(Value::as_str).collect();
            for name in names {
                *artists.entry(name.into()).or_default() += 1;
            }
        }
    }
    let mut tracks: Vec<_> = tracks.into_values().collect();
    tracks.sort_by_key(|v| {
        (
            std::cmp::Reverse(v["play_count"].as_i64().unwrap_or(0)),
            std::cmp::Reverse(v["last_played"].as_i64().unwrap_or(0)),
        )
    });
    let mut artists: Vec<_> = artists
        .into_iter()
        .map(|(name, count)| json!({"name":name,"play_count":count}))
        .collect();
    artists.sort_by_key(|v| std::cmp::Reverse(v["play_count"].as_i64().unwrap_or(0)));
    Ok(
        json!({"total_plays":rows.len(),"limit":limit,"offset":offset,"top_tracks":tracks.into_iter().skip(offset as usize).take(limit as usize).collect::<Vec<_>>(),"top_artists":artists.into_iter().skip(offset as usize).take(limit as usize).collect::<Vec<_>>()}),
    )
}
