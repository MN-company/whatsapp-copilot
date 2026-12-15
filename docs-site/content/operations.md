# Operations and upgrades

Keep the persistent volume and your own private configuration. Back up the volume and verify encrypted restoration before upgrading. Never run volume-destructive commands on a live installation unless you intend to erase state.

## Routine checks

~~~sh
python3 scripts/setup_v15.py doctor
~~~

The installer name is retained for compatibility. Doctor inspects container status. Independently verify the owner dashboard, live pairing and authenticated MCP tools/list, and inspect Guardian and provider status. Use [Guardian and recovery](/docs/guardian/) to understand diagnostics. A successful health check is not full end-to-end certification.

## Troubleshooting

If a build fails, preserve the generated private environment file and volume, then follow the [self-host installation and recovery guide](https://github.com/MN-company/whatsapp-copilot/blob/main/docs/V17-SELFHOST.md). Generate a fresh setup or recovery code locally if needed. Never print codes or session contents in a public log. Do not blindly replay a dispatch with uncertain status.

## Upgrading

Pin and review the source revision, rebuild, and verify credentials, database recovery, current permissions and external delivery on a consenting test account. For immutable image installation, the installer requires a digest and matching source revision; no public prebuilt image is currently asserted. A private OCI image must be qualified independently.

Check the [release criteria](https://github.com/MN-company/whatsapp-copilot/blob/main/docs/V18-RELEASE.md) before relying on automatic operation.

For disaster recovery, follow the [V18 independent recovery guide](https://github.com/MN-company/whatsapp-copilot/blob/main/docs/V18-RANSOMWARE-RECOVERY.md). A rotating off-volume backup is not an immutable independent copy.
