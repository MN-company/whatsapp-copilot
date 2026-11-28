"""SQLite reply queue and metadata-only transition log."""
import contextlib
import json
import sqlite3
import time

import aliasdb


def init(w, recover=False):
    with w.db() as db:
        db.executescript("""
        CREATE TABLE IF NOT EXISTS reply_queue (
            jid TEXT NOT NULL, mid TEXT NOT NULL, state TEXT NOT NULL,
            deadline REAL NOT NULL, PRIMARY KEY(jid,mid)
        );
        CREATE TABLE IF NOT EXISTS reply_events (
            seq INTEGER PRIMARY KEY, jid TEXT NOT NULL, mid TEXT NOT NULL,
            state TEXT NOT NULL, reason TEXT NOT NULL, at REAL NOT NULL
        );
        CREATE INDEX IF NOT EXISTS reply_events_chat ON reply_events(jid,seq);
        CREATE INDEX IF NOT EXISTS reply_events_message ON reply_events(jid,mid,seq);
        CREATE INDEX IF NOT EXISTS reply_queue_recent ON reply_queue(deadline DESC);
        CREATE INDEX IF NOT EXISTS reply_queue_pending ON reply_queue(state,deadline,jid);
        CREATE TABLE IF NOT EXISTS media_interpretations (jid TEXT, mid TEXT, analysis TEXT NOT NULL, PRIMARY KEY(jid,mid));
        """)
        if recover:
            db.execute("BEGIN IMMEDIATE")
            for jid, mid, state, deadline in db.execute(
                "SELECT jid,mid,state,deadline FROM reply_queue WHERE state IN ('analyzing','dispatching')"
            ).fetchall():
                target = "unknown_no_retry" if state == "dispatching" else (
                    "queued" if deadline > time.time() else "expired"
                )
                transition(db, jid, mid, target, "worker_restart")
                if state == "analyzing":
                    db.execute("DELETE FROM decisions WHERE jid=? AND message_id=? AND state='analyzing'", (jid, mid))


def transition(db, jid, mid, state, reason=""):
    db.execute("UPDATE reply_queue SET state=? WHERE jid=? AND mid=?", (state, jid, mid))
    event(db, jid, mid, state, reason)


def event(db, jid, mid, state, reason=""):
    db.execute("INSERT INTO reply_events(jid,mid,state,reason,at) VALUES(?,?,?,?,?)",
               (jid, mid, state, reason, time.time()))


def observe(db, jid, mid, deadline, state):
    if db.execute("INSERT OR IGNORE INTO reply_queue VALUES(?,?,?,?)", (jid, mid, state, deadline)).rowcount:
        event(db, jid, mid, state)


def history(w, jid, limit):
    if type(limit) is not int or not 1 <= limit <= 100:
        raise ValueError("Event limit must be 1–100")
    init(w)
    with w.db() as db:
        return [dict(row) for row in db.execute(
            "SELECT mid AS message_id,state,reason,at FROM reply_events WHERE jid=? ORDER BY seq DESC LIMIT ?",
            (w.canon(jid), limit),
        )]


def dashboard_feed(w, jid=None, test_start=None):
    from service.read_store import ReadStore

    clause = "WHERE q.jid=?" if jid else """WHERE q.state NOT IN
        ('queued','analyzing','dispatching','sent','covered','superseded','handled_outgoing','cancelled_policy_changed','no_reply')"""
    params = [jid] if jid else []
    if test_start is not None:
        clause += " AND q.deadline BETWEEN ? AND ?"
        params.extend((test_start+120,test_start+900+120))
    with w.db() as db:
        items = [dict(row) for row in db.execute(
            """SELECT q.jid,q.mid,q.state FROM reply_queue q """
            + clause + " ORDER BY q.deadline DESC LIMIT 30", params,
        )]
        for item in items:
            events = [dict(row) for row in db.execute(
                """SELECT state,reason,at FROM reply_events WHERE jid=? AND mid=?
                   ORDER BY seq DESC LIMIT 24""", (item["jid"], item["mid"]),
            )]
            item["events"] = list(reversed(events))
            decision = db.execute("SELECT data FROM decisions WHERE jid=? AND message_id=? ORDER BY updated DESC LIMIT 1",(item["jid"],item["mid"])).fetchone()
            data = json.loads(decision[0]) if decision else {}
            item["format"] = data.get("format","text")
            item["sources"] = data.get("sources",[])
            item["out_id"] = data.get("delivery",{}).get("message_id")
            # Legacy interpretations are deliberately not exposed without source/version validation.

    store = ReadStore(w.messages)
    for chat in dict.fromkeys(item["jid"] for item in items):
        relevant = [item for item in items if item["jid"] == chat]
        ids = [item["mid"] for item in relevant]
        ids.extend(source for item in relevant for source in item["sources"])
        placeholders = ",".join("?" for _ in ids)
        with store.connection(chat) as db:
            messages = {row["id"]: dict(row) for row in db.execute(
                "SELECT id,timestamp,substr(content,1,180) AS preview,media_type, CASE WHEN media_type IN ('image','audio','ptt','voice','video','document') THEN substr(content,1,3000) ELSE NULL END AS caption "
                "FROM messages WHERE chat_jid=? AND id IN (" + placeholders + ")",
                (chat, *ids),
            )}
        aliases = aliasdb.chat_aliases(chat,w.messages)
        with contextlib.closing(sqlite3.connect(w.messages.resolve().as_uri()+"?mode=ro",uri=True)) as raw:
            if raw.execute("SELECT 1 FROM sqlite_master WHERE name='outgoing_receipts'").fetchone():
                for item in relevant:
                    receipt = raw.execute("SELECT stage,at FROM outgoing_receipts WHERE message_id=? AND chat_jid IN ("+",".join("?" for _ in aliases)+") ORDER BY stage DESC LIMIT 1",(item["out_id"],*aliases)).fetchone()
                    if receipt:
                        item["receipt"] = dict(stage=receipt[0],at=receipt[1])
        for item in relevant:
            item["message"] = messages.get(item["mid"])
            item["sources"] = [messages[key] for key in item["sources"] if key in messages]
            if item["message"] and item["message"].get("media_type") in {"image","audio","ptt","voice"}:
                from service.operator_media import cached_analysis
                cached=cached_analysis(w,chat,item["mid"])
                if cached:item["media_analysis"]=cached[:1600]
    return items
