# MCP interface

Use the HTTPS endpoint `/mcp/full` on your own instance with its separate COPILOT_MCP_TOKEN as bearer authentication. Do not use the operator or backup token.

## Choose the endpoint

- `/mcp/full`: all 95 native tool contracts.
- `/mcp/adaptive`: 23 native core tools plus the call_tool dispatcher. Discover additional in-scope tools with tool_search; some peripheral tools are full-only.
- `/mcp`: default endpoint; it may select the adaptive interface if the compatibility setting is enabled.

The JSON-RPC endpoint accepts POST. Initialize, then request tools/list and inspect the server version and actual advertised tools. Supported negotiated protocol versions include 2025-03-26, 2025-06-18 and 2025-11-25. The public catalog is generated from the native source; the live authenticated tools/list is authoritative for the running build.

## Safe agent workflow

Read [assistant_guide](/docs/tools/#tool-assistant_guide). Resolve ambiguous identities before reading or writing. Retrieve context through [reply_context](/docs/tools/#tool-reply_context); prepare drafts for review where appropriate. A tool name, read-only annotation or discovery result does not grant authorization. Keep tokens out of prompts and logs. Verify uncertain outcomes before any new action.

[Tool explorer](/docs/tools/) · [JSON contracts](/tools.json) · [Markdown reference](/docs/tools.md)
