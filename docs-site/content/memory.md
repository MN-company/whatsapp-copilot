# Memory and conversation history

Bea learns proposed facts from available locally stored messages. Historical processing and outbound automation are separate permissions. A chat may be eligible for learning without being authorized for automatic replies.

## Choose a history scope

Standard learning processes authorized post-consent history. There is no arbitrary 30-day cutoff. An explicit deployment-wide retrospective opt-in can extend Gemini processing to eligible older messages across direct chats and groups, including former groups and chats without outbound grants. A recorded memory opt-out remains binding. A global pause blocks extraction.

Enable the Gemini integration and memory worker in your own private deployment configuration. The installer uses historical environment variable names for compatibility:

~~~dotenv
V15_MEMORY_BACKFILL=1
V15_MEMORY_GEMINI=1
V17_MEMORY_RETROSPECTIVE_PROVIDER=1
~~~

Set the retrospective flag only after authorizing that broader external processing. It defaults to 0 on new installations. Changing it does not change sending, calendar, sharing or per-chat policy records. Restart the backend after configuration changes. Do not copy or publish the private environment file.

## Processing and review

The worker selects exact-chat batches, waits for messages to settle, excludes known sensitive material using a conservative prefilter, and asks Gemini to propose durable facts with source evidence. Review proposals before treating them as confirmed. Private records are not automatically shareable. Source revisions invalidate the processing cursor. The system does not guarantee that all secrets will be detected.

Batches contain up to 80 messages; the default memory request budget is 24 per UTC day (configurable from 1 to 200). Retrospective mode allows up to 20,000 pending proposals; review them to free capacity. The worker yields to capacity, policy changes and global pause.

## Measure actual coverage

Use [copilot_runtime](/docs/tools/#tool-copilot_runtime) to inspect local messages available, remaining eligible text, processed chats, completed batches and proposals. Inspect [memory_retrieve](/docs/tools/#tool-memory_retrieve) and [memory_history](/docs/tools/#tool-memory_history) for approved records and provenance. Local completion is not proof of complete WhatsApp server history. Requests for additional history need a valid stored anchor; never claim all remote messages were downloaded.

Memory quality and complete eligible-input classification remain [release gates](/docs/release/).

V18 also offers an explicitly approved free-model extraction path with independent review. This does not imply free review, automatic sharing or permission to send group history to a new provider. Review memory cards by exact chat, and distinguish confirmed facts from proposals.
