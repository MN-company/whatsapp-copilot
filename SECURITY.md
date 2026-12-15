# Security policy — Bea V18

This is an unofficial single-owner WhatsApp assistant. Never reuse a production owner's database, paired session, recovery key, access tokens, logs or backups in development or distribution.

Report suspected vulnerabilities privately to the repository owner via GitHub private vulnerability reporting if available; otherwise use an established private contact channel. Do not publish access tokens, chat records, reproduction material containing personal data or exploit details.

Release gates:
- Exact locked Rust build and regression tests; optional telemetry feature check.
- Compiled Linux document sandbox denial and valid Office/PDF processing tests.
- OSV check of public registry package versions, with Git dependencies reviewed separately.
- Trivy scan of the built runtime filesystem, with fixable HIGH/CRITICAL OS findings blocking delivery. Unfixed findings must be reviewed.
- Gitleaks source snapshot and full-history scan before public sharing. Export only allowlisted files from a verified commit; never expose history or private infrastructure.
- Representative synthetic and consented account tests, including no unauthorized sends, exact-chat permissions and revocation. A successful health check is not proof of complete feature qualification.

Short PINs require a device credential. Prefer passkeys or a strong unique password, and maintain an offline recovery key. Back up the volume before upgrading. No assertion of zero vulnerabilities is made.

## V18 security release criteria

All gates require evidence tied to the exact release revision. A synthetic test or healthy runtime does not by itself certify production security.

| Area | Required evidence |
| --- | --- |
| Identity and access | Negative authentication tests, session and passkey revocation, recovery replay denial, scoped API/MCP separation and credential rotation. |
| Web/API | Duplicate/ambiguous authentication headers rejected; CSRF and origin checks; XSS and content-security policy review; bounded inputs, rate limits and authorization on every privileged operation. |
| AI and data boundaries | Prompt-injection fixtures; exact-chat permissions and revocation; no cross-chat memory disclosure or model-authorized dispatch; explicit external provider consent. |
| Files and network | Sandboxed hostile document/media fixtures, path and archive bounds, SSRF and redirect denial, outbound timeouts and least privilege. |
| Supply chain | Locked dependencies, source/history secret scans, runtime image scan, reviewed unresolved vulnerabilities, dependency inventory and reproducible release provenance. |
| Operations and incident response | Redacted logs, security event detection, documented credential rotation, tested rollback and independent disaster recovery. |
| Distribution | Clean-room install, independent owner credentials, no personal data or production configuration, public license review and exact revision validation. |

No unresolved critical or high severity finding may be silently waived. Any unavoidable residual risk needs explicit documented review and acceptance; zero vulnerability guarantees are not made. See [ransomware recovery](docs/V18-RANSOMWARE-RECOVERY.md) for immutable-copy and offline key requirements.

Managed service credential changes require an authenticated, revocable owner session at the configured HTTPS origin. The explicit save action replaces duplicate password entry; credentials remain write-only, verified, revision-bound, rate-limited and encrypted. A stolen valid owner session can now modify integration credentials without separately knowing the owner password; lock or revoke sessions on untrusted devices. Account recovery and password changes retain their separate authentication requirements.

Credential and calendar-selection mutations check the owner session and current account epoch inside the same SQLite transaction as the write, including after any provider verification or integration-lock wait. Runtime diagnostics expose only aggregate free-provider readiness, never keys or chat identifiers.
