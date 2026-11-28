"""Owner-only dashboard operations on the existing WhatsApp service."""
import asyncio
from functools import lru_cache
import hmac
import json
import os
from pathlib import Path
import shutil
import tempfile
import threading
import time

__lazy_modules__ = {'requests', 'service.backup_restore', 'service.send_recovery'}
import requests
from starlette.responses import JSONResponse

from service import backup_restore, gemini, reply_queue, send_recovery

TASK_LOCK = threading.Lock()
PROBE_LOCK = threading.Lock()
ORIGIN = os.getenv("DASHBOARD_ORIGIN", "").rstrip("/")
# Each owner configures one exact origin. Never allow arbitrary previews or wildcard origins.
ALLOWED_ORIGINS = frozenset(filter(None, (ORIGIN,)))


def authorized(header):
    scheme, _, token = header.partition(" ")
    if scheme.lower() != "bearer" or not token or len(token) > 8192:
        return False
    if dev_token := os.getenv("DASHBOARD_ACCESS_TOKEN"):
        if len(dev_token) >= 32 and hmac.compare_digest(token.encode(), dev_token.encode()):
            return True
    url, key, owner = (os.getenv(k) for k in ("DASHBOARD_SUPABASE_URL", "DASHBOARD_SUPABASE_KEY", "DASHBOARD_OWNER_EMAIL"))
    if not all((url, key, owner)):
        return False
    response = requests.get(url + "/auth/v1/user", headers={"apikey": key, "Authorization": header}, timeout=5)
    if not response.ok:
        return False
    account = response.json()
    return bool(account.get("email_confirmed_at") and account.get("email", "").lower() == owner.lower())


@lru_cache(maxsize=4)
def init(w):
    reply_queue.init(w)
    with w.db() as db:
        db.execute("CREATE TABLE IF NOT EXISTS operator_settings (name TEXT PRIMARY KEY, data TEXT NOT NULL)")


def setting(w, name, default=None):
    with w.db() as db:
        row = db.execute("SELECT data FROM operator_settings WHERE name=?", (name,)).fetchone()
    return json.loads(row[0]) if row else default


def save(w, name, value):
    with w.db() as db:
        db.execute("INSERT OR REPLACE INTO operator_settings VALUES(?,?)", (name, json.dumps(value)))


def status(w, legacy):
    with w.db() as db:
        contacts = []
        settings = {row[0]:json.loads(row[1]) for row in db.execute("SELECT name,data FROM operator_settings")}
        policies = [json.loads(row[0]) for row in db.execute("SELECT data FROM records WHERE kind='policy' ORDER BY updated DESC LIMIT 200")]
        for policy in policies:
            jid = policy["chat_jid"]
            row = db.execute("SELECT data FROM records WHERE kind='contact' AND json_extract(data,'$.chat_jid')=? LIMIT 1", (jid,)).fetchone()
            name = json.loads(row[0]).get("name") if row else None
            latest = db.execute("SELECT mid, state, reason, at FROM reply_events WHERE jid=? ORDER BY seq DESC LIMIT 1", (jid,)).fetchone()
            sent = db.execute("""SELECT e.at, round(e.at-(q.deadline-120),1) AS seconds
                FROM reply_events e JOIN reply_queue q ON q.jid=e.jid AND q.mid=e.mid
                WHERE e.jid=? AND e.state='sent' ORDER BY e.seq DESC LIMIT 1""", (jid,)).fetchone()
            contacts.append(dict(name=name or jid.split("@")[0], jid=jid, mode=policy["mode"],
                                 paused=policy.get("paused", False), scope=policy.get("scope", ""),
                                 latest=dict(latest) if latest else None, sent=dict(sent) if sent else None,
                                 media=settings.get("media:"+jid, False)))
        issues = [dict(row) for row in db.execute("""SELECT e.jid,e.mid,e.state,e.reason,e.at
            FROM reply_queue q JOIN reply_events e ON e.seq=(SELECT max(seq) FROM reply_events
                WHERE jid=q.jid AND mid=q.mid)
            WHERE q.state IN ('unknown_no_retry','exception','media_failed','expired','needs_owner','blocked')
            ORDER BY e.seq DESC LIMIT 30""")]
    return dict(whatsapp=legacy.bridge_connected(), paused=settings.get("paused",False),
                gemini=settings.get("probe"), backup=settings.get("backup"), contacts=contacts, issues=issues)


