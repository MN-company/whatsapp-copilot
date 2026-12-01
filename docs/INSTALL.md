# Install WaCopilot

WaCopilot V13 is currently a release candidate, not a fully certified stable release. Use an account you control. Docker Engine or Docker Desktop with Compose, Git, and OpenSSL are required. The initial Rust build can take several minutes or longer.

## 1. Get the Rust distribution

~~~sh
git clone --branch release/v13 https://github.com/MN-company/whatsapp-copilot.git
cd whatsapp-copilot
sh scripts/setup.sh
~~~

Read scripts/setup.sh before running it. It generates two independent random tokens in a new local .env, preserves existing configuration, validates Compose without printing secrets, and starts the container. It does not pair WhatsApp, request provider credentials, enable writes, or expose a public port.

## 2. Pair your account

Open http://127.0.0.1:8092/ on the host. Enter V12_OPERATOR_TOKEN from your local .env. In WhatsApp, open Linked Devices, choose Link a device and scan the QR yourself. Never send the QR or your .env to an agent or another person.

## 3. Connect an MCP client

Use an HTTP MCP client supporting bearer authentication. URL: http://127.0.0.1:8092/mcp. Authorization: Bearer followed by COPILOT_MCP_TOKEN (not the operator token). Use your client's secure credential settings. /mcp/full provides the legacy 94-tool catalog. Hosted clients cannot reach your localhost; use a deliberately configured HTTPS ingress with authentication and no exposed operator endpoints. Compatibility depends on your client.

First verify read-only tools: copilot_runtime, connection_status and sync_status. An authenticated tools/list should expose the Adaptive catalog. Pairing and history completeness are different; do not assume all past messages are synchronized.

## 4. Configure optional AI

Edit .env locally. Set GEMINI_API_KEY and the text and Live model IDs available to your account. See [Operations](/docs/operations/). Enable only the capabilities you need. Automated replies, voice calls, learning and external writes default off. Restart with docker compose up -d. Do not copy tokens into Git, prompts, shell history or published logs.

## Maintenance

~~~sh
docker compose ps
docker compose logs --tail=50
docker compose stop
~~~

Keep the persistent volume; never run two copies with the same linked device. Do not use docker compose down -v unless you intend to delete local state. Follow the backup and restore guide before updating.
