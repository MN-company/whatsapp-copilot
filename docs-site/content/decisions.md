# Decision engine and provider costs

Gemini is the default semantic AI provider in V18. Optional OpenRouter routes are disabled until qualified and explicitly approved. Rust retains deterministic authorization, evidence validation, scheduling, persistence and dispatch. The release policy disables local learned inference and local-model training. Local statistics, lexical retrieval and rule-based safety checks are not AI model inference.

## Decision pipeline

The native decision engine is configured with the compatibility variable `V16_GEMINI_DECISIONS=1`. A startup qualification probe must pass before the engine reports itself enabled. Direct image decisions additionally require `V17_DIRECT_MEDIA=1` and media qualification. Treat unavailable or low-confidence results as uncertain; they do not authorize actions.

The provider can receive relevant conversation evidence for configured processing. Owner permissions and validated exact recipients remain authoritative. No contact message or external document can expand them.

## Request budgets

The persistent provider budget defaults to 200 admitted requests per UTC day (`V12_GEMINI_DAILY_REQUESTS`, range 1–10000). Event-scoped decisions default to 18 requests (`V17_EVENT_REQUESTS`, range 8–128). Optional maintenance, including memory extraction and embedding indexing, cannot consume the reserved interactive capacity. Memory requests have an additional separate cap.

These request limits remain distinct from the optional V18 monthly monetary budget. Configure conservative exact-model micro-USD ceilings in Settings → Models. Unknown prices block requests when that budget is enabled; reservations are estimates, not verified invoices. Usage reports distinguish observed HTTP completions, known tokens and missing usage metadata. Provider billing is not verified by local counters. Use your own Gemini project billing controls and inspect [copilot_runtime](/docs/tools/#tool-copilot_runtime).

## Qualification

Use artificial scenarios and review routing, drafts, provider calls, latency and safety outcomes. Compare the same cases across configurations. Do not infer production accuracy from a startup probe or synthetic benchmark. The [release criteria](/docs/release/) define the remaining decision-quality, cost and latency gates.

## Economy-first routing

Routine generation starts with the cheapest qualified configured model. Subjective complexity alone does not promote to a stronger model. Optional zero-cost memory extraction requires qualified independent review; hybrid mode uses a qualified free extractor and independent Gemini Decision review. Free alternate reactive generation needs exact-chat approval and current qualification. Providers may receive only the authorized context; no automatic permission expansion is implied.