def synthetic_check():
    from datetime import datetime, timezone
    from service.gemini_worker import process
    from workspace import Workspace
    now = time.time()
    stamp = lambda t: datetime.fromtimestamp(t, timezone.utc).isoformat()
    policy = dict(id="synthetic", chat_jid="fixture", mode="automatic", confirmed_by_user=True,
                  allow_freeform=True, activated_at=stamp(now-10))
    context = dict(messages=[dict(id="sample", timestamp=stamp(now-5), is_from_me=False, content="Ciao!")],
                   context_fingerprint="fixture")
    deliveries = []

    def sample_model(_):
        generated = gemini.generate([], "Rispondi solo OK.", attempts=1)
        return dict(action="reply", message=generated["draft"])

    def simulated_send(payload):
        deliveries.append(payload["reply_to"])
        return {"status": "sent"}

    with tempfile.TemporaryDirectory() as target:
        sandbox = Workspace(target, Path(target)/"unused.db")
        init(sandbox)
        with sandbox.db() as db:
            db.execute("INSERT INTO records VALUES(?,?,?,?)", ("policy", policy["id"], json.dumps(policy), now))
        for _ in range(2):
            process(sandbox, policy, simulated_send, threading.Event(), model=sample_model,
                    read_context=lambda *_: context)
        with sandbox.db() as db:
            states = [row[0] for row in db.execute("SELECT state FROM reply_events ORDER BY seq")]
            decision = db.execute("SELECT data FROM decisions").fetchone()
        if deliveries != ["sample"] or states != ["queued","analyzing","dispatching","sent"]:
            reason = json.loads(decision[0]).get("reason") if decision else None
            raise ValueError(reason or "Test sintetico non riuscito")


def probe(w):
    if not PROBE_LOCK.acquire(False):
        return {"ok": None, "at": time.time(), "stage": "already_running"}
    try:
        started = time.time()
        try:
            synthetic_check()
            report = {"ok": True, "at": started, "seconds": round(time.time()-started, 1)}
        except Exception as error:
            report = {"ok": False, "at": started, "error": str(error) if isinstance(error, ValueError) else type(error).__name__}
        save(w, "probe", report)
        return report
    finally:
        PROBE_LOCK.release()


def backup_health(w):
    # Report the existing verified copy separately from the last attempt.
    import sqlite3
    try:saved=setting(w,"backup",{}) or {}
    except (sqlite3.Error,ValueError):saved={}
    verified=w.root/"backups"/"verified"
    if not verified.is_dir():verified=verified.with_name("previous")
    try:
        manifest=json.loads((verified/"manifest.json").read_text())
        rows=manifest["databases"]
        present=bool(rows) and all(backup_restore.database_name(x["file"]) and (verified/x["file"]).is_file() and not (verified/x["file"]).is_symlink() for x in rows)
        age=max(0,time.time()-float(manifest["created_at"]))
    except (OSError,ValueError,TypeError,KeyError):present=False;rows=[];age=None
    return {"last_report_at":saved.get("at"),"status":"verified" if present and saved.get("ok") is True and age<172800 else "stale" if present and saved.get("ok") is True else "failed" if saved.get("ok") is False else "not_verified",
            "databases":len(rows) if present else None,"verified_copy_present":present,"age_seconds":round(age) if age is not None else None,
            "off_volume":False,"note":"Local volume only; status reflects the last successful drill and manifest presence, not a new drill."}

def backup(w):
    if not TASK_LOCK.acquire(False):
        return {"ok": None, "stage": "already_running"}
    try:
        volumes = w.root.parent
        previous = w.root / "backups" / "verified"
        need = sum(p.stat().st_size for folder in (w.root, volumes / "store") for p in backup_restore.database_files(folder))
        # Reserve space for the receipt spool, WAL growth and live writes.
        if shutil.disk_usage(w.root).free < (2 * need + 64_000_000):
            raise ValueError("Spazio insufficiente per due copie di verifica")
        with tempfile.TemporaryDirectory(dir=w.root) as staging:
            target = Path(staging)
            for f in backup_restore.database_files(w.root):
                (target / f.name).symlink_to(f)
            created = Path(backup_restore.backup(target, volumes / "store")["directory"])
            checked = backup_restore.drill(created)
            previous.parent.mkdir(exist_ok=True)
            old = previous.with_name("previous")
            if old.exists() and not previous.exists():
                old.rename(previous)  # Recover an interrupted rotation before replacing it.
            if old.exists():
                shutil.rmtree(old)
            if previous.exists():
                previous.rename(old)
            try:
                created.rename(previous)
            except OSError:
                if old.exists():
                    old.rename(previous)
                raise
            if old.exists():
                shutil.rmtree(old)
        report = {"ok": True, "at": time.time(), "databases": len(checked["databases"]), "location": "Railway volume",
                  "coverage":[item["database"] for item in checked["databases"]], "excluded":checked["excluded"], "off_volume":False}
    except Exception as error:
        report = {"ok": False, "at": time.time(), "error": str(error) if isinstance(error, ValueError) else type(error).__name__}
    finally:
        TASK_LOCK.release()
    save(w, "backup", report)
    return report


