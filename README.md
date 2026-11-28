# WhatsApp Copilot

[Documentation](https://whatsapp-copilot-docs.vercel.app/) · [Quickstart](https://whatsapp-copilot-docs.vercel.app/docs/quickstart/) · [Install with an AI agent](https://whatsapp-copilot-docs.vercel.app/docs/agents/)

Self-hosted, unofficial linked-device MCP backend for your own WhatsApp account. The V11 reference configuration exposes 94 MCP tools (58 compact) for contextual messaging, media, memory, controlled actions and optional Gemini Live calls with read-only calendar availability.

## Quickstart

Requires Git, Python 3 and Docker Compose v2. No cloud account is needed for local installation.

```sh
git clone --branch v11.0.0 https://github.com/MN-company/whatsapp-copilot.git
cd whatsapp-copilot
python3 scripts/setup.py install
python3 scripts/setup.py pair
python3 scripts/setup.py doctor
```

Only the owner scans the QR. The installer stores separate random tokens privately in .env. Local MCP listens on loopback; protect remote access with an authenticated tunnel. No auto-sends or purchases. Optional Gemini and iCloud credentials must be configured privately.

## Documentation

[Quickstart](docs-site/content/quickstart.md), [Cloud](docs-site/content/cloud.md), [MCP](docs-site/content/mcp.md), [Voice & calendars](docs-site/content/voice-calendar.md), [Security](docs-site/content/security.md), [Operations](docs-site/content/operations.md), [Agent installation](docs-site/content/agents.md), [Release notes](docs-site/content/release.md).

Machine-readable resources: [llms.txt](https://whatsapp-copilot-docs.vercel.app/llms.txt), [install.json](https://whatsapp-copilot-docs.vercel.app/install.json), [tools.json](https://whatsapp-copilot-docs.vercel.app/tools.json), [SKILL.md](https://whatsapp-copilot-docs.vercel.app/skills/install-whatsapp-copilot/SKILL.md).

## Build and contribute

Run `docker build -t copilot-v11 .` for offline regression tests. `node docs-site/build.mjs && node docs-site/test.mjs` builds and verifies the static documentation. Never use live accounts in CI.

## License and limitations

MIT for project code; see LICENSE. Vendor notices are retained under vendor/. Voice is experimental, relies on a separately fetched upstream component and may be affected by provider changes. The project is not affiliated with WhatsApp or Meta. No guarantee of history completeness, delivery, or account availability. Read SECURITY.md before deployment.
