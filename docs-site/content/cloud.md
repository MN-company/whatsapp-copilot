# Cloud deployment

Use a single Docker service from the repository root, not the legacy compose.yaml. The validated runtime is a Railway service with persistent storage at /data.

## Railway setup

Create a service from your authorized GitHub repository and select the reviewed release commit. Mount a persistent volume at /data. Set COPILOT_MCP_TOKEN and COPILOT_BRIDGE_TOKEN to distinct high-entropy values, at least 32 characters. Keep them in Railway Variables. Set PORT=8090 if needed. Enable one replica only. For the first deployment, do not require a ready health check before the owner can pair: the entrypoint waits for /data/state/paired. Open an interactive Railway SSH session and run /app/railway/pair, scan the QR on your phone, and then configure /readyz as the health check. /healthz is liveness; /readyz checks the WhatsApp connection and database presence.

## ChatGPT

Configure the supported Secure MCP Tunnel or an authenticated HTTPS transport to your own /mcp endpoint. Keep the bearer token in the connection configuration, never the chat. Use /mcp/compact if the client supports on-demand tool discovery. The tunnel setup and ability to register a custom connection depend on your account and client. See the official [OpenAI help center](https://help.openai.com/) for the current interface. If the tool catalog appears old, inspect tools/list in a new conversation after updating the actual connection. Installing a skill package alone may not refresh the app's schemas.

## Cost and isolation

There is no shared production instance. Railway and Gemini usage may incur fees; review your quotas and billing. Do not enable a paid backup, extra replica, domain purchase, or new paid provider automatically. Local installation works without a cloud host while the host is awake.
