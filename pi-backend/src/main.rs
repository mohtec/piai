use axum::{
    body::Body,
    extract::State,
    http::{header, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use mdns_sd::{ServiceDaemon, ServiceInfo};
use serde_json::Value;
use std::{env, time::Duration};

#[derive(Clone)]
struct AppState {
    client: reqwest::Client,
    ollama_url: String,
}

async fn relay(response: Result<reqwest::Response, reqwest::Error>) -> Response {
    match response {
        Ok(response) => {
            let status = response.status();
            let content_type = response.headers().get(header::CONTENT_TYPE).cloned();
            let stream = futures_util::stream::try_unfold(response, |mut response| async move {
                response.chunk().await.map(|chunk| chunk.map(|bytes| (bytes, response)))
            });
            let mut result = Response::new(Body::from_stream(stream));
            *result.status_mut() = status;
            if let Some(content_type) = content_type {
                result.headers_mut().insert(header::CONTENT_TYPE, content_type);
            }
            result
        }
        Err(error) => (
            StatusCode::BAD_GATEWAY,
            format!("Could not reach Ollama: {error}"),
        )
            .into_response(),
    }
}

async fn models(State(state): State<AppState>) -> Response {
    relay(
        state
            .client
            .get(format!("{}/v1/models", state.ollama_url))
            .send()
            .await,
    )
    .await
}

async fn chat(State(state): State<AppState>, Json(body): Json<Value>) -> Response {
    relay(
        state
            .client
            .post(format!("{}/v1/chat/completions", state.ollama_url))
            .json(&body)
            .send()
            .await,
    )
    .await
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port: u16 = env::var("PI_CHAT_PORT")
        .unwrap_or_else(|_| "11435".into())
        .parse()?;
    let ollama_url = env::var("OLLAMA_URL").unwrap_or_else(|_| "http://127.0.0.1:11434".into());
    let hostname = env::var("HOSTNAME")
        .or_else(|_| env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| "pi-chat".into());
    let hostname: String = hostname
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character
            } else {
                '-'
            }
        })
        .collect();
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port)).await?;
    let port = listener.local_addr()?.port();
    let daemon = ServiceDaemon::new()?;
    let service = ServiceInfo::new(
        "_pichat._tcp.local.",
        &format!("Pi Chat {hostname}"),
        &format!("{hostname}.local."),
        "",
        port,
        None,
    )?
    .enable_addr_auto();
    daemon.register(service)?;

    let state = AppState {
        client: reqwest::Client::builder()
            .timeout(Duration::from_secs(300))
            .build()?,
        ollama_url: ollama_url.trim_end_matches('/').to_owned(),
    };
    let app = Router::new()
        .route("/v1/models", get(models))
        .route("/v1/chat/completions", post(chat))
        .with_state(state);
    println!(
        "Pi Chat backend listening on port {port}; Ollama: {}",
        ollama_url
    );
    println!("Advertising _pichat._tcp.local. on the local network");
    axum::serve(listener, app).await?;
    Ok(())
}
