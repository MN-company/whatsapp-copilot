# Install with an AI agent

The website is safe to read without connecting any account. An agent should first read this file, [quickstart.md](/docs/quickstart.md), [security.md](/docs/security.md) and [cloud.md](/docs/cloud.md) if hosting remotely. Use tools.json to plan calls; use authenticated tools/list to verify exact runtime schemas.

## Agent execution contract

1. Ask the owner where to install (local by default); confirm Git, Docker Compose v2 and Python 3. Do not spend money or provision cloud resources without approval.
2. Clone https://github.com/MN-company/whatsapp-copilot.git, checkout the release tag and inspect scripts/setup.py and compose.selfhost.yaml before executing. If cloning fails, report the error; do not pretend to have installed it.
3. Run python3 scripts/setup.py install. Never print .env, send secrets to a model, or write them to logs.
4. Ask the human to run python3 scripts/setup.py pair in an interactive terminal if not already paired. Never automate the scan.
5. Run python3 scripts/setup.py doctor and inspect JSON. Exit 0 means ready; exit 2 means investigate, not success.
6. Connect the owner's MCP client to the loopback endpoint or its authenticated tunnel; verify tools/list, connection_status and feature availability. No real sends or calls as smoke tests.
7. For optional Gemini and iCloud, request that the owner sets credentials directly in the secret store, then follow voice-calendar.md. Do not enable all calendars without owner approval.

Install prompt: "Read the documentation and installation skill at this website, inspect the pinned V11 source, install WhatsApp Copilot locally using its setup CLI, keep credentials private, stop for human pairing, and verify with doctor. Do not send messages or make calls."

The machine-readable install manifest is [/install.json](/install.json) and the reusable agent skill is [/skills/install-whatsapp-copilot/SKILL.md](/skills/install-whatsapp-copilot/SKILL.md). The docs are static and no sign-in is required. The repository is public.
