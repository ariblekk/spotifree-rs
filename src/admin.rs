//! Single-admin lyrics dashboard. No public registration; credentials stay server-side.
#[cfg(test)]
#[path = "admin_tests.rs"]
mod tests;
use super::{deny, valid_id};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use spotifree_rs::{Lyrics, TrackExtras};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::Mutex as AsyncMutex;

type HmacSha256 = Hmac<Sha256>;
const SESSION_TTL: Duration = Duration::from_secs(8 * 3600);
const MAX_BODY: usize = 300 * 1024;

pub struct Store {
    storage: Option<super::lyrics_storage::Storage>,
    credentials: Option<Credentials>,
    sessions: Mutex<HashMap<String, Session>>,
    // ponytail: global 10 login attempts/minute per process; add trusted-peer IP limits for multiple admins.
    attempts: Mutex<(Instant, u32)>,
    writes: AsyncMutex<()>,
    secure: bool,
}
struct Credentials {
    key: [u8; 32],
    digest: Vec<u8>,
}
struct Session {
    expires: Instant,
    csrf: String,
}
#[derive(Deserialize)]
struct Login {
    email: String,
    password: String,
}
#[derive(Serialize, Deserialize)]
struct Entry {
    track_id: String,
    filename: String,
    text: String,
    #[serde(default)]
    draft: bool,
}
#[derive(Serialize)]
struct Summary {
    track_id: String,
    filename: String,
    draft: bool,
}
#[derive(Deserialize)]
struct Upload {
    filename: String,
    text: String,
}

fn random() -> Result<String, getrandom::Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}
fn credential_mac(key: &[u8], email: &str, password: &str) -> HmacSha256 {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key).expect("HMAC accepts any key size");
    mac.update(email.as_bytes());
    mac.update(&[0]);
    mac.update(password.as_bytes());
    mac
}
impl Store {
    pub fn from_env() -> Result<Self, Box<dyn std::error::Error>> {
        let email = std::env::var("ADMIN_EMAIL").unwrap_or_default();
        let password = std::env::var("ADMIN_PASSWORD").unwrap_or_default();
        let credentials = if email.is_empty() && password.is_empty() {
            None
        } else {
            if email.len() > 254
                || !email.contains('@')
                || email.contains('\0')
                || password.len() < 16
                || password.len() > 256
            {
                return Err(
                    "ADMIN_EMAIL must be an email; ADMIN_PASSWORD must contain 16–256 bytes".into(),
                );
            }
            let mut key = [0u8; 32];
            getrandom::fill(&mut key)?;
            let digest = credential_mac(&key, &email, &password)
                .finalize()
                .into_bytes()
                .to_vec();
            Some(Credentials { key, digest })
        };
        let secure = match std::env::var("ADMIN_COOKIE_SECURE").as_deref() {
            Ok("false") => false,
            Ok("true") | Err(_) => true,
            _ => return Err("ADMIN_COOKIE_SECURE must be true or false".into()),
        };
        let storage = super::lyrics_storage::Storage::from_env()?;
        Ok(Self {
            storage,
            credentials,
            secure,
            sessions: Mutex::new(HashMap::new()),
            attempts: Mutex::new((Instant::now(), 0)),
            writes: AsyncMutex::new(()),
        })
    }
    fn cookie(&self, token: &str, age: u64) -> HeaderValue {
        HeaderValue::from_str(&format!(
            "spotifree_admin={token}; Path=/admin/api; HttpOnly; SameSite=Strict; Max-Age={age}{}",
            if self.secure { "; Secure" } else { "" }
        ))
        .expect("cookie contains only generated ASCII")
    }
    fn token<'a>(&self, headers: &'a HeaderMap) -> Option<&'a str> {
        headers
            .get(header::COOKIE)?
            .to_str()
            .ok()?
            .split(';')
            .find_map(|part| part.trim().strip_prefix("spotifree_admin="))
    }
    fn authorized(&self, headers: &HeaderMap, mutation: bool) -> Option<String> {
        let token = self.token(headers)?;
        let mut sessions = self.sessions.lock().ok()?;
        sessions.retain(|_, s| s.expires > Instant::now());
        let session = sessions.get(token)?;
        if mutation
            && headers.get("x-admin-csrf").and_then(|v| v.to_str().ok())
                != Some(session.csrf.as_str())
        {
            return None;
        }
        Some(session.csrf.clone())
    }
    async fn entry(&self, id: &str) -> Result<Option<Entry>, super::lyrics_storage::Error> {
        let Some(storage) = &self.storage else {
            return Ok(None);
        };
        let Some(record) = storage.find(id).await? else {
            return Ok(None);
        };
        let text = storage.text(&record).await?;
        Ok(Some(Entry {
            track_id: record.track_id,
            filename: record.filename,
            text,
            draft: false,
        }))
    }
    pub async fn lyrics(
        &self,
        id: &str,
    ) -> Result<Option<TrackExtras>, Box<dyn std::error::Error + Send + Sync>> {
        let Some(entry) = self.entry(id).await? else {
            return Ok(None);
        };
        let mut lyrics = parse(&entry.filename, &entry.text).map_err(std::io::Error::other)?;
        lyrics.source = "blexsy".into();
        Ok(Some(TrackExtras {
            isrc: None,
            lyrics: Some(lyrics),
        }))
    }
}
fn parse(filename: &str, text: &str) -> Result<Lyrics, &'static str> {
    if filename.is_empty()
        || filename.len() > 120
        || filename
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
    {
        return Err("invalid filename");
    }
    let extension = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if extension != "txt" && extension != "lrc" {
        return Err("upload a .txt or .lrc file");
    }
    Lyrics::from_local(text, extension == "lrc")
}
fn storage_failure(error: super::lyrics_storage::Error) -> Response {
    let (status, code) = error.details();
    eprintln!("lyrics storage error [{code}]: {error}");
    (
        status,
        Json(serde_json::json!({"error": error.to_string(), "code": code})),
    )
        .into_response()
}
fn failure() -> Response {
    deny(
        StatusCode::INTERNAL_SERVER_ERROR,
        "lyrics storage unavailable",
    )
}
fn unauthenticated() -> Response {
    deny(
        StatusCode::UNAUTHORIZED,
        "admin session or CSRF token missing/expired",
    )
}

