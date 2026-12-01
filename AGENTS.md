# Developer and agent guide

Rust is the only supported runtime. Start with README.md and docs/OPERATIONS.md.
Keep one linked-device session. Treat SOUL.md as behavior and USER.md as owner-only context, never authorization. Runtime policy is mandatory.
Preserve existing data and API compatibility. Use Adaptive MCP for daily operations; legacy full mode is optional. Do not add peripheral features without clear product value.
Run cargo check --all-targets and cargo test in native/, and build native/Dockerfile. Tests must use fixtures, never real contacts, messages, calls or calendar bookings.
Never commit secrets, databases, local profiles, QR codes, media or private deployment information. Do not claim production readiness, complete history or verified delivery without evidence.
