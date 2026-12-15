# Bea — WhatsApp Copilot

**V18.0.0-alpha.1 — development candidate.** Native Rust backend, owner dashboard, and self-hosted installation. The existing V17 main branch remains the previous public candidate until coordinated promotion.

Bea is a personal WhatsApp assistant with exact-chat delegation, source-backed memory proposals, human takeover, voice and media handling, and calendar availability. This snapshot adds:

- Credential configuration in the owner dashboard, encrypted credential vault, and explicit calendar selection.
- Budget-aware Gemini/OpenRouter generation, exact-model spending ceilings, optional qualified zero-cost memory providers, and a benchmark harness for at least 200 independently reviewed cases.
- Owner self-chat commands, draft-only voice and attachment instructions, local projects and appointment simulations.
- Revision-bound local declarative command extensions (read-only SDK; no marketplace or executable plugins).
- Authenticated offline backup restore, independent backup pull, strict HTTP authentication parsing.
- Group-memory controls, queue admission and diagnostics, durable push checkpoint, and bounded voice-session reservations.

## Install the candidate

Use a dedicated Linux host, Docker Compose v2, Python 3.10+, your own WhatsApp account, and a DNS hostname.

```sh
git clone --branch v18/candidate https://github.com/MN-company/whatsapp-copilot.git
cd whatsapp-copilot
python3 scripts/setup_v15.py install --domain bea.example.com
```

See [V18 release and setup notes](docs/V18-RELEASE.md). The installer generates independent credentials; automatic outbound writes and call answers start disabled. Never copy another account's data or credentials.

## Qualification

The preceding candidate passed the isolated Railway qualification build, including 406 Rust tests, SDK/JavaScript checks and source/dependency scans. Exact qualification of the installer and backup-input follow-up is pending. This is not a certification of live WhatsApp delivery, complete remote history, provider accuracy, device notification receipt, or actual voice calls. No stable release or public image is claimed.

The REST v1 SDK clients retain their independent public alpha.2 package versions and MIT licenses. The native source is distributed for inspection under the existing source policy, not a new open-source license grant. See [LICENSE](LICENSE). Bea is unofficial and not affiliated with Meta; account and compatibility risks apply. External AI processing needs separate authorization.

[Release notes](docs/V18-RELEASE.md) · [SDKs](sdk/README.md) · [Security](SECURITY.md)
