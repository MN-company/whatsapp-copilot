# V18 candidate — qualification and configuration

Source revision: `35251e35eb0b1458856cd19ff3e1551045e8dc3a`. The preceding security revision passed 406 native tests. This candidate adds strict manifest input checks and the self-host installer correction; exact revision qualification is pending. Native package version 18.0.0-alpha.1. The preceding revision passed the dashboard bundle/contracts, SDK checks and configured source/dependency gates. Public SDK package metadata remains alpha.2; no new registry upload is claimed. This candidate is not a production or stable certification.

## Configuration

Install using the instructions in the root README and the historical [self-host guide](V17-SELFHOST.md); do not reuse another installation's credentials. In Settings → Connections configure your own Gemini, OpenRouter, Bark and iCloud/Google credentials when applicable. The credential vault needs a dedicated deployment-generated master key, stored separately from backups. Exact calendar selection and OAuth consent must be verified.

In Settings → Models configure monthly budget and reviewed conservative integer micro-USD ceilings for the applicable request kinds/models. For Gemini Live, use exact-model entries `live_session_bounded:MODEL` and `voice_probe_bounded:MODEL` for the whole bounded session, not a per-minute price. Unknown-price requests are blocked when a monetary budget is configured. A budgeted live session limits wall time, input/output samples, turns and output tokens; reconnect is disabled. Reserved charges are conservative estimates, not verified invoices.

OpenRouter is opt-in. The free adapter pins exact model/provider, zero prices, no provider fallback and data-collection-deny/ZDR requirements. Free memory needs either two distinct qualified free models, or one qualified free extractor plus independent Gemini Decision review in explicitly enabled hybrid mode; alternate generation requires a current benchmark, exact private chat approval and independent Gemini decision review. Group, complex, calendar and media routes remain Gemini. If an unexpected charge is reported, OpenRouter is held for owner review. No paid OpenRouter routing is implied.

## Acceptance

- Execute at least 200 independently reviewed cases with real configured providers. The bundled 36-case fixture set is regression coverage only; classification is not extraction accuracy or real-account evaluation.
- Test private/group automatic replies, manual takeover, stickers, voice notes, calls and actual iPhone notification receipt with consenting test contacts.
- Verify isolated backup restore with the vault key and migration from the running version.
- Confirm dashboard/backend compatibility and safe rollback before coordinated promotion.

Invoice reconciliation is optional and is not a release gate. This document certifies only isolated qualification; actual production deployment and real-account acceptance are separate gates.

See [Ransomware recovery](V18-RANSOMWARE-RECOVERY.md) and [Security policy](../SECURITY.md) for independent encrypted backups, offline restore and release security gates.

The installer now generates an independent vault key, enables passkeys, disables retired local decision modes and leaves retrospective provider processing disabled by default.
