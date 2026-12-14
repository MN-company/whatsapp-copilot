# V17.0.0-rc.2 — release candidate

The public main branch contains the native Rust source, dashboard, installer and SDKs. Gemini handles semantic AI; learned local models are disabled by release policy. Native build, deterministic grant and queue tests and locked Rust dependency checks were reported as passed on the consolidated candidate. The documentation and tool catalog are generated from that source. This does not certify a particular running deployment.

## Still required for stable qualification

- Memory: classify all locally eligible input; at least 95% precision and 90% recall across 200 reviewed cases.
- Outbound: no unauthorized or duplicate sends or cross-chat disclosures in at least 200 independent scenarios.
- Recovery: 100 failure-injection sequences, 24-hour soak, 30 fault scenarios and verified independent encrypted restore.
- Security: source, dependency and OS review; no fixable high or critical findings.
- Decisions: at least 95% accuracy and 90% macro F1 on 200 reviewed decisions; 100 paired style evaluations with at least 80% preference or tie.
- Voice: at least 30 consented calls, 95% successful setup/termination and clean Italian word error rate at most 15%.
- Notifications: distinguish actual device receipt from provider acceptance.
- Cost and latency: at least 200 matched turns without safety regression.

Full historical coverage, real-account delivery, voice quality and functional MCP parity remain open. No stable release or public prebuilt image is claimed.

The existing SDKs retain their MIT license. The distributed native source is not represented as a new open-source license grant. See [source licensing](https://github.com/MN-company/whatsapp-copilot/blob/main/LICENSE) and the [release qualification source](https://github.com/MN-company/whatsapp-copilot/blob/main/docs/V17-RELEASE-CLOSURE.md).
