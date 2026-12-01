# WaCopilot V13

**Your conversations, your assistant, your infrastructure.**

A self-hosted personal WhatsApp assistant written in Rust. Connect your own linked device, understand conversations and media, recall confirmed knowledge, draft or send contextual replies, and use AI voice calls and iCloud Calendar from an MCP client.

Current release preparation: **13.0.0-rc.1**. This branch is the clean Rust distribution. The stable release is gated on CI and documented real-account qualification; it is not claimed just because the code compiles.

## What matters

- A single persistent WhatsApp session, SQLite history and recipient-specific permissions.
- AI replies, voice calls, call summaries and owner-reviewed actions.
- A shared assistant identity (SOUL), private owner preferences (USER), and source-backed memory with Gemini Embedding 2 plus BM25.
- Audio, image, document and sticker understanding; approved contextual sticker dispatch.
- iCloud availability, approved bookings and conversation-based reminders.
- Adaptive MCP discovery and parallel bounded reads; a full compatibility catalog remains available.
- Encrypted off-volume backup with an isolated restore drill.

No proprietary WaCopilot subscription. Hosting and AI provider usage can still cost money. This is an unofficial WhatsApp linked-device integration, not affiliated with Meta. Provider/protocol changes can interrupt service or restrict accounts.

## Quick start

Requirements: Docker with Compose, a WhatsApp account you control, and optional Gemini and iCloud credentials.

~~~sh
git clone --branch release/v13 https://github.com/MN-company/whatsapp-copilot.git
cd whatsapp-copilot
cp .env.example .env
openssl rand -hex 32
openssl rand -hex 32
~~~

Set the two different generated values in `.env` as `V12_OPERATOR_TOKEN` and `COPILOT_MCP_TOKEN`. Never reuse or commit them. Configure an available Gemini text and Live model if enabling AI. Then:

~~~sh
docker compose up -d --build
~~~

Open http://127.0.0.1:8092/ and enter the operator token. Pair through WhatsApp's Linked Devices screen yourself. Use the separate MCP token for your agent.

- MCP default: `http://127.0.0.1:8092/mcp` (Adaptive).
- Explicit compatibility: `/mcp/full` (94 original tools).
- Remote clients need a properly authenticated HTTPS endpoint, not a public unprotected port.
- Writes, automated replies, voice and learning are disabled by default; enable only what you need.

## Documentation

[Operations and configuration](docs/OPERATIONS.md) · [Security](SECURITY.md) · [Agent contract](AGENTS.md) · [SOUL](native/profiles/SOUL.md) · [USER template](native/profiles/USER.md)

The Rust implementation is the sole supported backend. Legacy Python/Go distributions remain in historical Git commits, not in this source tree. No account data, private deployment configuration, or live session is distributed.
