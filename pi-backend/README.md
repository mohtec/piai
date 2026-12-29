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

## Optional web search

Obtain a Brave Search API key and put it in `pi-backend/.env` on the Pi:

```dotenv
BRAVE_SEARCH_API_KEY=your-key
```

Create the file from `.env.example` if needed. Start the backend from the `pi-backend` directory so it can find `.env`; restart it after changing the key. An existing `BRAVE_SEARCH_API_KEY` environment variable takes precedence. Keep `.env` private and do not commit it.

In Pi Chat's Connection settings, enable **Allow the local model to search the web**. Use an Ollama model that supports tool calling. The model decides whether to search, so enabling the option does not guarantee a search on every message. The backend sends model-generated queries to Brave and returns up to five result snippets and URLs per query; Brave's terms and pricing apply. It does not fetch whole pages. Search results are untrusted and model-generated citations should be checked.

The backend permits up to three search calls in one turn and streams the final answer after searching. If the model decides not to search, its answer is returned as a single streaming event after generation. Search failures are shown as errors rather than silently answering without search. xAI fallback is disabled when search is enabled. Requests with search disabled continue to be relayed unchanged. To use the toggle, connect to this Pi backend rather than directly to Ollama or another OpenAI-compatible server.

Discovery requires local multicast DNS (UDP 5353), and clients need TCP access to the backend port. The backend has no authentication or encryption and listens on all interfaces. Restrict its port to a trusted network; anyone who can reach it can use the model. Verify the discovered address before sending sensitive messages.