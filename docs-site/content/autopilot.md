# Automatic replies and personalization

Bea supports on-request actions, draft mode and explicitly authorized automatic replies. New installs disable automatic sends and incoming-call auto-answer. A one-off instruction to send or a contact correction never enables automation.

## Configure an exact conversation

Read [conversation_settings](/docs/tools/#tool-conversation_settings), confirm the contact or group identity, then use [update_conversation_settings](/docs/tools/#tool-update_conversation_settings) with the returned revision and only the fields requested by the owner. Global modes, active windows, expiry, pause and existing permissions restrict actions; they do not grant new ones.

The live worker requires both write permission and configured automatic reply/draft capabilities. Configuration alone is not proof of delivery. Use the dashboard to manage per-chat grants and review events.

## How a reply is chosen

Rust resolves identity, current message and scope, retrieves permitted same-chat context and confirmed memories, and invokes Gemini for semantic decisions or draft generation. Before dispatch it rechecks the grant, message freshness, owner activity and applicable restrictions. If the owner intervenes, automatic dispatch can be blocked. Stale or uncertain work must not be replayed blindly.

Direct-chat policies may permit text, approved reactions and approved stickers. Multi-bubble replies are supported when the decision selects them. Group automation uses a separate confirmed, text-only policy: mention or quote-based addressing, no automatic media, persona learning or commitment organization under that policy. Group calendar access and memory use have separate restrictions.

## Writing style

Deterministic local statistics are derived from eligible manual outgoing messages, not a local learned model. Same-chat manual examples can guide Gemini; known automated messages are excluded from style evidence. Examples are not current facts. The style control can rebuild, enable or disable derived statistics; disabling clears the profile.

## Test without contacting anyone

Use [simulate_bea](/docs/tools/#tool-simulate_bea) with artificial turns. It does not send WhatsApp messages or persist conversation memory; configured provider calls count against usage and calendar availability may be queried. For real actions, inspect [reply_event_log](/docs/tools/#tool-reply_event_log) and [send_status](/docs/tools/#tool-send_status). An accepted dispatch is not a delivery receipt.
