# V18.0.0-alpha.1 — development candidate

The public main branch contains the V18 native Rust backend, owner dashboard, installer and SDKs. The matching source revision passed isolated Railway qualification with 409 Rust tests and zero failures. The public code snapshot passed fast, native and security GitHub Actions jobs. These are build and regression results, not full production certification.

## What's included

- Owner-controlled credential vault and calendar selection.
- Economy-first model routing, bounded monetary reservations and optional qualified free-model extraction with independent review.
- Self-chat commands, local projects, group memory review and declarative extensions.
- Independent encrypted backup pull, authenticated offline restore and stricter HTTP authentication, memory permission revocation and backup validation.

## Acceptance gates still open

- Memory: classify locally eligible input and measure precision and recall on at least 200 independently reviewed cases. Remote WhatsApp history remains a separate limitation.
- Outbound: no unauthorized or duplicate sends or cross-chat disclosures in at least 200 independent scenarios.
- Recovery: failure injection, sustained soak, independent immutable retention, offline key custody and full recovery on an isolated host.
- Security: full access-control, web/API, AI, privacy, infrastructure, dependency and incident-response review; no unresolved high or critical findings.
- Decisions: at least 95% accuracy and 90% macro F1 on 200 reviewed decisions; paired style evaluations and cost/latency comparison.
- Voice and notifications: consenting real-account calls, delivery and actual device receipt, not just provider acceptance.
- Distribution: clean-room install, exact revision alignment and compatibility checks.

No stable release or public prebuilt image is claimed. The existing SDKs retain their MIT license; the native source is distributed under the existing source policy. See [V18 release notes](https://github.com/MN-company/whatsapp-copilot/blob/main/docs/V18-RELEASE.md) and [security policy](https://github.com/MN-company/whatsapp-copilot/blob/main/SECURITY.md).
