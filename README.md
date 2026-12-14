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

**v17.0.0-rc.2** is the current release candidate. Public source distribution and end-to-end qualification are pending; the current public code is not the v17 installer.

## Privacy

Self-hosted, with optional external AI processing through Gemini. Automatic replies are opt-in. Full-history learning requires separate authorization and respects memory opt-outs.

Bea uses an unofficial WhatsApp linked-device implementation and is not affiliated with Meta. Account and compatibility risks apply. The v17 source license is pending review.

[Releases](https://github.com/MN-company/whatsapp-copilot/releases) · [Issues](https://github.com/MN-company/whatsapp-copilot/issues)
