"""Revocable, browser-only owner sessions. Never persist an access key or cookie value."""
import contextlib
import hashlib
import hmac
import os
from pathlib import Path
import re
import secrets
import sqlite3
import time

COOKIE="__Host-copilot_session"
TTL=30*24*60*60
MAX_SESSIONS=30

def _epoch():
    # Key rotation invalidates every session issued using the old configuration.
    key=os.getenv("DASHBOARD_ACCESS_TOKEN","")
    return hashlib.sha256(("dashboard-session-v1:"+key).encode()).hexdigest() if len(key)>=32 else None

def key_matches(header):
    key=os.getenv("DASHBOARD_ACCESS_TOKEN","")
    scheme,_,token=header.partition(" ")
    return scheme.lower()=="bearer" and len(key)>=32 and hmac.compare_digest(token.encode(),key.encode())

@contextlib.contextmanager
def _db(state):
    path=Path(state)/"dashboard_sessions.sqlite3"
    path.parent.mkdir(parents=True,exist_ok=True)
    # File mode is restrictive from creation, regardless of default umask.
    fd=os.open(path,os.O_CREAT|os.O_RDWR,0o600);os.close(fd)
    with contextlib.closing(sqlite3.connect(path,timeout=3)) as c:
        with c:
            c.execute("""CREATE TABLE IF NOT EXISTS sessions (
                digest TEXT PRIMARY KEY, origin TEXT NOT NULL, epoch TEXT NOT NULL,
                expires INTEGER NOT NULL, created INTEGER NOT NULL)""")
            yield c

def _digest(token):
    if not isinstance(token,str) or not re.fullmatch(r"[A-Za-z0-9_-]{43}",token):return None
    return hashlib.sha256(token.encode()).hexdigest()

def issue(state,origin,previous=None):
    epoch=_epoch()
    if not epoch:raise ValueError("Access key not configured")
    now=int(time.time())
    token=secrets.token_urlsafe(32)
    with _db(state) as c:
        c.execute("DELETE FROM sessions WHERE expires<=? OR epoch<>?",(now,epoch))
        if old:=_digest(previous):
            c.execute("DELETE FROM sessions WHERE digest=? AND origin=?",(old,origin))
        c.execute("INSERT INTO sessions VALUES(?,?,?,?,?)",(_digest(token),origin,epoch,now+TTL,now))
        c.execute("DELETE FROM sessions WHERE digest IN (SELECT digest FROM sessions ORDER BY created DESC,rowid DESC LIMIT -1 OFFSET ?)",(MAX_SESSIONS,))
    return token

def valid(state,origin,token):
    digest=_digest(token);epoch=_epoch()
    if not digest or not epoch:return False
    with _db(state) as c:
        return c.execute("SELECT 1 FROM sessions WHERE digest=? AND origin=? AND epoch=? AND expires>?",(digest,origin,epoch,int(time.time()))).fetchone() is not None

def revoke(state,origin,token):
    if digest:=_digest(token):
        with _db(state) as c:
            c.execute("DELETE FROM sessions WHERE digest=? AND origin=?",(digest,origin))
