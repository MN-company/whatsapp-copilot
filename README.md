# Bea — WhatsApp Copilot

[![Version](https://img.shields.io/badge/version-17.0.0--rc.2-orange)](https://github.com/MN-company/whatsapp-copilot/releases)
[![Rust](https://img.shields.io/badge/Rust-native-000000?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Docker](https://img.shields.io/badge/Docker-self--hosted-2496ED?logo=docker&logoColor=white)](https://www.docker.com/)
[![MCP](https://img.shields.io/badge/MCP-95%20tool%20contracts-555555)](https://modelcontextprotocol.io/)
[![GitHub stars](https://img.shields.io/github/stars/MN-company/whatsapp-copilot?style=flat)](https://github.com/MN-company/whatsapp-copilot/stargazers)
[![GitHub issues](https://img.shields.io/github/issues/MN-company/whatsapp-copilot)](https://github.com/MN-company/whatsapp-copilot/issues)

Bea is a self-hosted personal AI assistant for WhatsApp, written in Rust.

The idea behind it is simple. A lot of the information we need every day is buried in conversations: plans we made last week, things friends told us months ago, questions we still need to answer. An AI assistant would be much more useful if it could work with that context.

Bea connects to your own WhatsApp account as a linked device. It can help you find information in old chats, draft replies, remember useful details and work with your calendar. You can also give it permission to handle certain conversations when you're busy.

The project is intended for personal use and experimentation with context-aware AI assistants. It is not designed for bulk messaging or sales outreach.

> [!IMPORTANT]
> This README describes Bea v17, currently a release candidate. The v17 source and installable distribution have not been published in this repository yet. The public source tree contains an earlier implementation. There is no verified public v17 installation command or container image at this time.

## What Bea can do

- **Messaging.** Read conversations, prepare replies and, where explicitly permitted, send them automatically. Bea can use approved stickers and reactions, and yield when you take over a conversation yourself.
- **Memory.** Build a collection of useful facts from conversation history, retaining evidence and distinguishing information about you, your contacts and shared experiences. You can review proposed memories before they become part of the assistant's approved context.
- **Personal writing style.** Use statistics from your own messages and explicit feedback to adapt replies to the way you write with different people.
- **Groups.** Work with group conversations under separate permissions. Group replies and shared memories have their own rules, and private-chat memories are kept out of group context.
- **Media and voice.** Interpret supported images, documents and voice notes, and provide an AI voice agent for WhatsApp calls. Live call reliability and media coverage are still being qualified.
- **Calendar.** Consult iCloud Calendar availability and support scheduling within configured permissions, without exposing private event details to groups.
- **Dashboard.** Manage the linked device, conversation permissions, memory review, provider settings and operational health. Automatic sending and call answering start disabled on a fresh installation.
- **Developer access.** Connect an MCP-compatible AI client or use the optional, scoped REST API. SDKs exist for Python, JavaScript and Rust.

## How memory works

An assistant needs more context than the last few messages. Bea v17 can process locally available conversation history without an arbitrary 30-day cutoff.

There is also an optional retrospective mode covering private and group chats, including chats where Bea has no permission to reply. This mode requires separate authorization for processing eligible text with Gemini, respects explicit memory opt-outs and does not change messaging permissions.

Memories are proposed with source references, checked for duplicates and contradictions, and kept pending until you approve them. The background learning queue processes history within configured request and review limits. Its coverage depends on the messages actually available to the linked device; WhatsApp may not supply the complete remote archive.

## Under the hood

The native backend uses Rust, SQLite and an independently paired WhatsApp session. The AI layer uses Google's Gemini APIs for semantic reasoning, decisions and generation. No locally trained model is required for the intended v17 runtime.

Bea's decision engine helps determine whether a reply is useful, which context to retrieve, whether a reaction or sticker makes sense, and when a draft needs review. The Rust backend remains responsible for authorization, policy checks, duplicate prevention and dispatch.

V17 also changes how the backend spends its time and API budget. It shares a persisted request budget across related work, avoids unnecessary embedding calls where local retrieval is sufficient, keeps learning in a separate durable queue and updates style statistics incrementally. Provider usage is tracked separately from actual billing. Performance improvements are being measured rather than assumed.

| Component | Technology |
| --- | --- |
| Backend | Rust, Tokio, Axum |
| WhatsApp transport | [whatsapp-rust](https://github.com/oxidezap/whatsapp-rust) |
| Storage | SQLite |
| AI | Google Gemini APIs |
| Integrations | Model Context Protocol (MCP), REST, iCloud Calendar |
| Deployment | Docker Compose on Linux |

## Using Bea from another AI assistant

The Model Context Protocol interface is a central part of the project. It lets a compatible AI client work with your conversations through a documented, permission-aware tool surface.

The v17 native catalog defines 95 tool names covering messaging, chat history, media, memory, voice, calendar and operational controls. The optional REST API offers a separate integration path with scoped credentials. Full functional qualification of the native catalog is still in progress.

## Self-hosting and release status

Bea is designed to run on a Linux host using Docker Compose, with an independent linked-device session, persistent storage and authentication for each installation. AI features require your own Gemini API credentials. Hosting and provider usage may incur costs.

The public v17 release is pending. Before publishing a distribution, the project still needs isolated installation and restore tests, representative real-account acceptance, security and dependency review, and privacy and licensing clearance. A passing build alone does not establish that all features are ready for everyday use.

Follow [GitHub releases](https://github.com/MN-company/whatsapp-copilot/releases) for distribution updates. If you have questions about the project or want to suggest a use case, open an [issue](https://github.com/MN-company/whatsapp-copilot/issues).

## Privacy and limitations

Self-hosting keeps the application and its persistent database under your control, but it does not make AI processing fully local. When Gemini features are enabled, relevant conversation content may be sent to Google for processing. Review the provider's data terms and obtain any necessary permissions before enabling historical learning or automatic replies.

Bea uses an unofficial WhatsApp linked-device implementation. It is an independent project with no affiliation with Meta or WhatsApp. Protocol changes may break compatibility, and use may carry account restrictions or other risks under WhatsApp's terms. Use only accounts you control, respect the privacy of other participants and do not use Bea for spam or unauthorized monitoring.

Never share session files, QR codes, API keys, databases or backups. The public repository does not contain a personal WhatsApp session or private deployment credentials.

## License

The license of the existing public source is separate from the unpublished v17 distribution. The v17 licensing review is pending; this README does not grant a license to its unpublished code.
