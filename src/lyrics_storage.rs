//! PocketBase file storage. Public lyrics reads; superuser writes only from backend.
use reqwest::{Client, Method, StatusCode, multipart};
use serde::Deserialize;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const MAX_FILE: usize = 256 * 1024;
const RECORDS: &str = "/api/collections/lyrics/records";
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "POCKETBASE_URL is not configured in the backend environment. Set it and restart the backend."
    )]
    NotConfigured,
    #[error(
        "PocketBase upload credentials are missing. Set POCKETBASE_SUPERUSER_EMAIL and POCKETBASE_SUPERUSER_PASSWORD in the backend environment, then restart."
    )]
    CredentialsMissing,
    #[error(
        "PocketBase superuser login failed. Check backend credentials and PocketBase authentication settings."
    )]
    Authentication,
    #[error(
        "PocketBase lyrics collection was not found. Import the lyrics collection from pocketbase/collections.json (or apply pb_migrations/1765700100_lyrics.js) to the configured server."
    )]
    CollectionMissing,
    #[error(
        "PocketBase lyrics_drafts collection was not found. Run python pocketbase/update_collections.py against the same POCKETBASE_URL as the backend."
    )]
    DraftCollectionMissing,
    #[error("PocketBase denied access. Check collection rules and superuser permissions.")]
    Permission,
    #[error(
        "PocketBase rejected the lyrics upload. Check the lyrics collection schema, file type and size limit (256 KiB)."
    )]
    UploadRejected,
    #[error("Lyrics changed or already exist for this track. Refresh the uploads list and retry.")]
    Conflict,
    #[error("PocketBase request timed out. Check server availability and retry.")]
    Timeout,
    #[error("Cannot connect to PocketBase. Check POCKETBASE_URL, network and TLS configuration.")]
    Connection,
    #[error(
        "PocketBase returned an unexpected response. Check server health and lyrics collection schema."
    )]
    InvalidResponse,
    #[error(
        "PocketBase lyrics file is missing or invalid. Re-upload the file through the dashboard."
    )]
    InvalidFile,
    #[error("PocketBase is temporarily unavailable or rate-limited. Retry later.")]
    Unavailable,
}
impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else if error.is_decode() {
            Self::InvalidResponse
        } else {
            Self::Connection
        }
    }
}
impl Error {
    pub fn details(&self) -> (StatusCode, &'static str) {
        match self {
            Self::NotConfigured => (StatusCode::SERVICE_UNAVAILABLE, "pocketbase_not_configured"),
            Self::CredentialsMissing => (
                StatusCode::SERVICE_UNAVAILABLE,
                "pocketbase_credentials_missing",
            ),
            Self::Authentication => (StatusCode::BAD_GATEWAY, "pocketbase_auth_failed"),
            Self::CollectionMissing => (StatusCode::BAD_GATEWAY, "pocketbase_collection_missing"),
            Self::DraftCollectionMissing => (
                StatusCode::BAD_GATEWAY,
                "pocketbase_draft_collection_missing",
            ),
            Self::Permission => (StatusCode::BAD_GATEWAY, "pocketbase_access_denied"),
            Self::UploadRejected => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "pocketbase_upload_rejected",
            ),
            Self::Conflict => (StatusCode::CONFLICT, "lyrics_conflict"),
            Self::Timeout => (StatusCode::GATEWAY_TIMEOUT, "pocketbase_timeout"),
            Self::Connection => (StatusCode::BAD_GATEWAY, "pocketbase_connection_failed"),
            Self::InvalidResponse => (StatusCode::BAD_GATEWAY, "pocketbase_invalid_response"),
            Self::InvalidFile => (StatusCode::BAD_GATEWAY, "pocketbase_file_invalid"),
            Self::Unavailable => (StatusCode::SERVICE_UNAVAILABLE, "pocketbase_unavailable"),
        }
    }
}
fn response_error(status: StatusCode) -> Error {
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Error::Permission,
        StatusCode::TOO_MANY_REQUESTS => Error::Unavailable,
        _ if status.is_server_error() => Error::Unavailable,
        _ => Error::InvalidResponse,
    }
}

pub struct Storage {
    base: String,
    http: Client,
    credentials: Option<(String, String)>,
    token: Mutex<Option<(String, Instant)>>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    items: Vec<Record>,
    total_pages: u32,
}
#[derive(Deserialize)]
pub struct Record {
    pub id: String,
    pub track_id: String,
    pub filename: String,
    pub file: String,
}
#[derive(serde::Serialize, Deserialize)]
pub struct Draft {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub track_id: String,
    pub filename: String,
    #[serde(default)]
    pub text: String,
}
#[derive(Deserialize)]
struct DraftPage {
    items: Vec<Draft>,
}
#[derive(Deserialize)]
struct Auth {
    token: String,
}

