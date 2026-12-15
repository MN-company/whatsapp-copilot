# V18 ransomware recovery — operator runbook

## Threat boundary

The normal encrypted Railway bucket has two writable rotating slots. Off-volume storage is not immutable storage. Railway does not currently provide object versioning or object locks. A compromised production credential can destroy both slots. Do not mark the installation ransomware-ready solely because the worker, hash or SQLite restore drill is green.

## Independent copies

Use a separate operator-controlled host, account and disk, never mounted into Bea's runtime. Create a separate read-only bucket credential in Railway, configure AWS CLI v2 on that host with a dedicated profile, and keep the encryption key (including any retired key still needed) and credential-vault key separately offline. Never copy production write credentials or raw chat databases to a public repository.

```sh
umask 077
mkdir -p "$HOME/bea-recovery"
python3 scripts/v18_backup_pull.py --bucket YOUR_BUCKET --profile bea-recovery-readonly --destination "$HOME/bea-recovery"
```

Schedule this on the independent host at an interval shorter than the external snapshot rotation interval (target one hour). Inspect the JSON result; partial reads are errors, ciphertext hashes do not prove successful decryption. Keep historical recovery points; place copies on disconnected media or storage with independently administered, enforced immutable retention. The pull script never deletes archived copies and does not possess decryption credentials. Its local directory is not WORM storage.

## Restore without network access

Use the matching qualified native binary on an isolated trusted host. Supply the recovery key through the local secure environment (V12_BACKUP_KEY_V2 and optionally V12_BACKUP_KEY), never shell history, screenshots, command arguments, or logs.

```sh
wacopilot-native restore-file /path/to/archived-ciphertext.enc /path/to/new-empty-restore-directory
```

The destination must not exist and must be outside live/legacy state. The offline command runs before service initialization and authenticates AES-GCM, verifies both database hashes and SQLite integrity, opens the application schema and checks V18 settings. It never pairs or connects WhatsApp. It does not restore the separately stored vault key or all infrastructure configuration. Check restored counts and sample synthetic records, vault access, and policy settings before any isolated service test. Keep outbound automation and calls disabled until the owner explicitly approves reconnecting.

## Release gate

- Exact commit passes native, SDK, dashboard, synthetic backup and source/dependency qualification.
- Independent read-only pull works for the real bucket and retains more than two recovery points; verify an older copy after replacing the rotating source in a synthetic test.
- At least one offline authenticated restoration is performed on separate infrastructure without the original bucket or volume; test key recovery and measure RPO/RTO.
- Copy retention is enforced outside production's credential boundary; test production credentials cannot delete the independent recovery points. Never perform destructive tests on live objects.
- Independent vault-key escrow, account re-pairing, and permission/revocation drill completed.

Until these conditions are evidenced, ransomware readiness remains unverified. No paid storage or separate infrastructure is provisioned by this source change.
