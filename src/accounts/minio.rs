use super::*;
use hmac::{Hmac, KeyInit, Mac};

type HmacSha256 = Hmac<Sha256>;

pub(super) const MAX_AVATAR_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone)]
pub(super) struct Minio {
    endpoint: String,
    host: String,
    path_prefix: String,
    bucket: String,
    region: String,
    access_key: String,
    secret_key: String,
    public_url: String,
    http: reqwest::Client,
}

impl Minio {
    pub(super) fn from_env() -> Option<Self> {
        let env = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        let (endpoint, bucket, access_key, secret_key) = (
            env("MINIO_ENDPOINT")?,
            env("MINIO_BUCKET")?,
            env("MINIO_ACCESS_KEY")?,
            env("MINIO_SECRET_KEY")?,
        );
        let region = env("MINIO_REGION").unwrap_or_else(|| "us-east-1".into());
        let public_url = env("MINIO_PUBLIC_URL");
        match Self::new(
            &endpoint,
            &bucket,
            &access_key,
            &secret_key,
            &region,
            public_url.as_deref(),
        ) {
            Ok(client) => Some(client),
            Err(err) => {
                eprintln!("minio disabled: {err}");
                None
            }
        }
    }

    pub(super) fn new(
        endpoint: &str,
        bucket: &str,
        access_key: &str,
        secret_key: &str,
        region: &str,
        public_url: Option<&str>,
    ) -> Result<Self, &'static str> {
        if !(3..=63).contains(&bucket.len())
            || !bucket
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        {
            return Err("MINIO_BUCKET must be 3-63 lowercase letters, digits, dots, or hyphens");
        }
        let parsed =
            reqwest::Url::parse(endpoint).map_err(|_| "MINIO_ENDPOINT must be a valid URL")?;
        if !matches!(parsed.scheme(), "http" | "https")
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(
                "MINIO_ENDPOINT must use http or https without credentials, query, or fragment",
            );
        }
        let host = match parsed.port() {
            Some(port) => format!("{}:{port}", parsed.host_str().unwrap_or_default()),
            None => parsed.host_str().unwrap_or_default().to_string(),
        };
        let endpoint = endpoint.trim_end_matches('/').to_string();
        let path_prefix = parsed.path().trim_end_matches('/').to_string();
        let public_url = match public_url {
            Some(url) => {
                let p =
                    reqwest::Url::parse(url).map_err(|_| "MINIO_PUBLIC_URL must be a valid URL")?;
                if !matches!(p.scheme(), "http" | "https") || p.host_str().is_none() {
                    return Err("MINIO_PUBLIC_URL must use http or https");
                }
                url.trim_end_matches('/').to_string()
            }
            None => format!("{endpoint}/{bucket}"),
        };
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(15))
            .build()
            .map_err(|_| "failed to build HTTP client")?;
        Ok(Self {
            endpoint,
            host,
            path_prefix,
            bucket: bucket.to_string(),
            region: region.to_string(),
            access_key: access_key.to_string(),
            secret_key: secret_key.to_string(),
            public_url,
            http,
        })
    }

    fn sign(&self, method: &str, key: &str, payload: &[u8], secs: u64) -> (String, String, String) {
        let (date, amz_date) = utc_timestamp(secs);
        let payload_hash = hex(&Sha256::digest(payload));
        let canonical_uri = format!("{}/{}/{key}", self.path_prefix, self.bucket);
        let canonical_headers = format!(
            "host:{}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n",
            self.host
        );
        let signed_headers = "host;x-amz-content-sha256;x-amz-date";
        let canonical_request = format!(
            "{method}\n{canonical_uri}\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}"
        );
        let scope = format!("{date}/{}/s3/aws4_request", self.region);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            hex(&Sha256::digest(canonical_request.as_bytes()))
        );
        let k_date = hmac_sha256(
            format!("AWS4{}", self.secret_key).as_bytes(),
            date.as_bytes(),
        );
        let k_region = hmac_sha256(&k_date, self.region.as_bytes());
        let k_service = hmac_sha256(&k_region, b"s3");
        let k_signing = hmac_sha256(&k_service, b"aws4_request");
        let signature = hex(&hmac_sha256(&k_signing, string_to_sign.as_bytes()));
        let auth = format!(
            "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
            self.access_key
        );
        (amz_date, payload_hash, auth)
    }

    pub(super) async fn put(
        &self,
        key: &str,
        body: Bytes,
        content_type: &str,
    ) -> Result<String, ApiError> {
        let (amz_date, payload_hash, auth) = self.sign("PUT", key, &body, now() as u64);
        let url = format!("{}/{}/{key}", self.endpoint, self.bucket);
        let resp = self
            .http
            .put(url)
            .header("x-amz-date", amz_date)
            .header("x-amz-content-sha256", payload_hash)
            .header(header::AUTHORIZATION, auth)
            .header(header::CONTENT_TYPE, content_type)
            .header(header::CACHE_CONTROL, "public, max-age=31536000, immutable")
            .body(body)
            .send()
            .await
            .map_err(|err| {
                eprintln!("minio upload error: {err}");
                ApiError(StatusCode::BAD_GATEWAY, "avatar storage upload failed")
            })?;
        if !resp.status().is_success() {
            let status = resp.status();
            let detail = resp.text().await.unwrap_or_default();
            eprintln!(
                "minio upload rejected: {status} {}",
                detail.chars().take(300).collect::<String>()
            );
            return Err(ApiError(
                StatusCode::BAD_GATEWAY,
                "avatar storage upload failed",
            ));
        }
        Ok(format!("{}/{key}", self.public_url))
    }

    pub(super) async fn delete(&self, key: &str) {
        let (amz_date, payload_hash, auth) = self.sign("DELETE", key, &[], now() as u64);
        let url = format!("{}/{}/{key}", self.endpoint, self.bucket);
        match self
            .http
            .delete(url)
            .header("x-amz-date", amz_date)
            .header("x-amz-content-sha256", payload_hash)
            .header(header::AUTHORIZATION, auth)
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() || resp.status() == StatusCode::NOT_FOUND => {}
            Ok(resp) => {
                let status = resp.status();
                let detail = resp.text().await.unwrap_or_default();
                eprintln!(
                    "minio delete returned {status} {}",
                    detail.chars().take(300).collect::<String>()
                );
            }
            Err(err) => eprintln!("minio delete error: {err}"),
        }
    }
}