impl Storage {
    pub fn from_env() -> Result<Option<Self>, Box<dyn std::error::Error>> {
        let base = std::env::var("POCKETBASE_URL").unwrap_or_default();
        if base.trim().is_empty() {
            return Ok(None);
        }
        let email = std::env::var("POCKETBASE_SUPERUSER_EMAIL").unwrap_or_default();
        let password = std::env::var("POCKETBASE_SUPERUSER_PASSWORD").unwrap_or_default();
        if email.is_empty() != password.is_empty() {
            return Err("set both POCKETBASE_SUPERUSER_EMAIL and POCKETBASE_SUPERUSER_PASSWORD, or leave both blank".into());
        }
        Ok(Some(Self::new(
            base.trim(),
            (!email.is_empty()).then_some((email, password)),
        )?))
    }
    pub fn new(
        base: &str,
        credentials: Option<(String, String)>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let url = reqwest::Url::parse(base)?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err(
                "POCKETBASE_URL must be HTTP(S), without credentials, query or fragment".into(),
            );
        }
        Ok(Self {
            base: base.trim_end_matches('/').into(),
            credentials,
            http: Client::builder()
                .timeout(Duration::from_secs(15))
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            token: Mutex::new(None),
        })
    }
    async fn auth(&self) -> Result<String, Error> {
        let mut cached = self.token.lock().await;
        if let Some((token, _)) = cached
            .as_ref()
            .filter(|(_, expires)| *expires > Instant::now())
        {
            return Ok(token.clone());
        }
        let (email, password) = self.credentials.as_ref().ok_or(Error::CredentialsMissing)?;
        let response = self
            .http
            .post(format!(
                "{}/api/collections/_superusers/auth-with-password",
                self.base
            ))
            .json(&serde_json::json!({"identity": email, "password": password}))
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(
                if matches!(
                    response.status(),
                    StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN
                ) {
                    Error::Authentication
                } else {
                    response_error(response.status())
                },
            );
        }
        let auth: Auth = response.json().await?;
        if auth.token.is_empty() {
            return Err(Error::InvalidResponse);
        }
        *cached = Some((
            auth.token.clone(),
            Instant::now() + Duration::from_secs(600),
        ));
        Ok(auth.token)
    }
    async fn page(&self, page: u32, limit: u32, filter: Option<&str>) -> Result<Page, Error> {
        let mut request = self.http.get(format!("{}{RECORDS}", self.base)).query(&[
            ("page", page.to_string()),
            ("perPage", limit.to_string()),
            ("sort", "track_id".into()),
        ]);
        if let Some(filter) = filter {
            request = request.query(&[("filter", filter)]);
        }
        let response = request.send().await?;
        // A missing collection/auth error is not a lyrics miss.
        if !response.status().is_success() {
            return Err(if response.status() == StatusCode::NOT_FOUND {
                Error::CollectionMissing
            } else {
                response_error(response.status())
            });
        }
        Ok(response.json().await?)
    }
    pub async fn find(&self, id: &str) -> Result<Option<Record>, Error> {
        if !super::valid_id(id) {
            return Err(Error::InvalidResponse);
        }
        let filter = format!("track_id = '{id}'");
        let page = self.page(1, 1, Some(&filter)).await?;
        let record = page.items.into_iter().next();
        if record
            .as_ref()
            .is_some_and(|record| record.track_id != id || !super::valid_id(&record.id))
        {
            return Err(Error::InvalidResponse);
        }
        Ok(record)
    }
    pub async fn list(&self) -> Result<Vec<Record>, Error> {
        let mut items = Vec::new();
        for page in 1..=2 {
            let result = self.page(page, 500, None).await?;
            items.extend(result.items);
            if page >= result.total_pages {
                break;
            }
        }
        Ok(items) // ponytail: first 1000 uploads; add dashboard pagination beyond this ceiling.
    }
    pub async fn text(&self, record: &Record) -> Result<String, Error> {
        if !super::valid_id(&record.id)
            || record.file.is_empty()
            || record.file.len() > 255
            || !record
                .file
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_-.".contains(&c))
            || record.file == "."
            || record.file == ".."
        {
            return Err(Error::InvalidFile);
        }
        let mut response = self
            .http
            .get(format!(
                "{}/api/files/lyrics/{}/{}",
                self.base, record.id, record.file
            ))
            .header("Cache-Control", "no-cache")
            .send()
            .await?;
        if !response.status().is_success() {
            return Err(if response.status() == StatusCode::NOT_FOUND {
                Error::InvalidFile
            } else {
                response_error(response.status())
            });
        }
        if response
            .content_length()
            .is_some_and(|n| n > MAX_FILE as u64)
        {
            return Err(Error::InvalidFile);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            if bytes.len() + chunk.len() > MAX_FILE {
                return Err(Error::InvalidFile);
            }
            bytes.extend_from_slice(&chunk);
        }
        String::from_utf8(bytes).map_err(|_| Error::InvalidFile)
    }
    pub async fn save(&self, id: &str, filename: &str, text: &str) -> Result<(), Error> {
        if !super::valid_id(id) {
            return Err(Error::InvalidResponse);
        }
        if self.credentials.is_none() {
            return Err(Error::CredentialsMissing);
        }
        let existing = self.find(id).await?;
        let (method, url) = match existing {
            Some(record) => (
                Method::PATCH,
                format!("{}{RECORDS}/{}", self.base, record.id),
            ),
            None => (Method::POST, format!("{}{RECORDS}", self.base)),
        };
        for retry in 0..2 {
            let form = multipart::Form::new()
                .text("track_id", id.to_string())
                .text("filename", filename.to_string())
                .part(
                    "file",
                    multipart::Part::bytes(text.as_bytes().to_vec())
                        .file_name(filename.to_string())
                        .mime_str("text/plain")?,
                );
            let response = self
                .http
                .request(method.clone(), &url)
                .bearer_auth(self.auth().await?)
                .multipart(form)
                .send()
                .await?;
            if response.status() == StatusCode::UNAUTHORIZED && retry == 0 {
                *self.token.lock().await = None;
                continue;
            }
            if !response.status().is_success() {
                return Err(match response.status() {
                    StatusCode::BAD_REQUEST
                    | StatusCode::PAYLOAD_TOO_LARGE
                    | StatusCode::UNSUPPORTED_MEDIA_TYPE
                    | StatusCode::UNPROCESSABLE_ENTITY => Error::UploadRejected,
                    StatusCode::UNAUTHORIZED => Error::Authentication,
                    StatusCode::NOT_FOUND | StatusCode::CONFLICT => Error::Conflict,
                    status => response_error(status),
                });
            }
            return Ok(());
        }
        Err(Error::Authentication)
    }
    async fn draft_request(
        &self,
        method: Method,
        path: &str,
        body: Option<&Draft>,
    ) -> Result<reqwest::Response, Error> {
        for retry in 0..2 {
            let mut request = self
                .http
                .request(
                    method.clone(),
                    format!("{}/api/collections/lyrics_drafts/records{path}", self.base),
                )
                .bearer_auth(self.auth().await?);
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = request.send().await?;
            if response.status() == StatusCode::UNAUTHORIZED && retry == 0 {
                *self.token.lock().await = None;
                continue;
            }
            if !response.status().is_success() {
                return Err(if response.status() == StatusCode::NOT_FOUND {
                    Error::DraftCollectionMissing
                } else {
                    response_error(response.status())
                });
            }
            return Ok(response);
        }
        Err(Error::Authentication)
    }
    pub async fn drafts(&self) -> Result<Vec<Draft>, Error> {
        Ok(self
            .draft_request(
                Method::GET,
                "?perPage=1000&fields=id,track_id,filename",
                None,
            )
            .await?
            .json::<DraftPage>()
            .await?
            .items)
    }
    pub async fn draft(&self, id: &str) -> Result<Option<Draft>, Error> {
        if !super::valid_id(id) {
            return Err(Error::InvalidResponse);
        }
        let path = format!("?filter=track_id%3D%27{id}%27&perPage=1");
        let item = self
            .draft_request(Method::GET, &path, None)
            .await?
            .json::<DraftPage>()
            .await?
            .items
            .into_iter()
            .next();
        if item
            .as_ref()
            .is_some_and(|item| item.track_id != id || !super::valid_id(&item.id))
        {
            return Err(Error::InvalidResponse);
        }
        Ok(item)
    }
    pub async fn save_draft(&self, id: &str, filename: &str, text: &str) -> Result<(), Error> {
        let existing = self.draft(id).await?;
        let (method, path) = existing.map_or((Method::POST, String::new()), |item| {
            (Method::PATCH, format!("/{}", item.id))
        });
        self.draft_request(
            method,
            &path,
            Some(&Draft {
                id: String::new(),
                track_id: id.into(),
                filename: filename.into(),
                text: text.into(),
            }),
        )
        .await?;
        Ok(())
    }
    pub async fn delete_draft(&self, id: &str) -> Result<(), Error> {
        if let Some(item) = self.draft(id).await? {
            self.draft_request(Method::DELETE, &format!("/{}", item.id), None)
                .await?;
        }
        Ok(())
    }
    pub async fn delete(&self, id: &str) -> Result<(), Error> {
        if self.credentials.is_none() {
            return Err(Error::CredentialsMissing);
        }
        let Some(record) = self.find(id).await? else {
            return Ok(());
        };
        for retry in 0..2 {
            let response = self
                .http
                .delete(format!("{}{RECORDS}/{}", self.base, record.id))
                .bearer_auth(self.auth().await?)
                .send()
                .await?;
            if response.status() == StatusCode::UNAUTHORIZED && retry == 0 {
                *self.token.lock().await = None;
                continue;
            }
            if response.status().is_success() || response.status() == StatusCode::NOT_FOUND {
                return Ok(());
            }
            return Err(if response.status() == StatusCode::UNAUTHORIZED {
                Error::Authentication
            } else {
                response_error(response.status())
            });
        }
        Err(Error::Authentication)
    }
}
