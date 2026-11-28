# WhatsApp Copilot — agent instructions

Read docs-site/content/quickstart.md, security.md, mcp.md and operations.md before changing infrastructure.
Build docs with node docs-site/build.mjs; test with node docs-site/test.mjs.
The backend runs one Docker container (Go bridge + Python MCP + optional Node voice). Never start a second WhatsApp session against the same volume. Never commit or print tokens, QR codes, database files, media, calendar contents or auth state.
For local self-hosting: python3 scripts/setup.py install; owner pairs interactively; python3 scripts/setup.py doctor. Never automate the QR scan or move credentials to a remote model. No paid provisioning without explicit owner approval.
MCP defaults to explicit owner-authorized writes. Use tools/list as the source of truth; resolve recipient ambiguity; stable request IDs for supported writes; never retry unknown outcomes. Read-only read_plan is bounded. Gemini receives only scoped facts and availability, never write credentials.
Run Docker build for the complete offline regression suite. No real messages, calls, bookings or destructive tests in CI. Keep source changes separate from the owner's runtime and preserve rollback.
