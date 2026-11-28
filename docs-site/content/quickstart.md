# Install in three steps

WhatsApp Copilot is a self-hosted, unofficial linked-device bridge for your own WhatsApp account. The public website is documentation only; it is not a shared WhatsApp server.

## 1. Get the code

You need Git, Python 3 and Docker with Compose v2. The repository is public. No cloud account is required for a local installation.

~~~sh
git clone https://github.com/MN-company/whatsapp-copilot.git
cd whatsapp-copilot
git checkout v11.0.1
python3 scripts/setup.py install
~~~

The installer creates private, distinct authentication tokens in .env if it does not exist, validates Compose, builds the tested Docker image and starts one container. It does not send anything, buy resources, or pair a phone. Keep .env on the host. A fresh container waits for pairing.

## 2. Link your own phone

~~~sh
python3 scripts/setup.py pair
~~~

In WhatsApp, open Linked Devices and scan the QR code in the interactive terminal. Only the owner can do this. Never photograph, upload, or share pairing codes. Never create a second instance using an existing session volume.

## 3. Check and connect an MCP client

~~~sh
python3 scripts/setup.py doctor
~~~

The doctor returns JSON and exits 0 only if authenticated MCP and the WhatsApp connection are confirmed; exit 2 means not ready. The endpoint is http://127.0.0.1:8090/mcp, with /mcp/compact for a smaller catalog. Use the COPILOT_MCP_TOKEN value locally in the client's Authorization Bearer header. Never put it in chat or a URL. For a cloud client, use a supported authenticated tunnel or private HTTPS gateway, not an unauthenticated public port.

Optional Gemini: edit .env locally and provide your own GEMINI_API_KEY, then run install again. The catalog depends on enabled features: the reference V11 configuration with Gemini exposes 94 tools, or 58 compact. AI media and calls require provider access; local model workers are intentionally disabled. See the [voice and calendar guide](/docs/voice-calendar/) for separate pairing and scopes.

## Stop safely

~~~sh
python3 scripts/setup.py stop
~~~

This stops the container without removing the volume. Do not run docker compose down -v unless you explicitly intend to destroy the session and database.
