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
    #[serde(default)]
    web_search: bool,
}

#[derive(Deserialize)]
struct XaiChatRequest {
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

fn local_error_status(status: StatusCode) -> StatusCode {
    match status {
        StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::BAD_GATEWAY,
    }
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

    if request.web_search {
        let capabilities = client.get(api_url(&request.base_url, "capabilities")?)
            .send().await
            .map_err(|_| (StatusCode::BAD_REQUEST, "Could not verify web search support on the selected server".into()))?;
        if !capabilities.status().is_success()
            || capabilities.json::<Value>().await.ok().and_then(|value| value["web_search"].as_bool()) != Some(true)
        {
            return Err((StatusCode::BAD_REQUEST, "Web search requires a Pi Chat backend that supports it".into()));
        }
    }

    let mut body = json!({ "model": request.model, "messages": request.messages, "stream": true });
    if request.web_search {
        body["web_search"] = json!(true);
    }
    let response = client
        .post(url)
        .json(&body)
        .send()
        .await
        .map_err(|error| (StatusCode::SERVICE_UNAVAILABLE, format!("Could not reach the model server: {error}")))?;
    let status = response.status();
    if !status.is_success() {
        let body = response.text().await.unwrap_or_default();
        return Err((local_error_status(status), format!("Model server returned {status}: {body}")));
    }
    forward_stream(response)
}

fn xai_request(client: &reqwest::Client, request: &XaiChatRequest, api_key: &str) -> reqwest::RequestBuilder {
    client.post("https://api.x.ai/v1/chat/completions")
        .bearer_auth(api_key.trim())
        .json(&json!({ "model": request.model, "messages": request.messages, "stream": true }))
}

async fn xai_chat(Json(request): Json<XaiChatRequest>) -> Result<Response, (StatusCode, String)> {
    if request.model.trim().is_empty() || request.messages.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "An xAI model and at least one message are required".into()));
    }
    let api_key = std::env::var("XAI_API_KEY").ok().filter(|key| !key.trim().is_empty())
        .ok_or((StatusCode::SERVICE_UNAVAILABLE, "Set XAI_API_KEY in the app's .env file and restart the app".into()))?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(300))
        .build().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "Could not initialize xAI connection".into()))?;
    let response = xai_request(&client, &request, &api_key).send().await
        .map_err(|_| (StatusCode::BAD_GATEWAY, "Could not reach xAI".into()))?;
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err((StatusCode::BAD_GATEWAY, format!("xAI returned {status}: {body}")));
    }
    forward_stream(response)
}

fn forward_stream(response: reqwest::Response) -> Result<Response, (StatusCode, String)> {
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
    dotenvy::dotenv().ok();
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(300))
        .build()
        .expect("failed to create HTTP client");
    let app = Router::new()
        .route("/", get(|| async { Html(include_str!("../static/index.html")) }))
        .route("/vendor/marked.umd.js", get(|| async {
            ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../static/vendor/marked.umd.js"))
        }))
        .route("/vendor/purify.min.js", get(|| async {
            ([(header::CONTENT_TYPE, "text/javascript; charset=utf-8")], include_str!("../static/vendor/purify.min.js"))
        }))
        .route("/api/chat", post(chat))
        .route("/api/xai/chat", post(xai_chat))
        .route("/api/models", post(models))
        .route("/api/discover", get(discover))
        .with_state(client);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3000")
        .await
        .expect("could not listen on 127.0.0.1:3000");
    println!("Pi Chat is running at http://127.0.0.1:3000");
    axum::serve(listener, app).await.expect("server failed");
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn only_unavailable_servers_trigger_fallback() {
        assert_eq!(local_error_status(StatusCode::BAD_GATEWAY), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(local_error_status(StatusCode::SERVICE_UNAVAILABLE), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(local_error_status(StatusCode::GATEWAY_TIMEOUT), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(local_error_status(StatusCode::NOT_FOUND), StatusCode::BAD_GATEWAY);
        assert_eq!(local_error_status(StatusCode::UNAUTHORIZED), StatusCode::BAD_GATEWAY);
    }

    #[test]
    fn xai_request_uses_fixed_https_endpoint_and_bearer_auth() {
        let request = XaiChatRequest {
            model: "test-model".into(),
            messages: vec![Message { role: "user".into(), content: "hello".into() }],
        };
        let built = xai_request(&reqwest::Client::new(), &request, "test-key").build().unwrap();
        assert_eq!(built.url().as_str(), "https://api.x.ai/v1/chat/completions");
        assert_eq!(built.headers()[header::AUTHORIZATION], "Bearer test-key");
        let body: Value = serde_json::from_slice(built.body().unwrap().as_bytes().unwrap()).unwrap();
        assert_eq!(body["stream"], true);
        assert_eq!(body["model"], "test-model");
        assert!(body.get("api_key").is_none());
    }

    #[tokio::test]
    async fn search_requires_capability_and_is_forwarded_only_when_enabled() {
        let captured = Arc::new(Mutex::new(Vec::<Value>::new()));
        let saved = captured.clone();
        let app = Router::new()
            .route("/v1/capabilities", get(|| async { Json(json!({ "web_search": true })) }))
            .route("/v1/chat/completions", post(move |Json(body): Json<Value>| {
                let saved = saved.clone();
                async move {
                    saved.lock().unwrap().push(body);
                    ([(header::CONTENT_TYPE, "text/event-stream")], "data: [DONE]\n\n")
                }
            }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}/v1", listener.local_addr().unwrap());
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        for enabled in [false, true] {
            let request = ChatRequest {
                base_url: base_url.clone(), model: "test".into(), web_search: enabled,
                messages: vec![Message { role: "user".into(), content: "hello".into() }],
            };
            assert!(chat(State(reqwest::Client::new()), Json(request)).await.is_ok());
        }
        let requests = captured.lock().unwrap();
        assert!(requests[0].get("web_search").is_none());
        assert_eq!(requests[1]["web_search"], true);
        drop(requests);

        let request = ChatRequest {
            base_url: format!("{base_url}/unsupported"), model: "test".into(), web_search: true,
            messages: vec![Message { role: "user".into(), content: "hello".into() }],
        };
        assert!(matches!(chat(State(reqwest::Client::new()), Json(request)).await, Err((StatusCode::BAD_REQUEST, _))));
        server.abort();
    }
}