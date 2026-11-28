"""Private SQLite snapshots and offline restore drills; never starts WhatsApp."""
import contextlib
import hashlib
import json
import os
import re
import shutil
import sqlite3
import tempfile
import time
import uuid
from pathlib import Path

# Sessions are intentionally not restored: stale browser tokens must not revive.
# Baileys multi-file credentials require a separate, encrypted volume backup.
EXCLUDED = ("dashboard_sessions.sqlite3", "voice-auth/", "store/receipt-retry/")
EXTRA_DATABASES = {"voice.sqlite3"}


def database_name(name):
    return Path(name).name == name and (name.endswith(".db") or name in EXTRA_DATABASES)


def database_files(folder):
    folder = Path(folder)
    return sorted(p for p in folder.iterdir() if database_name(p.name) and p.is_file()) if folder.is_dir() else []


def sha256(path):
    h = hashlib.sha256()
    with Path(path).open("rb") as f:
        for b in iter(lambda: f.read(1048576), b""):
            h.update(b)
    return h.hexdigest()


def counts(c):
    names = [r[0] for r in c.execute("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%'")]
    return {n: c.execute('SELECT count(*) FROM "'+n+'"').fetchone()[0] for n in names
            if re.fullmatch('[A-Za-z_][A-Za-z_0-9]*', n)}


def backup(state, store):
    state, store = Path(state), Path(store)
    parent = state / "backups"
    parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    out = parent / (time.strftime("%Y%m%d-%H%M%S")+"-"+uuid.uuid4().hex[:8])
    out.mkdir(mode=0o700)
    manifest = {"schema_version": 2, "created_at": time.time(), "databases": [],
                "scope": "atomic SQLite snapshots per database; source/index may represent adjacent instants",
                "excluded": list(EXCLUDED), "off_volume": False}
    folders = [state, store]
    if os.environ.get("SEMANTIC_INDEX_DIR"):
        folders.append(Path(os.environ["SEMANTIC_INDEX_DIR"]))
    try:
        for folder in folders:
            for p in database_files(folder):
                target = out / p.name
                if target.exists():
                    raise ValueError("Duplicate backup name")
                fd = os.open(target, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600)
                os.close(fd)
                with contextlib.closing(sqlite3.connect(p.resolve().as_uri()+"?mode=ro", uri=True, timeout=20)) as source, contextlib.closing(sqlite3.connect(target)) as restored:
                    source.backup(restored)
                    if restored.execute("PRAGMA integrity_check").fetchone()[0] != "ok":
                        raise ValueError("Backup integrity failed")
                    table_counts = counts(restored)
                manifest["databases"].append(dict(file=p.name, sha256=sha256(target), counts=table_counts))
        if not manifest["databases"]:
            raise ValueError("No databases to back up")
        fd = os.open(out/"manifest.json", os.O_CREAT|os.O_EXCL|os.O_WRONLY, 0o600)
        with os.fdopen(fd,"w") as file:
            json.dump(manifest,file,indent=2)
        return {"directory":str(out),"databases":len(manifest["databases"]),"verified":True,
                "coverage":[e["file"] for e in manifest["databases"]],"excluded":list(EXCLUDED),"off_volume":False}
    except BaseException:
        shutil.rmtree(out,ignore_errors=True)
        raise


def drill(backup_dir,target=None):
    directory=Path(backup_dir).resolve()
    manifest=json.loads((directory/"manifest.json").read_text())
    if manifest.get("schema_version",1) not in (1,2):
        raise ValueError("Unsupported backup schema")
    entries=manifest["databases"]
    if not entries or len({e["file"] for e in entries}) != len(entries):
        raise ValueError("Invalid backup manifest")
    results=[]
    temporary=tempfile.TemporaryDirectory(prefix="whatsapp-offline-restore-") if target is None else None
    target=Path(temporary.name if temporary else target)
    target.mkdir(mode=0o700,parents=True,exist_ok=True)
    # Restore drill is never an in-place restore and never replaces an existing DB.
    if any((target/e["file"]).exists() for e in entries if database_name(e["file"])):
        raise ValueError("Restore target must not contain backup databases")
    try:
        for entry in entries:
            name=entry["file"]
            if not database_name(name):
                raise ValueError("Unsafe backup manifest")
            source=directory/name
            if source.is_symlink() or sha256(source)!=entry["sha256"]:
                raise ValueError("Backup hash mismatch")
            dest=target/name
            fd=os.open(dest,os.O_CREAT|os.O_EXCL|os.O_WRONLY,0o600)
            with os.fdopen(fd,"wb") as out,source.open("rb") as src:
                shutil.copyfileobj(src,out)
            with contextlib.closing(sqlite3.connect(dest)) as c:
                if c.execute("PRAGMA integrity_check").fetchone()[0]!="ok":raise ValueError("Restored integrity failed")
                if counts(c)!=entry["counts"]:raise ValueError("Restored row counts differ")
                if c.execute("PRAGMA foreign_key_check").fetchone() is not None:raise ValueError("Restored foreign-key consistency failed")
                fts=[r[0] for r in c.execute("SELECT name FROM sqlite_master WHERE type='table' AND sql LIKE '%USING fts5%'")]
                for n in fts:
                    if re.fullmatch('[A-Za-z_][A-Za-z_0-9]*',n):
                        c.execute('SELECT count(*) FROM "'+n+'" WHERE "'+n+'" MATCH ?',('"Casey"',)).fetchone()
            results.append({"database":name,"integrity":"ok","counts_match":True,"foreign_keys":"ok","fts_checked":len(fts)})
        return {"status":"passed","network_required":False,"whatsapp_client_started":False,"databases":results,
                "excluded":manifest.get("excluded",[]),"off_volume":manifest.get("off_volume",False)}
    finally:
        if temporary:temporary.cleanup()


if __name__=="__main__":
    import sys
    if len(sys.argv)==3 and sys.argv[1]=="drill":print(json.dumps(drill(sys.argv[2]),indent=2))
    elif len(sys.argv)==4 and sys.argv[1]=="backup":print(json.dumps(backup(sys.argv[2],sys.argv[3])))
    else:raise SystemExit("Use backup STATE STORE or drill BACKUP_DIRECTORY")
