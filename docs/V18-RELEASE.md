# V18 candidate — qualification and configuration

Source revision: `b6fdf0d791b19bf66bd37f1335e6c901094342f2`. Native package version 18.0.0-alpha.1. Isolated qualification build succeeded with 398 native Rust tests, 0 failures, dashboard bundle/contracts, SDK checks and the configured source/dependency gates. Public SDK package metadata remains alpha.2; no new registry upload is claimed. This candidate is not a production or stable certification.

## Configuration

Install using the instructions in the root README and the historical [self-host guide](V17-SELFHOST.md); do not reuse another installation's credentials. In Settings → Connections configure your own Gemini, OpenRouter, Bark and iCloud/Google credentials when applicable. The credential vault needs a dedicated deployment-generated master key, stored separately from backups. Exact calendar selection and OAuth consent must be verified.

In Settings → Models configure monthly budget and reviewed conservative integer micro-USD ceilings for the applicable request kinds/models. For Gemini Live, use exact-model entries `live_session_bounded:MODEL` and `voice_probe_bounded:MODEL` for the whole bounded session, not a per-minute price. Unknown-price requests are blocked when a monetary budget is configured. A budgeted live session limits wall time, input/output samples, turns and output tokens; reconnect is disabled. Reserved charges are conservative estimates, not verified invoices.

OpenRouter is opt-in. The free adapter pins exact model/provider, zero prices, no provider fallback and data-collection-deny/ZDR requirements. Free memory needs two distinct qualified models; alternate generation requires a current benchmark, exact private chat approval and independent Gemini decision review. Group, complex, calendar and media routes remain Gemini. If an unexpected charge is reported, OpenRouter is held for owner review. No paid OpenRouter routing is implied.

## Acceptance

- Execute the 200 synthetic cases with real configured providers; classification is not extraction accuracy or real-account evaluation.
- Test private/group automatic replies, manual takeover, stickers, voice notes, calls and actual iPhone notification receipt with consenting test contacts.
- Verify isolated backup restore with the vault key and migration from the running version.
- Confirm dashboard/backend compatibility and safe rollback before coordinated promotion.

Invoice reconciliation is optional and is not a release gate. No production deployment is claimed.
