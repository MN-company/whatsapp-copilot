#!/usr/bin/env python3
"""Pull encrypted Bea recovery points onto an independently administered host.
Requires AWS CLI v2 and a Railway READ-ONLY credential profile.
No upload, delete, decryption, or automatic retention is implemented.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import tempfile

ENDPOINT = "https://t3.storageapi.dev"
SLOTS = ("v12/snapshot-a.enc", "v12/snapshot-b.enc")
MAGIC = b"WACOPILOT-ENC1"
MAX = 64 * 1024 * 1024 + 64


def private_dir(path):
    path = Path(path)
    st = path.lstat()
    if not stat.S_ISDIR(st.st_mode) or st.st_uid != os.getuid() or st.st_mode & 0o077:
        raise ValueError("archive directory must be a real owner-only directory")
    return path.resolve(strict=True)


def digest_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def archive(source, destination, expected_size):
    st = source.lstat()
    if not stat.S_ISREG(st.st_mode) or st.st_size != expected_size:
        raise ValueError("download size or type mismatch")
    if not len(MAGIC) + 28 <= st.st_size <= MAX:
        raise ValueError("invalid encrypted archive size")
    with source.open("rb") as f:
        if f.read(len(MAGIC)) != MAGIC:
            raise ValueError("invalid encrypted archive header")
        os.fsync(f.fileno())
    digest = digest_file(source)
    target = destination / (digest + ".enc")
    os.chmod(source, 0o400)
    try:
        # Atomic, no-overwrite publication; identical ciphertext is deduplicated.
        os.link(source, target, follow_symlinks=False)
    except FileExistsError:
        st = target.lstat()
        if not stat.S_ISREG(st.st_mode) or st.st_size != expected_size or digest_file(target) != digest:
            raise ValueError("existing archived recovery point changed")
    fd = os.open(destination, os.O_RDONLY | os.O_DIRECTORY)
    try:
        os.fsync(fd)
    finally:
        os.close(fd)
    return {"sha256": digest, "bytes": expected_size, "authenticated": False}


def aws(profile, operation, *args):
    if operation not in {"head-object", "get-object"}:
        raise ValueError("read-only operations")
    p = subprocess.run(
        ["aws", "--profile", profile, "--endpoint-url", ENDPOINT,
         "--no-cli-pager", "--output", "json", "s3api", operation, *args],
        capture_output=True, timeout=180, check=False,
        env={**os.environ, "AWS_PAGER": "", "AWS_CLI_AUTO_PROMPT": "off"},
    )
    if p.returncode:
        raise RuntimeError(f"{operation} failed (exit {p.returncode})")
    return json.loads(p.stdout)


def pull(bucket, profile, destination):
    if not re.fullmatch(r"[a-z0-9-]{3,63}", bucket):
        raise ValueError("invalid Railway bucket name")
    destination = private_dir(destination)
    results, errors = [], []
    for slot in SLOTS:
        try:
            args = ["--bucket", bucket, "--key", slot]
            meta = aws(profile, "head-object", *args)
            size = meta["ContentLength"]
            etag = meta["ETag"]
            if not isinstance(size, int) or not len(MAGIC) + 28 <= size <= MAX:
                raise ValueError("remote object outside archive size limit")
            if not isinstance(etag, str) or not re.fullmatch(r'"[0-9a-fA-F-]+"', etag):
                raise ValueError("invalid remote ETag")
            with tempfile.TemporaryDirectory(prefix=".bea-pull-", dir=destination) as tmp:
                source = Path(tmp) / "download.enc"
                # Range bounds transfer; If-Match prevents a concurrent slot replacement.
                got = aws(profile, "get-object", *args, "--if-match", etag,
                          "--range", f"bytes=0-{size-1}", str(source))
                if got.get("ETag") != etag or got.get("ContentLength") != size:
                    raise ValueError("download differs from remote metadata")
                results.append({"slot": slot, **archive(source, destination, size)})
        except (OSError, ValueError, KeyError, RuntimeError, subprocess.SubprocessError) as e:
            errors.append({"slot": slot, "error_type": type(e).__name__})
    return {"archived": results, "errors": errors,
            "cryptographic_restore_verified": False, "immutable_storage_verified": False}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bucket", required=True)
    parser.add_argument("--profile", required=True, help="independent read-only AWS CLI profile")
    parser.add_argument("--destination", required=True)
    args = parser.parse_args()
    result = pull(args.bucket, args.profile, args.destination)
    print(json.dumps(result, indent=2))
    return 1 if result["errors"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