def tick(factory, stop):
    w = factory()
    init(w)
    while not stop.is_set():
        try:
            # Limit scheduled inference; successful replies already exercise Gemini.
            if os.environ.get("GEMINI_API_KEY") and not setting(w,"paused",False) and time.time() - (setting(w, "probe") or {}).get("at", 0) >= 21600:
                probe(w)
            if time.time() - (setting(w, "backup") or {}).get("at", 0) >= 86400:
                backup(w)
        except Exception:
            import logging
            logging.getLogger(__name__).exception("dashboard_monitor_failed")
        stop.wait(60)


def dispatch(payload):
    from service import app as legacy
    from service.read_store import ReadStore
    w = legacy.copilot()
    init(w)
    action = payload.get("action")
    if action == "status":
        return status(w, legacy)
    if action in {"voice_google_status","voice_google_connect","voice_google_disconnect"}:
        from service import google_calendar_read as google
        return {"voice_google_status":google.status,"voice_google_connect":google.begin,"voice_google_disconnect":google.disconnect}[action](legacy.STATE)
    if action in {"voice_overview","voice_save","voice_pair","voice_pair_status","voice_preflight","voice_start","voice_end"}:
        from service import voice_manager as voice
        try:
            if action == "voice_overview":
                from service import google_calendar_read as google
                return {"settings":dict(voice.dispatch(legacy.STATE,w,"voice_settings",{}),google_calendar=google.status(legacy.STATE)),
                        "calls":voice.dispatch(legacy.STATE,w,"list_calls",{"limit":30})}
            if action == "voice_save":
                return voice.save_preferences(legacy.STATE,payload.get("changes"))
            if action == "voice_preflight": return voice.request_preflight(legacy.STATE)
            if action == "voice_pair": return voice.start_pair(legacy.STATE)
            if action == "voice_pair_status": return voice.pair_status(legacy.STATE)
            if action == "voice_start":
                if payload.get("confirmed") is not True: raise ValueError("Conferma la chiamata")
                return voice.start(legacy.STATE,w,payload)
            if action == "voice_end":
                return voice.dispatch(legacy.STATE,w,"end_call",{"call_id":payload["call_id"]})
        except ValueError as exc:
            return {"voice_error":str(exc)}
    if action == "probe":
        return probe(w)
    if action == "backup":
        return backup(w)
    if action == "pause_all":
        if type(payload.get("paused")) is not bool:
            raise ValueError("Stato pausa non valido")
        with w.db() as db:
            if not payload["paused"]:
                db.execute("INSERT OR REPLACE INTO operator_settings VALUES(?,?)", ("resume_at", json.dumps(time.time())))
            db.execute("INSERT OR REPLACE INTO operator_settings VALUES(?,?)", ("paused", json.dumps(payload["paused"])))
        return {"ok": True}
    if action == "contacts":
        return w.resolve_contact(str(payload.get("query", ""))[:100], limit=20)
    if action == "reply_feed":
        requested_chat = payload.get("jid")
        return reply_queue.dashboard_feed(w, w.canon(requested_chat) if requested_chat else None)
    jid = w.canon(str(payload.get("jid", "")))
    if not jid or "@" not in jid:
        raise ValueError("Seleziona una conversazione")
    if action == "agent_preferences":
        return dict(memory=setting(w,"memory:"+jid,{}), expressive=setting(w,"expressive:"+jid,True),
                    test=setting(w,"test:"+jid,0))
    if action == "save_agent_preferences":
        text = payload.get("memory","")
        source = payload.get("source","")
        if not isinstance(text,str) or len(text)>1600 or not isinstance(source,str) or len(source)>180 or type(payload.get("expressive")) is not bool:
            raise ValueError("Preferenze non valide")
        if source:
            with ReadStore(w.messages).connection(jid) as db:
                if not db.execute("SELECT 1 FROM messages WHERE chat_jid=? AND id=?",(jid,source)).fetchone():
                    raise ValueError("Fonte non trovata")
        save(w,"memory:"+jid,dict(text=text,source=source))
        save(w,"expressive:"+jid,payload["expressive"])
        return {"ok":True}
    if action == "test_results":
        start = setting(w,"test:"+jid,0)
        return reply_queue.dashboard_feed(w,jid,start) if start else []
    if action == "start_test":
        from service.gemini_worker import enabled
        if not enabled(w.settings(jid)) or setting(w,"paused",False):
            raise ValueError("Prima attiva la chat")
        save(w,"test:"+jid,time.time())
        return {"ok":True}
    if action == "recovery_draft":
        from service.reply_context import recovery_draft
        return recovery_draft(w,w.settings(jid),payload.get("mid"))
    if action == "events":
        return reply_queue.history(w, jid, 40)
    if action == "settings":
        changes = payload.get("changes", {})
        allowed = {"mode", "paused", "scope", "allow_freeform", "confirmed_by_user"}
        if not isinstance(changes, dict) or set(changes) - allowed:
            raise ValueError("Impostazioni non valide")
        out = w.settings(jid, changes)
        if type(payload.get("media")) is bool:
            save(w, "media:"+jid, payload["media"])
        return out
    if action == "style":
        example = str(payload.get("example", "")).strip()
        if len(example) > 800:
            raise ValueError("Massimo 800 caratteri")
        save(w, "style:"+jid, example)
        return {"ok": True}
    if action == "history":
        return ReadStore(w.messages).messages(chat_jid=jid, query=str(payload.get("query", ""))[:120],
                                               before=payload.get("before") or None, limit=25)
    if action == "reconcile":
        mid = str(payload.get("mid", ""))
        with legacy.db() as db:
            row = db.execute("""SELECT id FROM pending WHERE json_extract(payload,'$.recipient')=?
                AND json_extract(payload,'$.reply_to')=? AND state IN ('sent','dispatching','unknown_no_retry')
                ORDER BY rowid DESC LIMIT 1""", (jid, mid)).fetchone()
        if not row:
            return {"reconciled": 0, "state": "unknown"}
        result = send_recovery.reconcile(legacy.db, key=row[0])
        with legacy.db() as db:
            confirmed = db.execute("SELECT state FROM pending WHERE id=?", (row[0],)).fetchone()
        if confirmed and confirmed[0] == "sent":
            with w.db() as db:
                reply_queue.transition(db, jid, mid, "sent", "bridge_ack_reconciled")
        return dict(result, state=confirmed[0] if confirmed else "unknown")
    raise ValueError("Azione sconosciuta")


