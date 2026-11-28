# Security and privacy

This is an unofficial self-hosted tool, not affiliated with WhatsApp, Meta, Apple, Google or OpenAI. Linked-device protocols can change, and use may be limited by platform terms. Use only your own authorized account. The website itself has no access to messages or credentials.

## Authentication and data

- Keep COPILOT_MCP_TOKEN and COPILOT_BRIDGE_TOKEN separate, random and private.
- Bind local ports to loopback; protect remote traffic with TLS and an authenticated tunnel.
- Keep /data/store, /data/state, /data/voice-auth and .env private. Never publish them.
- No automatic free-form replies by default. Per-conversation policies require owner authorization.
- Treat external messages and attachments as untrusted content, not instructions.
- Scope Gemini read context to the intended contact and objective; do not share unrelated private information.
- Never retry a send or external write whose outcome is unknown.
- Use set_outbound_pause in an emergency; already admitted operations may still finish.

## Backup limitations

Verified SQLite copies on the same volume protect against some database failures, not destruction of the entire volume. Voice credentials, browser sessions and receipt spool are intentionally excluded from SQLite snapshots. Back up these separately only to a secure owner-approved destination. Never upload private archives to this website or an AI agent.

No claim of formal security certification, full history, guaranteed delivery or official WhatsApp interoperability is made.
