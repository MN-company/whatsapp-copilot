# Bea — WhatsApp Copilot

![Version](https://img.shields.io/badge/version-17.0.0--rc.2-orange)
[![Rust](https://img.shields.io/badge/Rust-native-000000?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Docker](https://img.shields.io/badge/Docker-self--hosted-2496ED?logo=docker&logoColor=white)](https://www.docker.com/)
[![MCP](https://img.shields.io/badge/MCP-95%20tool%20contracts-555555)](https://modelcontextprotocol.io/)
[![Stars](https://img.shields.io/github/stars/MN-company/whatsapp-copilot)](https://github.com/MN-company/whatsapp-copilot/stargazers)

Bea is a personal AI assistant for WhatsApp. It remembers conversations, helps you reply in your own style and takes care of chats you choose to delegate.

## Features

- **Autopilot** — drafts, automatic replies, reactions and stickers, with per-chat permissions and human takeover.
- **Memory** — learns from available chat history, with source-backed memories you can review and approve.
- **Personalization** — adapts to your writing style and individual conversations.
- **Groups** — separate permissions and isolated conversation context.
- **Voice and media** — AI-assisted calls, transcription, images, documents and voice notes.
- **Calendar** — iCloud availability and permission-based scheduling.
- **Dashboard** — manage permissions, memories, passkeys, settings and service health.
- **Developer API** — 95 native MCP tool contracts, scoped REST API and Python, JavaScript and Rust SDKs.

## Stack

Rust · Tokio · SQLite · Google Gemini · Docker Compose

Gemini handles reasoning and generation. Rust controls authorization and message dispatch. No local AI model is required. Each installation uses its own WhatsApp session and credentials.

## Status

**v17.0.0-rc.2** is a release candidate. This is the native Rust source distribution, not a certified stable release or prebuilt server image. Pairing, real-account delivery, voice quality and full historical coverage still require acceptance testing.

## Run your own instance

Use a dedicated Linux host, Docker Compose v2, Python 3.10+ and a DNS name pointing to your host. Review the [self-host installation guide](docs/V17-SELFHOST.md), then run:

```sh
git clone https://github.com/MN-company/whatsapp-copilot.git
cd whatsapp-copilot
python3 scripts/setup_v15.py install --domain bea.example.com
```

The installer name is retained for compatibility. It generates independent secrets and a first-login code; outbound automation starts disabled. Optional Gemini processing uses your own API key. Never reuse another instance's credentials or state.

See the [release qualification criteria](docs/V17-RELEASE-CLOSURE.md).

## Privacy

Self-hosted, with optional external AI processing through Gemini. Automatic replies are opt-in. Full-history learning requires separate authorization and respects memory opt-outs.

Bea uses an unofficial WhatsApp linked-device implementation and is not affiliated with Meta. Account and compatibility risks apply. The new native V17 source is published for inspection; no new open-source license grant is asserted. The SDKs retain their existing MIT licenses. See [LICENSE](LICENSE).

[Releases](https://github.com/MN-company/whatsapp-copilot/releases) · [Issues](https://github.com/MN-company/whatsapp-copilot/issues)
