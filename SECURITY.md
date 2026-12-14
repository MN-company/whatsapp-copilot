# Security policy — Wako Pilot V17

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
