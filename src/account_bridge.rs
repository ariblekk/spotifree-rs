//! Single account gateway. PocketBase stays private; clients keep the legacy REST paths.
use axum::{
    Router,
    body::{Body, Bytes},
    extract::{ConnectInfo, DefaultBodyLimit, OriginalUri, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct Store {
    base: String,
    http: reqwest::Client,
    credentials: Option<(String, String)>,
    token: Arc<Mutex<Option<String>>>,
    trusted_proxies: Vec<std::net::IpAddr>,
}

pub fn from_env() -> Result<Store, Box<dyn std::error::Error>> {
    let base = std::env::var("POCKETBASE_URL")
        .unwrap_or_default()
        .trim()
        .trim_end_matches('/')
        .to_string();
    if !base.is_empty() {
        let url = reqwest::Url::parse(&base)?;
        if !matches!(url.scheme(), "http" | "https")
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
        {
            return Err("invalid POCKETBASE_URL".into());
        }
        if url.scheme() != "https"
            && !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
        {
            return Err("remote POCKETBASE_URL must use HTTPS".into());
        }
    }
    let email = std::env::var("POCKETBASE_SUPERUSER_EMAIL").unwrap_or_default();
    let password = std::env::var("POCKETBASE_SUPERUSER_PASSWORD").unwrap_or_default();
    Ok(Store {
        base,
        http: reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()?,
        credentials: (!email.is_empty() && !password.is_empty()).then_some((email, password)),
        token: Arc::new(Mutex::new(None)),
        trusted_proxies: super::traffic::trusted_proxies(),
    })
}

pub fn router<S: Clone + Send + Sync + 'static>(store: Store) -> Router<S> {
    Router::new()
        .route("/v1/auth/{action}", any(forward))
        .route("/v1/me", any(forward))
        .route("/v1/me/{*rest}", any(forward))
        .layer(DefaultBodyLimit::max(2 * 1024 * 1024))
        .with_state(store)
}

pub fn known_path(path: &str) -> bool {
    matches!(
        path,
        "/v1/auth/register" | "/v1/auth/login" | "/v1/auth/logout" | "/v1/me"
    ) || path.starts_with("/v1/me/")
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, axum::Json(json!({"error":message}))).into_response()
}

impl Store {
    async fn superuser(&self) -> Result<String, (StatusCode, &'static str)> {
        let mut cached = self.token.lock().await;
        if let Some(token) = cached.as_ref() {
            return Ok(token.clone());
        }
        let Some((email, password)) = &self.credentials else {
            return Err((
                StatusCode::SERVICE_UNAVAILABLE,
                "account storage not configured",
            ));
        };
        let response = self
            .http
            .post(format!(
                "{}/api/collections/_superusers/auth-with-password",
                self.base
            ))
            .json(&json!({"identity":email,"password":password}))
            .send()
            .await
            .map_err(|_| (StatusCode::BAD_GATEWAY, "account service unavailable"))?;
        if !response.status().is_success() {
            return Err((
                StatusCode::BAD_GATEWAY,
                "account storage authentication failed",
            ));
        }
        let body: Value = response
            .json()
            .await
            .map_err(|_| (StatusCode::BAD_GATEWAY, "invalid account service response"))?;
        let token = body["token"]
            .as_str()
            .filter(|v| !v.is_empty())
            .ok_or((StatusCode::BAD_GATEWAY, "invalid account service response"))?
            .to_owned();
        *cached = Some(token.clone());
        Ok(token)
    }
}

