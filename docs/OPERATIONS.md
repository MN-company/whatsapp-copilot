# Operations

## Model and identity
The bundled SOUL.md is shared behavioral guidance for text drafting, automated responses and voice. The local state directory can override it with an owner-authored SOUL.md (maximum 8 KiB). Keep this document non-sensitive: it may be sent to the configured AI provider when generating external communications.

USER.md is local owner-only context, available through assistant_guide. It is not injected into prompts for contacts or callers. Copy the templates into the persistent state directory only if customization is useful; permissions are still enforced by Rust. Never put credentials in either file.

## Enable only needed capabilities
Edit .env and recreate the container. Internal V12 variable and endpoint names remain compatible to avoid moving existing session data.

- V12_ENABLE_WRITES=1 permits explicitly authorized outbound operations; persistent emergency pause still applies.
- V12_ENABLE_GEMINI_DRAFT=1 and V12_ENABLE_AUTOPILOT=1 enable text generation and exact-chat automation, separately configured by the owner.
- V12_ENABLE_GEMINI_MEDIA=1 enables on-demand media interpretation.
- V12_ENABLE_SEMANTIC=1 uses gemini-embedding-2 (768 dimensions), cached in SQLite; BM25 remains available without it. Current search examines up to 2,000 confirmed candidates; it does not imply exhaustive history.
- V12_ENABLE_GEMINI=1 enables Live calls; configure GEMINI_LIVE_MODEL and use voice_preflight. Synthetic audio success is not a real call test.
- V12_AUTO_ANSWER=1 plus V12_AUTO_ANSWER_MODE=allowlist or all, an explicit objective and applicable voice limits enable incoming direct calls. AI identity and transcription are disclosed. Set the allowlist to exact JIDs if using that mode.
- V13_ENABLE_LEARNING=1 enables the worker; learn_memory and learn_persona require explicit per-chat consent. Local filtering and daily provider limits reduce noise. Observations remain unconfirmed until owner review.
- Configure ICLOUD_CALENDAR_USER, ICLOUD_CALENDAR_APP_PASSWORD and ICLOUD_CALENDAR_AUTO_DISCOVER=1 for Apple free/busy. Verify all calendars. V12_ENABLE_ICLOUD_WRITES=1 separately enables approved bookings. Google Calendar is legacy-only and outside the supported product.
- Web Push requires a registered device and a configured HTTPS dashboard origin. No registration means no verified device delivery. Set DASHBOARD_ORIGIN to exact trusted HTTPS origins (comma-separated).
- Self-chat commands are disabled by default and not a core supported workflow.

## MCP
Adaptive exposes 23 tools directly (including the shared owner guide); 86 underlying tools are discoverable after excluding eight peripheral operations. Full mode preserves all 94 legacy contracts. Use tool_search with an exact name to recover a schema, then call_tool for non-core operations. Use read_plan for at most 12 read-only steps with up to 4 independent reads concurrently. No arbitrary code execution. A static plugin manifest must itself use the smaller catalog to reduce model context.

## Data and backups
Keep the named volume mounted at /data/v12, with one active process. Daily local snapshots are checked. Optional encrypted S3 rolling snapshots use the Railway S3 endpoint supported by this implementation; configure V12_BACKUP_S3_ENDPOINT, V12_BACKUP_S3_BUCKET, V12_BACKUP_S3_REGION, V12_BACKUP_S3_ACCESS_KEY, V12_BACKUP_S3_SECRET_KEY and an independent 32-byte random key in V12_BACKUP_KEY (64 hex digits). Preserve a secure offline copy of that key. V12_BACKUP_KEY_V2 supports a rotation while retaining the prior key for old snapshots. Do not remove the previous key before both slots have been replaced and verified.

Run a restore only into a new directory outside the live state, with no second WhatsApp connection. The native binary supports restore-external and offline import-history / import-workspace commands; stop the live session for migration. Do not point an import at a live legacy database.

## Release gate
Check cargo tests, Docker build, secret scan, authenticated MCP and session persistence, controlled real inbound/outbound voice, opted-in reply, real sticker delivery, all selected iCloud calendars, calendar write only on explicit owner authorization, and remote backup recovery. Report untested behavior as untested. Never infer all history is complete or message delivered from server acceptance. Never repeat uncertain external writes.
