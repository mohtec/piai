# Pi Chat

A local Rust chat application for an OpenAI-compatible AI server on your network. Conversations and connection settings are stored in your browser's local storage; messages are sent to the configured model server.

## Run

Install Rust, then run `cargo run` and open <http://127.0.0.1:3000>. The app listens only on this computer's loopback interface.

Open **Connection settings** to search for Pi Chat backends on the local network. Select a server and one of its installed models, then save the settings. You can also enter an OpenAI-compatible API URL and model manually.

## Optional xAI fallback

Put your xAI key in `.env` in the project root as `XAI_API_KEY=your-key` before starting the desktop app. If `.env` does not exist, create it using `.env.example` as a template. Restart the app after changing the key. An existing `XAI_API_KEY` environment variable takes precedence over `.env`.

In **Connection settings**, enable **Use xAI when the local AI is unavailable** and select a model available to your account. The app attempts the local model first; if its server cannot be reached or reports that its upstream is unavailable, the conversation is sent to xAI over HTTPS. This can incur xAI charges and sends the conversation outside your network. Responses are labeled with their provider. Model errors and interrupted streams do not trigger fallback. The key stays on the desktop server and is not sent to the browser or Pi. Keep `.env` private; Git ignores it.

## Raspberry Pi backend

1. Install Rust and Ollama on the Pi. Start Ollama and pull a model suitable for the Pi's memory, for example `ollama pull llama3.2:1b`.
2. Copy the `pi-backend` directory to the Pi. In that directory, run `cargo run --release`.
3. Keep the backend running. On the computer running Pi Chat, open **Connection settings**, select the discovered Pi and model, and save.

The backend advertises `_pichat._tcp.local.` via mDNS and forwards requests to Ollama at `http://127.0.0.1:11434`. Set `OLLAMA_URL` on the Pi to use another Ollama address, or `PI_CHAT_PORT` to change the backend's port (default `11435`). Ollama itself does not need to be exposed to the network. The Pi backend is a relay; it does not install or run the model itself.

Discovery requires mDNS multicast on the local network (UDP 5353), and the backend's TCP port must be reachable. Some Wi-Fi networks block multicast or isolate clients. In that case, enter `http://<pi-ip>:11435/v1` manually. Discovery finds Pi Chat backends, not arbitrary AI servers.

The Pi backend listens on all network interfaces without authentication or encryption. Restrict its port to a trusted network using a firewall; anyone who can reach it can use the model. mDNS discovery is unauthenticated, so verify the selected server's address before sending sensitive messages. Plain HTTP does not encrypt traffic on your network.

For optional Brave web search with a tool-capable local model, configure the Pi backend and enable search in Connection settings. See the [Pi backend instructions](pi-backend/README.md#optional-web-search). Search queries are sent to Brave and may incur charges.

The app uses the OpenAI-compatible `/models` and streaming `/chat/completions` endpoints. The first response may take a while on a Raspberry Pi. Use the same browser and browser profile to access saved conversations; clearing browser data removes them.