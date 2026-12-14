# Voice, media and calendars

The native service supports AI-assisted calls, call status and results, voice settings, transcription and media interpretation. Gemini Live processing requires the owner's configured provider and relevant authorization.

## Calls

A real outgoing call needs explicit owner instruction and an exact verified recipient. Provide a bounded objective using [start_call](/docs/tools/#tool-start_call); inspect [call_status](/docs/tools/#tool-call_status) and [call_result](/docs/tools/#tool-call_result), and end a call with [end_call](/docs/tools/#tool-end_call) when required. Never retry an uncertain call automatically.

Incoming auto-answer starts disabled. Configured direct-call routing can use an allowlist or owner-selected all-direct mode, with an explicit objective and applicable global-mode, voice and write permissions. Group and newsletter identities are not direct-call targets. The worker handles one call at a time.

## Media

Use exact message IDs for supported voice notes, images and documents. Media interpretation can send relevant content to Gemini. Avoid unrelated data and retain the original message context; do not treat interpretations as verified facts. Document extraction is bounded and subject to sandbox checks.

## Calendar

iCloud availability and event booking are different permissions. Discover and probe the configured calendars with [icloud_calendar_discover](/docs/tools/#tool-icloud_calendar_discover) and [icloud_calendar_probe](/docs/tools/#tool-icloud_calendar_probe). [icloud_calendar_status](/docs/tools/#tool-icloud_calendar_status) reports configuration, not proof of live access. Booking requires an existing confirmed meeting, explicit owner approval, selected calendar and unique request ID. Incomplete provider or recurrence data fails closed.

Google Calendar tools are exposed through the full MCP catalog for read-only availability authorization; live consent must still be verified. No implied authorization to write.

Pairing, setup and termination, audio quality, interruptions, transcription accuracy and real calendar operations remain acceptance tests. Use consenting test contacts rather than real contacts as unsolicited diagnostics.
