# Operations and troubleshooting

Start with connection_status and copilot_runtime. The reference V11 deployment verifies service readiness, receipt recovery, iCloud and last local backup. Use system_diagnostics for aggregate latency, receive_status for pending/quarantined messages, and backup_status for last drill and manifest presence.

## Troubleshooting

If doctor reports not ready, verify the container is running, the owner completed pairing, and /data is mounted. A missing QR on a previously paired session is not permission to delete the volume. If tool count is lower than expected, check enabled Gemini configuration and the live MCP endpoint; compact mode intentionally returns fewer tools. If voice is unavailable, inspect voice_diagnostics and run a no-call preflight. If calendar reads fail, verify credentials privately and run a probe; do not guess availability.

## Tests

~~~sh
docker build -t copilot-v11 .
node docs-site/build.mjs
node docs-site/test.mjs
~~~

The Docker build runs Go, Python and JavaScript offline tests. Do not use real people or data in regression fixtures. Test actual messages and multi-turn calls only with owner-approved recipients. Check captions, recurring calendar events, action approval, and restart recovery separately. A verified backup report is not an off-volume disaster recovery guarantee.

## Upgrade and rollback

Keep one container, the original volume and a known-good release. Inspect release notes and backup status before changing code. Stop the service before restoring a database, test restore offline, never replace a live SQLite file. Do not use volume deletion as an upgrade. For Railway roll back to the last reviewed deployment if a regression occurs.

## Architecture

Go handles WhatsApp transport and persistent receipts, Python provides the authenticated MCP interface, scheduling and SQLite orchestration, Node/WASM handles optional voice, Gemini provides model inference. The service has no Redis requirement. The static documentation website is a separate deployment with no runtime secrets.
