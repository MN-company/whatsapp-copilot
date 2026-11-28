# Voice, media and calendars

Gemini can perform an explicitly requested outbound WhatsApp call, listen, respond and propose actions. It does not have permission to send WhatsApp messages or create calendar events. It uses a separate voice authentication state and a provider key. Voice calling is experimental, not an emergency service or an official WhatsApp API. Availability of the configured Gemini Live model depends on the provider account.

## Enable voice

Configure GEMINI_API_KEY and the supported GEMINI_LIVE_MODEL on your own host. Voice is disabled by default on a fresh instance. Complete the separate voice pairing in the private operator dashboard if configured, then run voice_preflight. Use voice_settings and voice_diagnostics to inspect saved authentication, provider audio and native VoIP readiness. Only enable voice using update_voice_settings on explicit owner request. A successful synthetic preflight is not a successful actual phone call. Never test by calling a real person without permission.

## iCloud read-only availability

Create an app-specific password in your Apple Account with two-factor authentication. Configure ICLOUD_CALENDAR_USER and ICLOUD_CALENDAR_APP_PASSWORD in local .env or Railway Variables. Set ICLOUD_CALENDAR_AUTO_DISCOVER=1 only if the owner authorizes all discovered calendars (one to five). For a specific subset, use icloud_calendar_discover and set ICLOUD_CALENDAR_COLLECTIONS to the JSON alias-to-collection URL mapping on the host. Restart to apply. Run icloud_calendar_probe and inspect icloud_calendar_status; do not assume configuration alone proves live access.

The service reads scheduling fields through CalDAV and calculates busy intervals, including supported recurring events. It sends Gemini availability only, not event titles or attendees. Apple app passwords themselves are not provider-scoped read-only; the application enforces read-only operations. A separate account with read-only shared calendars can reduce exposure.

For a call with authorized calendar access, pass a bounded read_context.calendar with provider icloud, calendar_ids ["all"] or exact selected aliases, and start/end ISO 8601 timestamps with timezone. The read horizon is at most 30 days. Recheck availability before booking. On provider failure, the assistant must report unavailable, not invent free time.

## Media

Use media_search to find stored metadata and cached interpretations, download_media for authorized files and interpret_media when Gemini is configured. Captions are stored separately and recovered without replacing valid current content. Do not promise complete history or recover view-once media.
