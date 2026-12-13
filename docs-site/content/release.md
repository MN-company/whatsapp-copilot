# Release notes — Wako Pilot

## V17.0.0-rc.1 — Local-first architecture

The private native candidate introduces shared persisted event request budgets, stage-specific contexts, selective retrieval, independent learning, revision-aware style and memory work, and provider token observations. The runtime excludes the experimental training checkpoint. Lightweight local classifiers remain advisory candidates. Authorization and dispatch checks are unchanged.

The release targets lower cost and latency without quality loss; measured paired real-account results are required before asserting those savings. The adaptive debounce is opt-in. The public source distribution and install path are not yet qualified. This documentation continues to publish the historical reference tool catalog, not the native V17 schema.

## V16.0.0-rc.1 — Bea Decision Engine

Release candidate, December 2026. The native backend integrates Google's Gemini Decisions API with direct authentication and a synthetic startup capability check. Batched questions cover conversation routing, approved reactions and stickers, calendar intent, style, memory relevance, quality, owner attention and model selection. Explicit feedback informs later decisions. Memory conflicts are flagged for human review, never automatically merged. Voice expert routing and call summaries use decision checks. Media routing currently relies on authorized interpretations and transcripts.

The native candidate adds durable decision request, question and reported-token accounting. Existing authorization, identity, privacy and dispatch checks remain deterministic. No second AI provider is required.

**Status:** build, live API and distribution qualification are in progress. This page is a public release announcement, not a claim that the V16 source, packages or public container are available. The installation guide and tool catalog on this site describe the existing published versions. For the available Rust source, see [release/v13](https://github.com/MN-company/whatsapp-copilot/tree/release/v13). Keep every deployment's credentials, WhatsApp state, private data and backups separate.

## Previous public releases

### WhatsApp Copilot 11.0.1

V11 consolidates the self-hosted backend and reference MCP contracts (94 tools with Gemini, 58 compact), bounded read plans, recoverable inbound receipts, media caption preservation, persistent action approval, outbound pause, optional voice and iCloud availability including supported recurring events. The reference backend passed offline build tests; verify live pairing, calendars and backups for your own installation.

The new installation CLI and static documentation are separate from the owner runtime. Local installation and cloud instructions require source access and owner pairing. No automatic external actions or paid provisioning occur. Real multi-turn calls, media delivery and external action completion still require acceptance testing in each installation. Voice is experimental. Same-volume backups are not disaster recovery. See security and operations for limitations.

### Public distribution patch

Version 11.0.1 fixes the isolated console-origin test fixture and redesigns the public documentation. The production security boundary and MCP tool contracts are unchanged.
