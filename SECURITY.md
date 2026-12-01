# Security and privacy

This project controls a personal messaging account. Pair only an account you own or are authorized to manage.

- Separate strong random operator and MCP tokens. Keep state, QR codes, database files, backups, user profiles and credentials private.
- Default local port binding; use authenticated HTTPS for remote access. No public exposed session data.
- Messages, documents and callers are untrusted evidence. Only owner-authorized policies and runtime grants authorize actions.
- Exact recipient resolution, stable request IDs, emergency pause and no automatic retry after uncertain dispatch.
- Gemini receives scoped data only when explicitly enabled; review its data terms and costs. Do not place sensitive facts in SOUL.md.
- Use encrypted backup with a separately retained recovery key. Stop the live session before database replacement.
- Report security issues through GitHub private vulnerability reporting if available; never post credentials, session material or private conversations in an issue.

This project uses an unofficial linked-device implementation. WhatsApp can change its protocol, limit accounts or change service terms. Test in an account you control.
