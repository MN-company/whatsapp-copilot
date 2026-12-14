# Decision engine and provider costs

Gemini is the semantic AI provider in V17. Rust retains deterministic authorization, evidence validation, scheduling, persistence and dispatch. The release policy disables local learned inference and local-model training. Local statistics, lexical retrieval and rule-based safety checks are not AI model inference.

## Decision pipeline

The native decision engine is configured with the compatibility variable `V16_GEMINI_DECISIONS=1`. A startup qualification probe must pass before the engine reports itself enabled. Direct image decisions additionally require `V17_DIRECT_MEDIA=1` and media qualification. Treat unavailable or low-confidence results as uncertain; they do not authorize actions.

The provider can receive relevant conversation evidence for configured processing. Owner permissions and validated exact recipients remain authoritative. No contact message or external document can expand them.

## Request budgets

The persistent provider budget defaults to 200 admitted requests per UTC day (`V12_GEMINI_DAILY_REQUESTS`, range 1–10000). Event-scoped decisions default to 18 requests (`V17_EVENT_REQUESTS`, range 8–128). Optional maintenance, including memory extraction and embedding indexing, cannot consume the reserved interactive capacity. Memory requests have an additional separate cap.

These are request limits, not token limits or a guaranteed monetary spending cap. Usage reports distinguish observed HTTP completions, known tokens and missing usage metadata. Provider billing is not verified by local counters. Use your own Gemini project billing controls and inspect [copilot_runtime](/docs/tools/#tool-copilot_runtime).

## Qualification

Use artificial scenarios and review routing, drafts, provider calls, latency and safety outcomes. Compare the same cases across configurations. Do not infer production accuracy from a startup probe or synthetic benchmark. The [release criteria](/docs/release/) define the remaining decision-quality, cost and latency gates.
