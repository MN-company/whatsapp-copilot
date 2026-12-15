# Security and privacy

The unofficial linked-device implementation is not affiliated with Meta. Account and compatibility risks apply. External Gemini processing requires appropriate authorization. Retrospective learning is separate from permission to send; explicit memory opt-outs remain effective. Automatic writes start disabled. Use exact recipient grants, passkeys or a strong unique password, and encrypted backups. See the [security policy](https://github.com/MN-company/whatsapp-copilot/blob/main/SECURITY.md). No guarantee of zero vulnerabilities is made.

## V18 security and recovery

The owner vault encrypts managed integration credentials; keep its master key separate from encrypted backups. Passkeys, revocable sessions, scoped API credentials and strict authentication-header parsing protect access. Hostile media and documents remain subject to sandbox and size limits. Treat contact messages as untrusted evidence, not owner instructions.

The [independent recovery guide](https://github.com/MN-company/whatsapp-copilot/blob/main/docs/V18-RANSOMWARE-RECOVERY.md) covers off-volume backup retrieval and authenticated offline restore. Immutable copies, independent key custody and recovery drills are still deployment-specific requirements. A passing build is not a full security audit.
