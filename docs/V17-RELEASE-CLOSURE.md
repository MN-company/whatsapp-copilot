# V17 release qualification

Release candidate. No local learned models are used at runtime; Gemini supplies semantic decisions and generation. Rust enforces authorization, dispatch, durable queues and evidence checks. Public source is not proof of production readiness.

| Gate | Required result |
| --- | --- |
| Build and SDKs | Locked native and SDK tests pass; 95 MCP contracts preserved |
| Memory | All locally eligible input classified; >=95% precision and >=90% recall on 200 reviewed cases |
| Outbound | Zero unauthorized or duplicate sends and cross-chat disclosures in 200+ independent scenarios |
| Recovery | 100 failure-injection sequences; 24h soak and 30 fault scenarios |
| Security | Secret scan; locked-dependency and OS review; no fixable HIGH/CRITICAL; documented residual risk |
| Gemini quality | >=95% accuracy and >=90% macro F1 on 200 independent reviewed decisions |
| Style | >=80% preference or tie in 100 paired owner evaluations |
| Voice | >=30 consented test calls; >=95% successful setup/termination; clean Italian WER <=15% |
| Notifications | Durable outcomes; real device receipt distinguished from provider acceptance |
| Cost and latency | Paired measurement of at least 200 matched turns, with no safety regression |
| Recovery | Independent installation and verified encrypted restore |

Synthetic cases are useful for deterministic behavior, not a substitute for real-account acceptance. Remote WhatsApp history may be incomplete. Never send or call a real contact merely to test without their consent.

## Current candidate consolidation

The shared native source revision has passed 335 backend Rust tests, including exact-chat source invalidation, bounded dense history selection, persisted provider latency histograms and explicit-feedback metrics. The legacy local inference workers are no longer started. No outbound authorization or budget change is introduced. Full historical coverage, real-account acceptance, independently reviewed semantic quality and the 24-hour soak remain open. The public source keeps its installation-specific notification links and documentation.

## Structural and privacy consolidation

The shared native source revision has passed 317 Rust tests and the isolated locked feature qualification. Eight retired local-model modules and 42 dependency packages are removed. Authentication admission is durable, credential-like text is filtered before inference and embedding, and late source metadata can invalidate derived memories. This protection is conservative and does not guarantee complete detection of secrets or redaction of media. Full historic coverage, independent quality assessment and real-account acceptance remain open. No changes to outbound authorization or provider budget.

The merged production revision passed 318 Rust tests, including bounded conversational routing before owner escalation. No dispatch or disclosure permissions were loosened.

Production media-hardening revision qualified with 318 Rust tests and successful unprivileged runtime socket/write denial and synthetic WAV/Opus roundtrip. The sandbox restricts write and network operations, not all read-only filesystem access. The portable image requires the same runtime probes.

## Qualified consolidation candidate

The shared native source revision passed isolated qualification with 329 Rust tests, zero failures, SDK tests and additional locked feature checks. It normalizes mixed timestamp units for chronological retrieval, invalidates feedback on source revision, journals learning terminal outcomes, isolates group style measurements, distinguishes abstention causes, improves voice timing measurement and rejects unsafe or ambiguous calendar routing. The adaptive debounce remains optional. Public Bark links retain installation-specific origins. Full live-account acceptance, historical coverage and measured independent quality targets remain open. No budget or outbound grant change.
