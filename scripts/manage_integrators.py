#!/usr/bin/env python3
"""Owner-only integration key provisioning. No API or production secrets in arguments.
Run on the trusted server with access to the existing state directory.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import stat
import tempfile
import time
import fcntl

SCOPES = ("status", "messages:read", "messages:send", "media:read", "media:send", "webhooks:status", "usage")
ID = re.compile(r"[0-9a-f]{16}\Z")
CHAT = re.compile(r"[0-9]+(?:-[0-9]+)?@(?:s\.whatsapp\.net|g\.us|lid)\Z")

def private_dir(root):
    root = Path(root).resolve(strict=True)
    if not (root / "copilot-rust.db").is_file() or root in (Path("/"), Path("/data")):
        raise ValueError("use the existing isolated Bea state directory")
    if stat.S_IMODE(root.stat().st_mode) & 0o077:
        raise ValueError("state directory must be private")
    directory = root / "rest-integrators"
    directory.mkdir(mode=0o700, exist_ok=True)
    st = directory.lstat()
    if not stat.S_ISDIR(st.st_mode) or stat.S_IMODE(st.st_mode) & 0o077:
        raise ValueError("integration directory must be private and not a symlink")
    return directory

def read_record(directory, key_id):
    if not ID.fullmatch(key_id):
        raise ValueError("invalid integration ID")
    path = directory / (key_id + ".json")
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    with os.fdopen(fd, "rb") as f:
        st = os.fstat(f.fileno())
        if not stat.S_ISREG(st.st_mode) or stat.S_IMODE(st.st_mode) & 0o077 or st.st_size > 32768:
            raise ValueError("invalid private key record")
        return json.loads(f.read(32769))

def save(directory, key_id, record):
    path = directory / (key_id + ".json")
    fd, temporary = tempfile.mkstemp(prefix=".key-", dir=directory)
    try:
        with os.fdopen(fd, "w") as f:
            json.dump(record, f, separators=(",", ":"))
            f.flush()
            os.fsync(f.fileno())
        os.replace(temporary, path)
        dfd = os.open(directory, os.O_RDONLY | os.O_DIRECTORY)
        try:
            os.fsync(dfd)
        finally:
            os.close(dfd)
    finally:
        if os.path.exists(temporary):
            os.unlink(temporary)

def issue(key_id):
    token = f"bea_{key_id}.{secrets.token_hex(32)}"
    return token, hashlib.sha256(token.encode()).hexdigest()

def run(args, directory):
    if args.action == "list":
        for path in sorted(directory.glob("*.json")):
            if not ID.fullmatch(path.stem):
                continue
            r = read_record(directory, path.stem)
            print(json.dumps({"id": path.stem, "enabled": r["enabled"], "scopes": r["scopes"],
                              "chat_count": len(r["chats"]), "daily_limit": r["daily_limit"],
                              "expires_unix": r["expires_unix"]}))
        return
    if args.action == "create":
        if len(set(args.chat)) > 100 or any(len(c) > 128 or not CHAT.fullmatch(c) for c in args.chat):
            raise ValueError("supply at most 100 exact canonical chat JIDs")
        if not 1 <= args.daily_limit <= 100000 or not 1 <= args.days <= 365:
            raise ValueError("invalid quota or validity")
        if not args.scope:
            raise ValueError("select at least one scope")
        if len(list(directory.glob("*.json"))) >= 100:
            raise ValueError("maximum 100 integration records; review revoked records offline")
        key_id = secrets.token_hex(8)
        while (directory / (key_id + ".json")).exists():
            key_id = secrets.token_hex(8)
        token, digest = issue(key_id)
        save(directory, key_id, {"digest": digest, "enabled": True,
             "scopes": sorted(set(args.scope)), "chats": sorted(set(args.chat)),
             "daily_limit": args.daily_limit, "expires_unix": int(time.time()) + args.days * 86400})
        print(token)
        return
    record = read_record(directory, args.id)
    if args.action == "revoke":
        record["enabled"] = False
        save(directory, args.id, record)
        print("revoked", args.id)
    elif args.action == "rotate":
        if not record["enabled"] or record["expires_unix"] <= int(time.time()):
            raise ValueError("cannot rotate a revoked or expired key")
        token, record["digest"] = issue(args.id)
        save(directory, args.id, record)
        print(token)

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--state", required=True)
    sub = parser.add_subparsers(dest="action", required=True)
    create = sub.add_parser("create")
    create.add_argument("--scope", action="append", choices=SCOPES, default=[])
    create.add_argument("--chat", action="append", default=[])
    create.add_argument("--daily-limit", type=int, default=100)
    create.add_argument("--days", type=int, default=30)
    for action in ("revoke", "rotate"):
        sub.add_parser(action).add_argument("id")
    sub.add_parser("list")
    args = parser.parse_args()
    directory = private_dir(args.state)
    lock = os.open(directory / ".admin.lock", os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    with os.fdopen(lock, "r+") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        run(args, directory)

if __name__ == "__main__":
    main()