async fn forward(
    State(store): State<Store>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    OriginalUri(uri): OriginalUri,
    method: Method,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !known_path(uri.path()) {
        return error(StatusCode::NOT_FOUND, "unknown account API path");
    }
    if store.base.is_empty() {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "account storage not configured",
        );
    }
    // Ignore all client-supplied bridge headers; derive identity from the trusted TCP peer.
    let ip = client_ip(&headers, peer.ip(), &store.trusted_proxies);
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("");
    if token.len() > 4096 {
        return error(StatusCode::UNAUTHORIZED, "invalid session");
    }
    let route = uri
        .path_and_query()
        .map(|v| v.as_str())
        .unwrap_or(uri.path());
    let url = format!("{}/api/blexsy{route}", store.base);
    for attempt in 0..2 {
        let admin = match store.superuser().await {
            Ok(token) => token,
            Err((status, message)) => return error(status, message),
        };
        let mut request = store
            .http
            .request(method.clone(), &url)
            .bearer_auth(&admin)
            .header("X-Account-Token", token)
            .header("X-Account-IP", &ip)
            .body(body.clone());
        if let Some(value) = headers.get(header::CONTENT_TYPE) {
            request = request.header(header::CONTENT_TYPE, value);
        }
        let upstream = match request.send().await {
            Ok(response) => response,
            Err(_) => return error(StatusCode::BAD_GATEWAY, "account service unavailable"),
        };
        // Missing gateway marker on 401 means gateway auth rejected the request.
        // A user 401 carries the marker and must never replay a mutation.
        if upstream.status() == StatusCode::UNAUTHORIZED
            && upstream.headers().get("X-Blexsy-Gateway").is_none()
            && attempt == 0
        {
            let mut cached = store.token.lock().await;
            if cached.as_ref() == Some(&admin) {
                *cached = None;
            }
            continue;
        }
        if upstream.headers().get("X-Blexsy-Gateway").is_none() {
            return error(
                StatusCode::BAD_GATEWAY,
                "install PocketBase account gateway hooks and migration, then restart PocketBase",
            );
        }
        let status = upstream.status();
        let content_type = upstream.headers().get(header::CONTENT_TYPE).cloned();
        let retry = upstream.headers().get(header::RETRY_AFTER).cloned();
        let bytes = match upstream.bytes().await {
            Ok(bytes) => bytes,
            Err(_) => return error(StatusCode::BAD_GATEWAY, "invalid account service response"),
        };
        let mut response = Response::new(Body::from(bytes));
        *response.status_mut() = status;
        if let Some(value) = content_type {
            response.headers_mut().insert(header::CONTENT_TYPE, value);
        }
        if let Some(value) = retry {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("private, no-store"),
        );
        return response;
    }
    error(
        StatusCode::BAD_GATEWAY,
        "account storage authentication failed",
    )
}

fn client_ip(headers: &HeaderMap, peer: std::net::IpAddr, trusted: &[std::net::IpAddr]) -> String {
    if !trusted.contains(&peer) {
        return peer.to_string();
    }
    let values: Vec<_> = headers.get_all("x-forwarded-for").iter().collect();
    if values.len() != 1 {
        return peer.to_string();
    }
    let Some(chain) = values[0].to_str().ok().and_then(|value| {
        value
            .split(',')
            .map(|ip| ip.trim().parse::<std::net::IpAddr>().ok())
            .collect::<Option<Vec<_>>>()
    }) else {
        return peer.to_string();
    };
    let mut current = peer;
    for address in chain.into_iter().rev() {
        if !trusted.contains(&current) {
            break;
        }
        current = address;
    }
    current.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn gateway_keeps_backend_secrets_and_account_headers_separate() {
        use tower::ServiceExt;
        let upstream = Router::new()
            .route(
                "/api/collections/_superusers/auth-with-password",
                axum::routing::post(|| async {
                    axum::Json(json!({"token":"private-superuser-token"}))
                }),
            )
            .route(
                "/api/blexsy/v1/me/avatar",
                axum::routing::put(|headers: HeaderMap, body: Bytes| async move {
                    assert_eq!(
                        headers[header::AUTHORIZATION],
                        "Bearer private-superuser-token"
                    );
                    assert_eq!(headers["x-account-token"], "client-session");
                    assert_eq!(headers["x-account-ip"], "127.0.0.1");
                    assert_eq!(body.as_ref(), b"raw-image");
                    (
                        [("X-Blexsy-Gateway", "1")],
                        axum::Json(json!({"name":"Updated"})),
                    )
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, upstream).await.unwrap();
        });
        let store = Store {
            base: format!("http://{address}"),
            http: reqwest::Client::new(),
            credentials: Some(("test@example.com".into(), "test-password".into())),
            token: Arc::new(Mutex::new(None)),
            trusted_proxies: vec![],
        };
        let app: Router = router(store);
        let app = app.layer(axum::Extension(ConnectInfo(
            "127.0.0.1:12345".parse::<SocketAddr>().unwrap(),
        )));
        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("PUT")
                    .uri("/v1/me/avatar")
                    .header(header::AUTHORIZATION, "Bearer client-session")
                    .header("X-Account-IP", "spoofed")
                    .header("X-Account-Token", "spoofed")
                    .body(Body::from("raw-image"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers()[header::CACHE_CONTROL],
            "private, no-store"
        );
        assert!(response.headers().get("x-blexsy-gateway").is_none());
        let body = axum::body::to_bytes(response.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&body).unwrap(),
            json!({"name":"Updated"})
        );
        task.abort();
    }

    #[test]
    fn forwarded_chain_stops_at_first_untrusted_peer() {
        let proxy = "127.0.0.1".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "1.1.1.1, 2.2.2.2".parse().unwrap());
        assert_eq!(client_ip(&headers, proxy, &[]), "127.0.0.1");
        assert_eq!(client_ip(&headers, proxy, &[proxy]), "2.2.2.2");
        headers.insert("x-forwarded-for", "bad, 2.2.2.2".parse().unwrap());
        assert_eq!(client_ip(&headers, proxy, &[proxy]), "127.0.0.1");
    }
}
