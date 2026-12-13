<div align="center">

<img src="https://wacopilot-v13.vercel.app/brand.svg" alt="WaCopilot brand — The Conversation Layer" width="100%">

# Wako Pilot · The Conversation Layer

**Your conversations. Your context. Your rules.**

[Website](https://wacopilot-v13.vercel.app) · [Documentation](https://whatsapp-copilot-docs.vercel.app) · [Install with an AI agent](https://whatsapp-copilot-docs.vercel.app/docs/agent-install/) · [Tool reference](https://whatsapp-copilot-docs.vercel.app/docs/tools/)

MIT · Rust · Self-hosted · Adaptive MCP

</div>

WaCopilot is a self-hosted personal AI assistant for WhatsApp. It connects a linked device to an AI agent with persistent context, memory, voice calls, scoped automation, multimedia understanding and iCloud Calendar.

**V13 release candidate:** use the [Rust distribution on release/v13](https://github.com/MN-company/whatsapp-copilot/tree/release/v13). This default branch retains the historical V11 source until the V13 release gate is complete; the commands below deliberately clone the Rust branch. Automated tests are not a substitute for real-account voice, delivery and automation qualification. No proprietary subscription; hosting and AI usage may incur costs.

## V17 — Local-first architecture (release candidate)

The private native V17 candidate refactors the V16 decision engine around durable per-event request budgets, stage-specific contexts, selective embedding calls, an independent learning queue, incremental style statistics and revision-aware memory checks. The production image drops the experimental model checkpoint; lightweight local classifiers are evaluated without dispatch authority. Provider-reported usage is separated from billing.

V17 RC2 has passed 316 native regression tests, the dashboard and SDK regression suites, and the source-snapshot secret scan. A history-free portable source archive has been generated privately. Container qualification, full-history review, licensing/privacy clearance, isolated self-host acceptance and representative real-account acceptance are separate release gates. V17 source is not published here yet. The public V13 install path and the existing SDK releases remain available; do not install V17 from a private owner's deployment or reuse its credentials. The public reference catalog is historical, not the current native 95-tool contract.

## V16 — Bea Decision Engine (release candidate)

The next native Rust release integrates Google's Gemini Decisions API directly, using the existing Gemini API key. Multiple closed-set decisions share one request: reply/skip, approved stickers and reactions, style, conversation priority, calendar intent, memory relevance, model routing and quality review.

- Explicit owner feedback informs subsequent decisions; new memories remain review-only, with duplicate and contradiction checks.
- Voice expert routing and call summaries use decision checks; media routing currently uses authorized transcriptions and descriptions.
- Guardian provides advisory recovery decisions; request, question and reported token counts are tracked separately.
- Authorization, privacy, authentication and outbound dispatch stay deterministic. No second AI provider is required.

**Distribution status:** V16 is the previous private native release candidate. Build and live API startup qualification passed; representative end-to-end acceptance and distribution remain separate gates. This public repository does not yet contain a verified V16 source distribution. The existing public V13 branch remains available below. No private WhatsApp sessions, deployment credentials, database or personal training data are published.

## Get started

Requirements: Git, Docker with Compose, OpenSSL and an account you control.

~~~sh
git clone --branch release/v13 https://github.com/MN-company/whatsapp-copilot.git
cd whatsapp-copilot
sh scripts/setup.sh
~~~

Review the installer first. Open http://127.0.0.1:8092/ and enter your locally stored operator token. Pair your own WhatsApp linked device. Connect a compatible HTTP MCP client to /mcp with the separate MCP bearer token. Outbound actions and AI automation are off by default.

[Detailed installation](https://whatsapp-copilot-docs.vercel.app/docs/install/) · [Agent-ready Markdown](https://whatsapp-copilot-docs.vercel.app/llms.txt) · [Full context](https://whatsapp-copilot-docs.vercel.app/llms-full.txt)

## Built around five capabilities

| Capability | What it does |
|---|---|
| Understand | Conversations, voice notes, images, documents and verified contact identities |
| Remember | SOUL, owner-only USER preferences, source-backed memory, Gemini Embedding 2 and BM25 |
| Communicate | Contextual drafts, approved replies, stickers and real-time voice support |
| Organize | iCloud availability, approved booking workflows and reminders |
| Control | Recipient-specific grants, pause, idempotency, scoped actions and encrypted backup |

One Rust process, one persistent WhatsApp session, SQLite. Adaptive MCP exposes 23 tools directly and provides discovery for 86 native capabilities; /mcp/full preserves 94 compatibility contracts. Read plans support bounded parallel operations. Optional Gemini features use the configured provider and can send scoped data to it.

## Privacy and support

WaCopilot is not affiliated with Meta. It uses an unofficial linked-device implementation, which can break or result in account restrictions. Never expose session files, QR codes, provider credentials or the operator interface publicly. Enable automation only for authorized contacts. See [security](https://whatsapp-copilot-docs.vercel.app/docs/security/) and [operations](https://whatsapp-copilot-docs.vercel.app/docs/operations/).

The code is MIT licensed. No private account data or personal deployment credentials are distributed.