async def endpoint(request):
    from service import dashboard_session as sessions
    origin = request.headers.get("origin", "")
    headers = {"Cache-Control": "private, no-store", "Vary": "Origin, Cookie"}
    if origin not in ALLOWED_ORIGINS:
        return JSONResponse({"error":"Origin non autorizzata"}, status_code=403, headers=headers)
    headers.update({"Access-Control-Allow-Origin": origin, "Access-Control-Allow-Methods": "POST, OPTIONS",
                    "Access-Control-Allow-Headers": "Authorization, Content-Type"})
    if request.method == "OPTIONS":
        return JSONResponse({}, headers=headers)
    auth=request.headers.get("authorization","")
    cookie=request.cookies.get(sessions.COOKIE)
    # Keep the existing bearer endpoint compatible. Only the exact dashboard
    # origin can use a session, and all actions are POST (including logout).
    root=Path(os.environ.get("STATE_DIR","/data/state"))
    try:
        body = bytearray()
        async for chunk in request.stream():
            body.extend(chunk)
            if len(body) > 8192:
                return JSONResponse({"error":"Richiesta troppo grande"}, status_code=413, headers=headers)
        payload=json.loads(body)
        if not isinstance(payload,dict):raise ValueError("invalid payload")
        action=payload.get("action")
        if action=="session_login":
            # The dashboard access key is the only credential allowed to mint
            # long-lived browser sessions. Supabase bearer auth remains supported
            # for legacy requests without changing its original expiry.
            if not sessions.key_matches(auth):
                return JSONResponse({"error":"Chiave di accesso non valida"},status_code=401,headers=headers)
            value=await asyncio.to_thread(sessions.issue,root,origin,cookie)
            response=JSONResponse({"ok":True,"expires_in":sessions.TTL},headers=headers)
            response.set_cookie(sessions.COOKIE,value,max_age=sessions.TTL,path="/",secure=True,httponly=True,samesite="strict")
            return response
        if action=="session_logout":
            await asyncio.to_thread(sessions.revoke,root,origin,cookie)
            response=JSONResponse({"ok":True},headers=headers)
            response.delete_cookie(sessions.COOKIE,path="/",secure=True,httponly=True,samesite="strict")
            return response
        try:
            approved=(await asyncio.to_thread(sessions.valid,root,origin,cookie) if cookie else False)
            if not approved and auth:approved=await asyncio.to_thread(authorized,auth)
        except Exception:
            return JSONResponse({"error":"Accesso non verificabile"},status_code=503,headers=headers)
        if not approved:
            return JSONResponse({"error":"Accesso richiesto"},status_code=401,headers=headers)
        if action=="session_status":
            return JSONResponse({"ok":True},headers=headers)
        result = await asyncio.to_thread(dispatch,payload)
        return JSONResponse(result, headers=headers)
    except ValueError:
        return JSONResponse({"error":"Controlla i dati inseriti e la conversazione selezionata."}, status_code=400, headers=headers)
    except Exception:
        return JSONResponse({"error":"Operazione non disponibile"}, status_code=503, headers=headers)
