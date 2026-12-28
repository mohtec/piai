# Pi Chat Backend

This service runs on a Raspberry Pi and makes its local Ollama models available to Pi Chat. It advertises itself on the local network using mDNS.

## Deploy

Copy this directory to the Pi, excluding `target/` (that directory contains build artifacts for the computer that built them). Keep `Cargo.toml`, `Cargo.lock`, and `src/` together.

On the Pi, install Rust and Ollama, start Ollama, and ensure the desired model is installed. For example:

```sh
ollama pull llama3.2:1b
ollama list
cd pi-backend
cargo run --release --locked
```

Leave the backend running. On the computer with Pi Chat, open Connection settings and select the discovered server and model. If discovery is unavailable, enter `http://<pi-ip>:11435/v1` and the model name manually.

The backend defaults to port `11435` and connects to Ollama at `http://127.0.0.1:11434`. To override these defaults:

```sh
PI_CHAT_PORT=11435 OLLAMA_URL=http://127.0.0.1:11434 cargo run --release --locked
```

Discovery requires local multicast DNS (UDP 5353), and clients need TCP access to the backend port. The backend has no authentication or encryption and listens on all interfaces. Restrict its port to a trusted network; anyone who can reach it can use the model. Verify the discovered address before sending sensitive messages.