use axum::{
    body::Body,
    extract::State,
    http::{header, StatusCode},
    response::{Html, Response},
    routing::{get, post},
    Json, Router,
};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashSet, time::{Duration, Instant}};

#[derive(Deserialize)]
struct ChatRequest {
    base_url: String,
    model: String,
    messages: Vec<Message>,
}

#[derive(Deserialize, Serialize)]
struct Message {
    role: String,
    content: String,
}

#[derive(Deserialize)]
struct ConnectionRequest {
    base_url: String,
}

#[derive(Serialize)]
struct DiscoveredServer {
    name: String,
    base_url: String,
    models: Vec<String>,
}

async fn discover(
    State(client): State<reqwest::Client>,
) -> Result<Json<Vec<DiscoveredServer>>, (StatusCode, String)> {
    let candidates = tokio::task::spawn_blocking(|| -> Result<Vec<(String, String)>, String> {
        let daemon = ServiceDaemon::new().map_err(|error| error.to_string())?;
        let receiver = daemon.browse("_pichat._tcp.local.").map_err(|error| error.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut candidates = HashSet::new();
        while let Some(remaining) = deadline.checked_duration_since(Instant::now()) {
            match receiver.recv_timeout(remaining) {
                Ok(ServiceEvent::ServiceResolved(info)) => {
                    for address in info.addresses.iter().filter(|address| address.is_ipv4()) {
                        candidates.insert((info.fullname.clone(), format!("http://{address}:{}/v1", info.port)));
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let _ = daemon.stop_browse("_pichat._tcp.local.");
        let _ = daemon.shutdown();
        Ok(candidates.into_iter().take(32).collect())
    }).await.map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, format!("Discovery failed: {error}")))?;

    let mut checks = tokio::task::JoinSet::new();
    for (name, base_url) in candidates {
        let client = client.clone();
        checks.spawn(async move {
            let response = client.get(format!("{base_url}/models"))
                .timeout(Duration::from_secs(3)).send().await.ok()?.error_for_status().ok()?;
            let data: Value = response.json().await.ok()?;
            let models = data.get("data")?.as_array()?.iter()
                .filter_map(|model| model.get("id")?.as_str().map(str::to_owned)).collect();
            Some(DiscoveredServer { name: name.trim_end_matches("._pichat._tcp.local.").to_owned(), base_url, models })
        });
    }
    let mut servers = Vec::new();
    while let Some(Ok(result)) = checks.join_next().await {
        if let Some(server) = result { servers.push(server); }
    }
    servers.sort_by(|first, second| first.name.cmp(&second.name).then(first.base_url.cmp(&second.base_url)));
    Ok(Json(servers))
}

fn api_url(base_url: &str, path: &str) -> Result<reqwest::Url, (StatusCode, String)> {
    let base_url = base_url.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(&format!("{base_url}/{path}"))
        .map_err(|_| (StatusCode::BAD_REQUEST, "Invalid API base URL".into()))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err((StatusCode::BAD_REQUEST, "API URL must use HTTP or HTTPS".into()));
    }
    Ok(url)
}

async fn models(
    State(client): State<reqwest::Client>,
    Json(request): Json<ConnectionRequest>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let response = client.get(api_url(&request.base_url, "models")?)
        .send().await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("Could not reach the model server: {error}")))?;
    let status = response.status();
    let body = response.text().await.map_err(|error| {
        (StatusCode::BAD_GATEWAY, format!("Could not read the model response: {error}"))
    })?;
    if !status.is_success() {
        return Err((StatusCode::BAD_GATEWAY, format!("Model server returned {status}: {body}")));
    }
    let data = serde_json::from_str(&body)
        .map_err(|_| (StatusCode::BAD_GATEWAY, "Model server returned invalid JSON".into()))?;
    Ok(Json(data))
}

async fn chat(
    State(client): State<reqwest::Client>,
    Json(request): Json<ChatRequest>,
) -> Result<Response, (StatusCode, String)> {
    let url = api_url(&request.base_url, "chat/completions")?;
    if request.model.trim().is_empty() || request.messages.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "A model and at least one message are required".into()));
    }

    let response = client
        .post(url)
        .json(&json!({ "model": request.model, "messages": request.messages, "stream": true }))
        .send()
        .await
        .map_err(|error| (StatusCode::BAD_GATEWAY, format!("Could not reach the model server: {error}")))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err((StatusCode::BAD_GATEWAY, format!("Model server returned {status}: {body}")));
    }
    let is_event_stream = response.headers().get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.split(';').next().is_some_and(|value| value.trim().eq_ignore_ascii_case("text/event-stream")));
    if !is_event_stream {
        return Err((StatusCode::BAD_GATEWAY, "Model server did not return an event stream".into()));
    }
    let stream = futures_util::stream::try_unfold(response, |mut response| async move {
        response.chunk().await.map(|chunk| chunk.map(|bytes| (bytes, response)))
    });
    let mut result = Response::new(Body::from_stream(stream));
    result.headers_mut().insert(header::CONTENT_TYPE, "text/event-stream".parse().unwrap());
    result.headers_mut().insert(header::CACHE_CONTROL, "no-cache".parse().unwrap());
    Ok(result)
}

#[tokio::main]
async fn main() {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(300))
        .build()
        .expect("failed to create HTTP client");
    let app = Router::new()
        .route("/", get(|| async { Html(include_str!("../static/index.html")) }))
        .route("/api/chat", post(chat))
        .route("/api/models", post(models))
        .route("/api/discover", get(discover))
        .with_state(client);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000")
        .await
        .expect("could not listen on 127.0.0.1:3000");
    println!("Pi Chat is running at http://127.0.0.1:3000");
    axum::serve(listener, app).await.expect("server failed");
}