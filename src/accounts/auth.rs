use super::*;
use std::{collections::HashMap, net::IpAddr};

const WINDOW: Duration = Duration::from_secs(60);
pub(super) const LIMITED: &str = "too many authentication attempts; retry in one minute";

#[derive(Default)]
pub(super) struct Attempts(HashMap<String, (Instant, u32)>);

impl Attempts {
    pub(super) fn check(&mut self, key: String, limit: u32, time: Instant) -> Result<(), ApiError> {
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
            // ponytail: bounded process-local limiter; use an edge limiter for distributed abuse or multiple replicas.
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

pub(super) fn trusted_proxies() -> Vec<IpAddr> {
    std::env::var("TRUSTED_PROXY_IPS")
        .unwrap_or_default()
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect()
}

pub(super) fn client_ip(peer: IpAddr, headers: &HeaderMap, trusted: &[IpAddr]) -> IpAddr {
    if !trusted.contains(&peer) {
        return peer;
    }
    let mut forwarded = headers.get_all("x-forwarded-for").iter();
    let Some(header) = forwarded.next() else {
        return peer;
    };
    if forwarded.next().is_some() {
        return peer;
    }
    let Some(value) = header.to_str().ok().filter(|s| s.len() <= 1024) else {
        return peer;
    };
    let Ok(chain) = value
        .split(',')
        .map(|s| s.trim().parse::<IpAddr>())
        .collect::<Result<Vec<_>, _>>()
    else {
        return peer;
    };
    let mut ip = peer;
    for hop in chain.into_iter().rev() {
        if !trusted.contains(&ip) {
            break;
        }
        ip = hop;
    }
    ip
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_are_isolated_expire_and_stay_bounded() {
        let time = Instant::now();
        let mut attempts = Attempts::default();
        for _ in 0..10 {
            attempts.check("alice".into(), 10, time).unwrap();
        }
        let error = attempts.check("alice".into(), 10, time).unwrap_err();
        assert_eq!(error.0, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(error.into_response().headers()[header::RETRY_AFTER], "60");
        attempts.check("bob".into(), 10, time + WINDOW).unwrap();
        attempts.check("alice".into(), 10, time + WINDOW).unwrap();
        for n in 0..4094 {
            attempts
                .check(format!("key-{n}"), 30, time + WINDOW)
                .unwrap();
        }
        assert_eq!(
            attempts
                .check("overflow".into(), 30, time + WINDOW)
                .unwrap_err()
                .0,
            StatusCode::SERVICE_UNAVAILABLE
        );
        attempts
            .check("fresh".into(), 30, time + WINDOW * 2)
            .unwrap();
        assert!(attempts.0.len() < 4096);
    }

    #[tokio::test]
    async fn http_limits_normalized_accounts_and_ips_without_global_lockout() {
        let mut store = Store::open(":memory:").unwrap();
        store.trusted_proxies = vec!["127.0.0.1".parse().unwrap()];
        {
            let mut db = store.db.lock().unwrap();
            dispatch(
                &mut db,
                "POST",
                "/v1/auth/register",
                None,
                json!({"username":"alice","password":"long-test-password","device_name":"PC"}),
                Page::default(),
            )
            .unwrap();
        }
        let app: Router = router(Arc::new(store));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/v1/auth/login", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            axum::serve(
                listener,
                app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
            )
            .await
            .unwrap();
        });
        let client = reqwest::Client::new();
        let mut errors = Vec::new();
        for name in ["alice", "unknown"] {
            let response = client
                .post(&url)
                .header("x-forwarded-for", "192.0.2.1")
                .json(&json!({"username":name,"password":"wrong-test-password","device_name":"PC"}))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            errors.push(response.text().await.unwrap());
        }
        assert_eq!(errors[0], errors[1]);
        for _ in 0..9 {
            let response = client
                .post(&url)
                .header("x-forwarded-for", "192.0.2.1")
                .json(&json!({"username":"ALICE","password":"short","device_name":"PC"}))
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        }
        let blocked = client
            .post(&url)
            .header("x-forwarded-for", "192.0.2.2")
            .json(&json!({"username":"Alice","password":"long-test-password","device_name":"PC"}))
            .send()
            .await
            .unwrap();
        assert_eq!(blocked.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(blocked.headers()[header::RETRY_AFTER], "60");
        for n in 0..30 {
            assert_eq!(client.post(&url).header("x-forwarded-for", "192.0.2.3")
                .json(&json!({"username":format!("user{n}"),"password":"short","device_name":"PC"}))
                .send().await.unwrap().status(), StatusCode::BAD_REQUEST);
        }
        assert_eq!(
            client
                .post(&url)
                .header("x-forwarded-for", "192.0.2.3")
                .json(&json!({"username":"fresh","password":"short","device_name":"PC"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            client
                .post(&url)
                .header("x-forwarded-for", "192.0.2.4")
                .json(&json!({"username":"fresh","password":"short","device_name":"PC"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
        task.abort();
    }

    #[test]
    fn forwarded_ip_requires_a_trusted_peer_and_chain() {
        let peer = "127.0.0.1".parse().unwrap();
        let client: IpAddr = "192.0.2.1".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-forwarded-for",
            "198.51.100.1, 192.0.2.1".parse().unwrap(),
        );
        assert_eq!(client_ip(peer, &headers, &[]), peer);
        assert_eq!(client_ip(peer, &headers, &[peer]), client);
        headers.insert("x-forwarded-for", "not-an-ip".parse().unwrap());
        assert_eq!(client_ip(peer, &headers, &[peer]), peer);
        headers.insert("x-forwarded-for", "192.0.2.1".parse().unwrap());
        headers.append("x-forwarded-for", "198.51.100.1".parse().unwrap());
        assert_eq!(client_ip(peer, &headers, &[peer]), peer);
    }
}
