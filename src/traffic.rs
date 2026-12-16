use super::{App, deny};
use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

// Outside /v1/ so refreshing the footer never counts as API traffic.
const QUERY: &str = "query Traffic($zone: string, $filter: filter) { viewer { zones(filter: {zoneTag: $zone}) { hours: httpRequestsAdaptiveGroups(limit: 24, filter: $filter) { count dimensions { datetimeHour } } } } }";

pub(super) async fn requests(State(app): State<Arc<App>>) -> Response {
    let body = app
        .cache
        .get_or_fetch("footer:requests".into(), Duration::from_secs(300), async {
            // Cache failures too: a busy footer must not repeatedly hit a denied or rate-limited zone.
            Some(fetch().await.unwrap_or_default())
        })
        .await;
    match body.filter(|b| !b.is_empty()) {
        Some(b) => ([(header::CONTENT_TYPE, "application/json")], b).into_response(),
        None => deny(
            StatusCode::SERVICE_UNAVAILABLE,
            "Request analytics unavailable",
        ),
    }
}

fn setting(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

/// Trusted proxy IPs for account rate-limit identity.
pub(super) fn trusted_proxies() -> Vec<std::net::IpAddr> {
    std::env::var("TRUSTED_PROXY_IPS")
        .or_else(|_| std::env::var("TRUSTED_PROXIES"))
        .ok()
        .map(|value| {
            value
                .split(',')
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .filter_map(|v| v.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn client_ip(
    headers: &HeaderMap,
    peer: std::net::IpAddr,
    trusted: &[std::net::IpAddr],
) -> String {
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

async fn fetch() -> Option<Bytes> {
    let token = setting("CLOUDFLARE_API_TOKEN")?;
    let zone = setting("CLOUDFLARE_ZONE_ID")?;
    let host = setting("CLOUDFLARE_ANALYTICS_HOST").unwrap_or_else(|| "blexsy.blek.my.id".into());
    // Whole UTC hours: exactly 24 comparable buckets, with no partial last bar.
    let now = OffsetDateTime::now_utc().unix_timestamp();
    let end = OffsetDateTime::from_unix_timestamp(now - now.rem_euclid(3600)).ok()?;
    let start = end - time::Duration::hours(24);
    let response = reqwest::Client::new().post("https://api.cloudflare.com/client/v4/graphql")
        .timeout(Duration::from_secs(6)).bearer_auth(token).json(&json!({
            "query": QUERY, "variables": { "zone": zone, "filter": {
                "datetime_geq": start.format(&Rfc3339).ok()?, "datetime_lt": end.format(&Rfc3339).ok()?,
                "clientRequestHTTPHost": host, "clientRequestPath_like": "/v1/%", "requestSource": "eyeball"
            }}
        })).send().await.ok()?.error_for_status().ok()?;
    let payload: Value = response.json().await.ok()?;
    let hourly = buckets(&payload, start.unix_timestamp())?;
    Some(
        json!({"hourly": hourly, "total": hourly.iter().sum::<u64>()})
            .to_string()
            .into(),
    )
}

fn buckets(payload: &Value, start: i64) -> Option<[u64; 24]> {
    if !payload["errors"].is_null() && !payload["errors"].as_array()?.is_empty() {
        return None;
    }
    let mut hourly = [0; 24];
    for row in payload.pointer("/data/viewer/zones/0/hours")?.as_array()? {
        let hour =
            OffsetDateTime::parse(row["dimensions"]["datetimeHour"].as_str()?, &Rfc3339).ok()?;
        let index = usize::try_from((hour.unix_timestamp() - start).div_euclid(3600)).ok()?;
        *hourly.get_mut(index)? = row["count"].as_u64()?;
    }
    Some(hourly)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn missing_hours_are_zero_but_missing_zone_is_not_zero_traffic() {
        let mut payload = json!({"data":{"viewer":{"zones":[{"hours":[{"count":42,"dimensions":{"datetimeHour":"1970-01-01T23:00:00Z"}}]}]}}});
        let hours = buckets(&payload, 0).unwrap();
        assert_eq!((hours[23], hours.iter().sum::<u64>()), (42, 42));
        payload["errors"] = json!([{"message":"forbidden"}]);
        assert!(buckets(&payload, 0).is_none());
        assert!(buckets(&json!({"data":{"viewer":{"zones":[]}}}), 0).is_none());
    }
}
