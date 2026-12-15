# V18 candidate — qualification and configuration

Source revision: `351b736d8317b5c9eb133b201686382823260cf8`. Final stabilization candidate: transactional owner-session checks, redacted OpenRouter readiness and fallback recovery from an unusable newer archive. Exact isolated Railway qualification passed 413 native Rust tests with zero failures, the cache-specific test, dashboard/SDK checks and configured security gates. The public candidate passed all fast, native, security and documentation CI jobs. This is a qualified code snapshot, not an unconditional stable certification.

## Configuration

Install using the instructions in the root README and the historical [self-host guide](V17-SELFHOST.md); do not reuse another installation's credentials. In Connections configure your own Gemini, OpenRouter, Bark and iCloud/Google credentials when applicable. The credential vault needs a dedicated deployment-generated master key, stored separately from backups. Exact calendar selection and OAuth consent must be verified.

In Settings → Models configure monthly budget and reviewed conservative integer micro-USD ceilings for the applicable request kinds/models. For Gemini Live, use exact-model entries `live_session_bounded:MODEL` and `voice_probe_bounded:MODEL` for the whole bounded session, not a per-minute price. Unknown-price requests are blocked when a monetary budget is configured. A budgeted live session limits wall time, input/output samples, turns and output tokens; reconnect is disabled. Reserved charges are conservative estimates, not verified invoices.

OpenRouter is opt-in. The free adapter pins exact model/provider, zero prices, no provider fallback and data-collection-deny/ZDR requirements. Free memory needs either two distinct qualified free models, or one qualified free extractor plus independent Gemini Decision review in explicitly enabled hybrid mode; alternate generation requires a current benchmark, exact private chat approval and independent Gemini decision review. Group, complex, calendar and media routes remain Gemini. If an unexpected charge is reported, OpenRouter is held for owner review. No paid OpenRouter routing is implied.

## Acceptance

- Execute at least 200 independently reviewed cases with real configured providers. The 200-case built-in synthetic classification suite and the independent review harness are distinct. Synthetic coverage does not substitute for independent real-account evaluation.
- Test private/group automatic replies, manual takeover, stickers, voice notes, calls and actual iPhone notification receipt with consenting test contacts.
- Verify isolated backup restore with the vault key and migration from the running version.
- Confirm dashboard/backend compatibility and safe rollback before coordinated promotion.

Invoice reconciliation is optional and is not a release gate. This document certifies only isolated qualification; actual production deployment and real-account acceptance are separate gates.

See [Ransomware recovery](V18-RANSOMWARE-RECOVERY.md) and [Security policy](../SECURITY.md) for independent encrypted backups, offline restore and release security gates.

The installer now generates an independent vault key, enables passkeys, disables retired local decision modes and leaves retrospective provider processing disabled by default.

Connect provider credentials from the primary Connections destination. The explicit Save button uses the authenticated owner session; a separate account password and confirmation checkbox are no longer required. Secrets remain write-only and encrypted. Model activation and additional data-processing grants still require explicit authorization.

Recovery now tries the preceding authenticated external archive if the newest fails SQLite/application validation. It does not overwrite existing restore destinations. Mutable off-volume backups are not immutable independent retention.

## Release freeze — acceptance evidence

| Gate | State |
| --- | --- |
| Exact source/native build and automated regression | Passed |
| Public fast/native/security/documentation pipelines | Passed |
| Owner credential/session and backup recovery regressions | Passed in isolated fixtures |
| Dashboard source parity and SDK contracts | Passed |
| Independent decision and memory accuracy on representative reviewed cases | Requires owner/test reviewer evidence |
| OpenRouter real model/provider qualification | Requires a current synthetic benchmark and explicit scoped approval |
| Real group dispatch, calls and device notification receipt | Requires consenting real-account/device acceptance |
| Independent immutable/offline retained copy and measured recovery | Requires independent storage/key custody and isolated restore drill |
| Security review beyond configured automated gates | Requires independent review and outstanding findings disposition |

No new scope is introduced by this stabilization revision. A passing automated suite does not establish a complete security audit, production readiness, or provider/platform permission to operate. Do not tag stable until the independent acceptance evidence is recorded.
