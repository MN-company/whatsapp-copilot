# MCP interface

Streamable HTTP, authenticated with Authorization: Bearer <your token>. Full endpoint /mcp; compact endpoint /mcp/compact. Use initialize, then tools/list, and only call a name/schema returned by that endpoint. The exact reference catalog is published as [tools.json](/tools.json); the live authenticated tools/list remains authoritative. The reference profile has 94 tools with Gemini configured and 58 in compact mode. Compact mode retains direct writes and provides bounded read-only discovery, not an arbitrary code interpreter.

## First safe calls

~~~json
{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"connection_status","arguments":{}}}
~~~

~~~json
{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"tool_search","arguments":{"query":"voice","limit":5}}}
~~~

Use resolve_contact before a person-specific operation. Do not infer identity from a name if there are multiple matches. Read context, including message IDs and freshness. A live connection does not imply complete historical coverage.

## Programmatic reads

read_plan accepts up to 12 bounded read-only steps with optional projected fields and scalar references to previous unambiguous results. It does not run code, network requests chosen by the model, arbitrary downloads, or writes. It reports truncation, failures and non-atomic snapshots.

## Write safety

Use separate tools for send_reply, native controls and calls. Obtain explicit owner authorization for the actual recipient and objective; use stable request IDs where supported. Never repeat an operation with unknown outcome. Reconcile state via send_status or operation_status. set_outbound_pause blocks new WhatsApp writes and outbound calls, not external tools or an already admitted action. Consult the live tool annotations and schemas for required parameters.

Voice proposals stay pending until owner approval and exclusive claim in action_resolve; the actual external action is executed using a separate authorized client integration. Report the external ID only after success, or mark unknown and do not retry automatically.