pub fn router<S: Clone + Send + Sync + 'static>(store: Arc<Store>) -> Router<S> {
    Router::new()
        .route("/admin/api/login", post(login))
        .route("/admin/api/session", get(session))
        .route("/admin/api/logout", post(logout))
        .route(
            "/admin/api/{*path}",
            get(|| async { deny(StatusCode::NOT_FOUND, "unknown admin API path") }),
        )
        .route("/admin/api/lyrics", get(list))
        .route("/admin/api/drafts/{id}", axum::routing::put(save_draft))
        .route("/admin/api/lyrics/{id}/publish", post(publish))
        .route(
            "/admin/api/lyrics/{id}",
            get(read).put(upload).delete(remove),
        )
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(store)
}
async fn login(
    State(store): State<Arc<Store>>,
    headers: HeaderMap,
    Json(body): Json<Login>,
) -> Response {
    // JSON-only login plus a custom header prevents cross-origin form/login CSRF.
    if headers.get("x-admin-request").and_then(|v| v.to_str().ok()) != Some("1") {
        return deny(StatusCode::FORBIDDEN, "admin request header required");
    }
    let Some(credentials) = &store.credentials else {
        return deny(StatusCode::SERVICE_UNAVAILABLE, "admin login is disabled");
    };
    {
        let Ok(mut attempts) = store.attempts.lock() else {
            return failure();
        };
        if attempts.0.elapsed() >= Duration::from_secs(60) {
            *attempts = (Instant::now(), 0);
        }
        if attempts.1 >= 10 {
            let mut response = deny(
                StatusCode::TOO_MANY_REQUESTS,
                "too many login attempts; retry in 60 seconds",
            );
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static("60"));
            return response;
        }
        attempts.1 += 1;
    }
    if body.email.len() > 254
        || body.email.contains('\0')
        || body.password.len() > 256
        || credential_mac(&credentials.key, &body.email, &body.password)
            .verify_slice(&credentials.digest)
            .is_err()
    {
        return deny(StatusCode::UNAUTHORIZED, "invalid admin credentials");
    }
    let (Ok(token), Ok(csrf)) = (random(), random()) else {
        return failure();
    };
    {
        let Ok(mut sessions) = store.sessions.lock() else {
            return failure();
        };
        sessions.retain(|_, s| s.expires > Instant::now());
        if let Some(old) = store.token(&headers) {
            sessions.remove(old);
        }
        if sessions.len() >= 8 {
            return deny(StatusCode::TOO_MANY_REQUESTS, "too many admin sessions");
        }
        sessions.insert(
            token.clone(),
            Session {
                expires: Instant::now() + SESSION_TTL,
                csrf: csrf.clone(),
            },
        );
    }
    let mut response = Json(serde_json::json!({"csrf": csrf})).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        store.cookie(&token, SESSION_TTL.as_secs()),
    );
    response
}
async fn session(State(store): State<Arc<Store>>, headers: HeaderMap) -> Response {
    match store.authorized(&headers, false) {
        Some(csrf) => Json(serde_json::json!({"csrf": csrf})).into_response(),
        None => unauthenticated(),
    }
}
async fn logout(State(store): State<Arc<Store>>, headers: HeaderMap) -> Response {
    if store.authorized(&headers, true).is_none() {
        return unauthenticated();
    }
    if let (Some(token), Ok(mut sessions)) = (store.token(&headers), store.sessions.lock()) {
        sessions.remove(token);
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response
        .headers_mut()
        .insert(header::SET_COOKIE, store.cookie("", 0));
    response
}
async fn list(State(store): State<Arc<Store>>, headers: HeaderMap) -> Response {
    if store.authorized(&headers, false).is_none() {
        return unauthenticated();
    }
    let Some(storage) = &store.storage else {
        return storage_failure(super::lyrics_storage::Error::NotConfigured);
    };
    let items = match storage.list().await {
        Ok(items) => items,
        Err(error) => return storage_failure(error),
    };
    let drafts = match storage.drafts().await {
        Ok(items) => items,
        Err(error) => return storage_failure(error),
    };
    let mut items: Vec<_> = items
        .into_iter()
        .filter(|item| !drafts.iter().any(|draft| draft.track_id == item.track_id))
        .map(|item| Summary {
            track_id: item.track_id,
            filename: item.filename,
            draft: false,
        })
        .collect();
    items.extend(drafts.into_iter().map(|item| Summary {
        track_id: item.track_id,
        filename: item.filename,
        draft: true,
    }));
    Json(items).into_response()
}
async fn read(
    State(store): State<Arc<Store>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if store.authorized(&headers, false).is_none() {
        return unauthenticated();
    }
    if !valid_id(&id) {
        return deny(StatusCode::BAD_REQUEST, "invalid track id");
    }
    if store.storage.is_none() {
        return storage_failure(super::lyrics_storage::Error::NotConfigured);
    }
    if let Some(storage) = &store.storage {
        match storage.draft(&id).await {
            Ok(Some(item)) => {
                return Json(Entry {
                    track_id: item.track_id,
                    filename: item.filename,
                    text: item.text,
                    draft: true,
                })
                .into_response();
            }
            Ok(None) => {}
            Err(error) => return storage_failure(error),
        }
    }
    match store.entry(&id).await {
        Ok(Some(entry)) => Json(entry).into_response(),
        Ok(None) => deny(StatusCode::NOT_FOUND, "uploaded lyrics not found"),
        Err(error) => storage_failure(error),
    }
}
async fn upload(
    State(store): State<Arc<Store>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Upload>,
) -> Response {
    if store.authorized(&headers, true).is_none() {
        return unauthenticated();
    }
    if !valid_id(&id) {
        return deny(StatusCode::BAD_REQUEST, "invalid track id");
    }
    if let Err(message) = parse(&body.filename, &body.text) {
        return deny(StatusCode::BAD_REQUEST, message);
    }
    let _guard = store.writes.lock().await;
    let Some(storage) = &store.storage else {
        return storage_failure(super::lyrics_storage::Error::NotConfigured);
    };
    match storage.save(&id, &body.filename, &body.text).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => storage_failure(error),
    }
}
async fn save_draft(
    State(store): State<Arc<Store>>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<Upload>,
) -> Response {
    if store.authorized(&headers, true).is_none() {
        return unauthenticated();
    }
    if !valid_id(&id) {
        return deny(StatusCode::BAD_REQUEST, "invalid track id");
    }
    if body.text.len() > 256 * 1024 || body.text.contains('\0') {
        return deny(
            StatusCode::BAD_REQUEST,
            "draft must be UTF-8 text up to 256 KiB without NUL bytes",
        );
    }
    // Drafts may be empty or unfinished LRC; enforce full lyrics validation at Publish.
    if let Err(message) = parse(&body.filename, "[00:00.00]Draft") {
        return deny(StatusCode::BAD_REQUEST, message);
    }
    let _guard = store.writes.lock().await;
    let Some(storage) = &store.storage else {
        return storage_failure(super::lyrics_storage::Error::NotConfigured);
    };
    match storage.save_draft(&id, &body.filename, &body.text).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => storage_failure(error),
    }
}
async fn publish(
    State(store): State<Arc<Store>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if store.authorized(&headers, true).is_none() {
        return unauthenticated();
    }
    if !valid_id(&id) {
        return deny(StatusCode::BAD_REQUEST, "invalid track id");
    }
    let _guard = store.writes.lock().await;
    let Some(storage) = &store.storage else {
        return storage_failure(super::lyrics_storage::Error::NotConfigured);
    };
    let draft = match storage.draft(&id).await {
        Ok(Some(item)) => item,
        Ok(None) => return deny(StatusCode::NOT_FOUND, "draft not found"),
        Err(error) => return storage_failure(error),
    };
    if let Err(message) = parse(&draft.filename, &draft.text) {
        return deny(StatusCode::BAD_REQUEST, message);
    }
    if let Err(error) = storage.save(&id, &draft.filename, &draft.text).await {
        return storage_failure(error);
    }
    if let Err(error) = storage.delete_draft(&id).await {
        eprintln!("published lyrics but draft cleanup failed: {error}");
        return deny(
            StatusCode::BAD_GATEWAY,
            "Lyrics published, but draft cleanup failed. Retry Publish to finish.",
        );
    }
    StatusCode::NO_CONTENT.into_response()
}
async fn remove(
    State(store): State<Arc<Store>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if store.authorized(&headers, true).is_none() {
        return unauthenticated();
    }
    if !valid_id(&id) {
        return deny(StatusCode::BAD_REQUEST, "invalid track id");
    }
    let _guard = store.writes.lock().await;
    let Some(storage) = &store.storage else {
        return storage_failure(super::lyrics_storage::Error::NotConfigured);
    };
    if let Err(error) = storage.delete_draft(&id).await {
        return storage_failure(error);
    }
    match storage.delete(&id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => storage_failure(error),
    }
}
