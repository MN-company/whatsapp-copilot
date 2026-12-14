# Guardian, notifications and recovery

Guardian supervises local workers, records incidents and observes provider circuits, queue and resource pressure. A fresh source install enables bounded local recovery using the compatibility setting `V14_GUARDIAN_RECOVERY=1`. Without it Guardian observes only.

## Recovery boundaries

A failure can trigger bounded restart or backoff for eligible local workers. Optional maintenance yields under resource pressure. Optional provider recovery probes require separate configuration (`V15_GUARDIAN_PROVIDER_PROBES=1`), an eligible provider circuit and budget; the persistent probe limit is four per day with at least 15 minutes between attempts.

Guardian does not bypass permission gates, resend uncertain messages, or prove that a provider or WhatsApp session works merely because a process is running. An incident is recovered only with relevant observed evidence.

## Inspect status

Use [copilot_runtime](/docs/tools/#tool-copilot_runtime) for Guardian state, incident journal, memory coverage, queues and provider diagnostics. Use [system_diagnostics](/docs/tools/#tool-system_diagnostics) for aggregate latency and index metrics without message text. Owner notifications can use a configured Bark integration; provider acceptance is separate from actual phone receipt.

## Verify recovery

Use a clean fixture or consenting test account. Check local process status, authenticated access, WhatsApp pairing, queue state and independent encrypted backup restoration. If a dispatch outcome is uncertain, reconcile before any new send. The full fault-injection, soak, notification and restore targets are recorded in [release qualification](/docs/release/).