pub(super) fn detect_image(bytes: &[u8]) -> Result<(&'static str, &'static str), ApiError> {
    if bytes.is_empty() || bytes.len() > MAX_AVATAR_BYTES {
        return Err(bad("avatar must be 1 byte to 2 MiB"));
    }
    if bytes.len() >= 8 && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok(("image/png", "png"))
    } else if bytes.len() >= 3 && bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Ok(("image/jpeg", "jpg"))
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Ok(("image/webp", "webp"))
    } else {
        Err(bad("avatar must be a PNG, JPEG, or WebP image"))
    }
}

pub(super) async fn upload_avatar(
    State(store): State<Arc<Store>>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<axum::Json<Value>, ApiError> {
    let token = bearer(&headers).ok_or_else(unauthorized)?;
    let (content_type, ext) = detect_image(&body)?;
    let minio = store.minio.clone().ok_or_else(|| {
        ApiError(
            StatusCode::SERVICE_UNAVAILABLE,
            "avatar storage not configured",
        )
    })?;
    let permit = store
        .jobs
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError(StatusCode::TOO_MANY_REQUESTS, "storage busy; retry later"))?;
    let store_auth = store.clone();
    let token_save = token.clone();
    let (user, permit) = tokio::task::spawn_blocking(move || {
        let db = store_auth
            .db
            .lock()
            .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "storage unavailable"))?;
        let (user, device) = authenticate(&db, &token)?;
        db.execute(
            "UPDATE sessions SET last_seen=? WHERE id=?",
            params![now(), device],
        )?;
        Ok::<_, ApiError>((user, permit))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage task failed"))??;

    let key = format!("avatars/{user}/{}.{ext}", random_id()?);
    let url = minio.put(&key, body, content_type).await?;

    // Keep the permit through network I/O so slow storage cannot create unbounded uploads.
    let store_save = store.clone();
    let user_save = user.clone();
    let key_save = key.clone();
    let saved = match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut db = store_save
            .db
            .lock()
            .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "storage unavailable"))?;
        let tx = db.transaction()?;
        let (authenticated_user, _) = authenticate(&tx, &token_save)?;
        if authenticated_user != user_save {
            return Err(unauthorized());
        }
        let old_key: Option<String> = tx
            .query_row(
                "SELECT avatar_key FROM users WHERE id=?",
                [&user_save],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(unauthorized)?;
        tx.execute(
            "UPDATE users SET avatar_url=?, avatar_key=? WHERE id=?",
            params![url, key_save, user_save],
        )?;
        let out = profile(&tx, &user_save)?;
        tx.commit()?;
        Ok::<(Value, Option<String>), ApiError>((out, old_key))
    })
    .await
    {
        Ok(res) => res,
        Err(_) => Err(ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "storage task failed",
        )),
    };

    let (out, old_key) = match saved {
        Ok(pair) => pair,
        Err(err) => {
            minio.delete(&key).await;
            return Err(err);
        }
    };
    if let Some(old) = old_key {
        minio.delete(&old).await;
    }
    let _ = store.events.send(user);
    Ok(axum::Json(out))
}

pub(super) async fn delete_avatar(
    State(store): State<Arc<Store>>,
    headers: HeaderMap,
) -> Result<axum::Json<Value>, ApiError> {
    let token = bearer(&headers).ok_or_else(unauthorized)?;
    let permit = store
        .jobs
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError(StatusCode::TOO_MANY_REQUESTS, "storage busy; retry later"))?;
    let store_db = store.clone();
    let (user, out, old_key) = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut db = store_db
            .db
            .lock()
            .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "storage unavailable"))?;
        let (user, device) = authenticate(&db, &token)?;
        let tx = db.transaction()?;
        tx.execute(
            "UPDATE sessions SET last_seen=? WHERE id=?",
            params![now(), device],
        )?;
        let old_key: Option<String> =
            tx.query_row("SELECT avatar_key FROM users WHERE id=?", [&user], |r| {
                r.get(0)
            })?;
        tx.execute(
            "UPDATE users SET avatar_url=NULL, avatar_key=NULL WHERE id=?",
            [&user],
        )?;
        let out = profile(&tx, &user)?;
        tx.commit()?;
        Ok::<(String, Value, Option<String>), ApiError>((user, out, old_key))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage task failed"))??;

    if let (Some(minio), Some(old)) = (&store.minio, old_key) {
        minio.delete(&old).await;
    }
    let _ = store.events.send(user);
    Ok(axum::Json(out))
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut mac = <HmacSha256 as KeyInit>::new_from_slice(key).expect("HMAC accepts any key size");
    mac.update(data);
    mac.finalize().into_bytes().into()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn utc_timestamp(secs: u64) -> (String, String) {
    let days = (secs / 86_400) as i64 + 719_468;
    let era = days.div_euclid(146_097);
    let doe = days.rem_euclid(146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    let rem = secs % 86_400;
    let date = format!("{y:04}{m:02}{d:02}");
    let amz = format!(
        "{date}T{:02}{:02}{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    );
    (date, amz)
}
