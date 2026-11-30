use super::*;
use axum::response::sse::{Event, KeepAlive, Sse};

async fn snapshot(store: Arc<Store>, token: String) -> ApiResult {
    let permit = store
        .jobs
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError(StatusCode::TOO_MANY_REQUESTS, "storage busy; retry later"))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let mut db = store
            .db
            .lock()
            .map_err(|_| ApiError(StatusCode::SERVICE_UNAVAILABLE, "storage unavailable"))?;
        let (user, _) = authenticate(&db, &token)?;
        let state = dispatch(
            &mut db,
            "GET",
            "/v1/me/player",
            Some(&token),
            json!({}),
            Page::default(),
        )?;
        Ok(json!({"user_id":user,"player":state}))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage task failed"))?
}

pub(super) async fn events(
    State(store): State<Arc<Store>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.strip_prefix("Bearer "))
        .filter(|s| s.len() <= 128)
        .ok_or_else(unauthorized)?
        .to_string();
    let permit = store
        .streams
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError(StatusCode::TOO_MANY_REQUESTS, "too many event streams"))?;
    let mut receiver = store.events.subscribe();
    let initial = snapshot(store.clone(), token.clone()).await?;
    let user = initial["user_id"].as_str().unwrap().to_string();
    let stream = async_stream::stream! {
        let _permit=permit;
        yield Ok::<Event,std::convert::Infallible>(Event::default().event("sync").data(initial.to_string()));
        loop {
            let event=match tokio::time::timeout(Duration::from_secs(15),receiver.recv()).await {
                Ok(Ok(changed)) if changed!=user=>continue,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Closed))=>break,
                Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_)))=>"sync",
                Err(_)=>"heartbeat",
                _=>"change",
            };
            match snapshot(store.clone(),token.clone()).await {
                Ok(data)=>yield Ok(Event::default().event(event).data(data.to_string())),
                Err(error) if error.0==StatusCode::UNAUTHORIZED=>{
                    yield Ok(Event::default().event("revoked").data("{}"));break;
                }
                Err(_)=>{yield Ok(Event::default().event("retry").data("{}"));break;}
            }
        }
    };
    let mut response = Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
        .into_response();
    response.headers_mut().insert(
        "x-accel-buffering",
        axum::http::HeaderValue::from_static("no"),
    );
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        axum::http::HeaderValue::from_static("private, no-store"),
    );
    Ok(response)
}
