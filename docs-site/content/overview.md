# Bea — your personal WhatsApp assistant

Bea V17 is a self-hosted, single-owner WhatsApp assistant. It connects as a linked device and keeps its working state in a local SQLite database. The native Rust service manages authorization, transport, queues, evidence and persistence. Google Gemini supplies semantic reasoning, generation and configured embeddings; no learned local model is required or enabled in the release policy.

## Choose a workflow

- [Install your instance](/docs/quickstart/) and pair your own device.
- [Memory and history](/docs/memory/): review sourced proposals and choose the learning scope.
- [Automatic replies](/docs/autopilot/): choose exact conversations, limits and modes.
- [Decision engine and costs](/docs/decisions/): understand provider calls and limits.
- [Voice and calendars](/docs/voice-calendar/): enable and test separate permissions.
- [MCP interface](/docs/mcp/) or [REST and SDKs](/docs/rest-sdk/): connect your own software.
- [Guardian and recovery](/docs/guardian/): inspect health, recover and verify outcomes.

V17 is a release candidate distributed as native source. Features and tool contracts are implemented to varying qualification levels. Read [release notes](/docs/release/) before relying on unattended automation. No stable delivery, full remote history or public container image is promised.
