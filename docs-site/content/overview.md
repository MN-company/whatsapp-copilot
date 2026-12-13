# Your messages. Your agent. Your infrastructure.

WhatsApp Copilot gives an AI agent a structured, authenticated interface to your own linked WhatsApp account. Read context, understand media, prepare replies, send when authorized, and make optional AI-assisted outbound calls. Keep the state on infrastructure you control.

The current private native V17 candidate uses a Rust transport, a local-first decision pipeline and direct Gemini provider access. See [release notes](/docs/release/) for qualification and distribution status. The public tool explorer intentionally retains the historical reference contract.

The reference V11 profile exposes 94 MCP tools and a 58-tool compact catalog with on-demand discovery. Its Go transport and SQLite store preserve captions and receipts; the Python gateway enforces boundaries; an optional voice worker uses Gemini Live. iCloud availability is read-only. Actions proposed during calls are reviewed and executed separately by an authorized client.

The project is unofficial and self-hosted. This website contains only public documentation. Source and installation documentation are public; no sign-in is required. AI providers and cloud hosting can cost money, and WhatsApp may restrict linked-device integrations. Voice and full real-world operation require your own acceptance tests.
