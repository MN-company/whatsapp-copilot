"""Persistent per-chat scheduling tickets; dispatch never acknowledges a newer ticket."""
import secrets
from dataclasses import dataclass

@dataclass(frozen=True)
class Ticket:
    jid: str
    due: float
    token: str

def init(w):
    with w.db() as db:
        db.execute("CREATE TABLE IF NOT EXISTS reply_schedule(jid TEXT PRIMARY KEY,due REAL NOT NULL,token TEXT NOT NULL)")

def load(w):
    init(w)
    with w.db() as db:
        return {r[0]:Ticket(r[0],r[1],r[2]) for r in db.execute("SELECT jid,due,token FROM reply_schedule")}

def schedule(w,changes):
    tickets={jid:Ticket(jid,due,secrets.token_hex(12)) for jid,due in changes.items()}
    if tickets:
        with w.db() as db:
            db.executemany("INSERT INTO reply_schedule VALUES(?,?,?) ON CONFLICT(jid) DO UPDATE SET due=excluded.due,token=excluded.token",
                           [(t.jid,t.due,t.token) for t in tickets.values()])
    return tickets

def acknowledge(w,ticket):
    with w.db() as db:
        return bool(db.execute("DELETE FROM reply_schedule WHERE jid=? AND token=?",(ticket.jid,ticket.token)).rowcount)

def discard(w,jids):
    with w.db() as db:
        db.executemany("DELETE FROM reply_schedule WHERE jid=?",[(jid,) for jid in jids])

def lane(w,jid):
    from service.read_store import ReadStore
    from service.operator_api import setting
    from service.operator_media import incoming_burst,SUPPORTED
    if setting(w,"media:"+jid,False) is not True:
        return "text"
    store=ReadStore(w.messages)
    with store.connection(jid) as db:
        rows=store.rows_for_chat(db,jid,12)
    return "media" if any(r.get("media_type") in SUPPORTED for r in incoming_burst(rows)) else "text"

def admit(active_lanes,workers,kind,voice_busy=False):
    if len(active_lanes)>=workers:
        return False
    if kind=="media":
        return not voice_busy and active_lanes.count("media")<max(1,workers-1)
    return True
