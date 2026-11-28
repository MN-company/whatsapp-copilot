"""Independent per-chat replies with durable claims and a hard freshness limit."""
import asyncio
import contextlib
import os
import sqlite3
import hashlib
import json
import logging
import time
import threading

import assistant
from workspace import parse_date
from service.gemini import analyze, WorkCancelled
from service import reply_queue, reply_context, operator_media
from service.operator_api import init as init_operator, setting

MAX_AGE = 120
OWNER_GRACE = 8.0
log = logging.getLogger(__name__)


def enabled(policy):
    return bool(
        policy and policy.get("mode") == "automatic"
        and policy.get("confirmed_by_user") is True and not policy.get("paused")
        and policy.get("activated_at")
        and (not policy.get("expires_at") or parse_date(policy["expires_at"]).timestamp() > time.time())
    )


def fresh(message, policy):
    stamp = parse_date(message["timestamp"]).timestamp()
    age = time.time() - stamp
    return (
        not message["is_from_me"] and 0 <= age < MAX_AGE
        and stamp > parse_date(policy["activated_at"]).timestamp()
        and message["id"] != policy.get("baseline_message_id")
    )


def process(w, policy, send, stop, model=analyze, read_context=None):
    injected_reader = read_context is not None
    if read_context is None:
        read_context = lambda jid, limit: assistant.conversation_context(jid, limit, include_workspace=False)
    if setting(w, "paused", False):
        return
    jid = policy["chat_jid"]
    initial_revision = source_revision(w)
    context = read_context(jid, 30)
    if stop.is_set() or not context["messages"]:
        return
    message = context["messages"][-1]
    mid, fingerprint = message["id"], context["context_fingerprint"]
    deadline = parse_date(message["timestamp"]).timestamp() + MAX_AGE
    resume_at = setting(w, "resume_at", 0)
    with w.db() as db:
        db.execute("BEGIN IMMEDIATE")
        current_time = time.time()
        activated = max(resume_at, parse_date(policy["activated_at"]).timestamp())
        last_outgoing = max((i for i,m in enumerate(context["messages"]) if m["is_from_me"]),default=-1)
        for index,incoming in enumerate(context["messages"]):
            if incoming["is_from_me"]:
                continue
            stamp = parse_date(incoming["timestamp"]).timestamp()
            if stamp <= activated or incoming["id"] == policy.get("baseline_message_id"):
                continue
            previous = db.execute(
                "SELECT state FROM decisions WHERE jid=? AND message_id=? ORDER BY updated DESC LIMIT 1",
                (jid, incoming["id"]),
            ).fetchone()
            state = previous[0] if previous else (
                "expired" if stamp + MAX_AGE <= current_time else "queued"
            )
            if index < last_outgoing and state in ("queued","expired","superseded","exception","media_failed"):
                state = "handled_outgoing"
            reply_queue.observe(db, jid, incoming["id"], stamp + MAX_AGE, state)
            if index < last_outgoing:
                row=db.execute("SELECT state FROM reply_queue WHERE jid=? AND mid=?",(jid,incoming["id"])).fetchone()
                if row and row[0] in ("queued","expired","superseded","exception","media_failed"):
                    reply_queue.transition(db,jid,incoming["id"],"handled_outgoing","outgoing_message")
        for row in db.execute("SELECT mid,deadline FROM reply_queue WHERE jid=? AND state='queued'", (jid,)).fetchall():
            if message["is_from_me"]:
                reply_queue.transition(db, jid, row[0], "handled_outgoing", "outgoing_message")
            elif row[1] <= current_time:
                reply_queue.transition(db, jid, row[0], "expired", "deadline")
            # Keep earlier incoming messages pending until a reply covering their burst is sent.
        if not fresh(message, policy) or parse_date(message["timestamp"]).timestamp() <= resume_at:
            return
        item = db.execute("SELECT state FROM reply_queue WHERE jid=? AND mid=?", (jid, mid)).fetchone()
        if not item or item[0] != "queued":
            return
        if db.execute("INSERT OR IGNORE INTO decisions VALUES(?,?,?,?,?,?)",
                      (jid, mid, fingerprint, "analyzing", "{}", time.time())).rowcount != 1:
            return
        reply_queue.transition(db, jid, mid, "analyzing")

    burst = operator_media.incoming_burst(context["messages"])

    def record(state, result):
        with w.db() as db:
            db.execute("UPDATE decisions SET state=?,data=?,updated=? WHERE jid=? AND message_id=? AND fingerprint=?",
                       (state, json.dumps(result), time.time(), jid, mid, fingerprint))
            reply_queue.transition(db, jid, mid, state, result.get("reason", ""))
            if state in ("sent","no_reply","needs_owner","blocked"):
                # The decision concerns the entire incoming burst, not only its final message.
                for earlier in burst[:-1]:
                    old_id = earlier["id"]
                    old = db.execute("SELECT state FROM reply_queue WHERE jid=? AND mid=?", (jid, old_id)).fetchone()
                    if not old or old[0] not in ("queued", "superseded", "expired"):
                        continue
                    if earlier.get("media_status") == "unavailable":
                        reply_queue.transition(db, jid, old_id, "media_failed", "attachment_unavailable")
                    else:
                        reply_queue.transition(db,jid,old_id,"covered" if state=="sent" else state,
                                               "included_in_reply_context" if state=="sent" else result.get("reason",""))

    # Re-check only when the source database actually changes, or with injected
    # readers in offline tests. A single check is shared by concurrent media jobs.
    checkpoint_lock = threading.Lock()
    checked_revision = initial_revision
    cancelled = None

    def checkpoint():
        nonlocal checked_revision, cancelled
        with checkpoint_lock:
            if cancelled:
                raise WorkCancelled(cancelled)
            if stop.is_set():
                raise WorkCancelled("worker_shutdown")
            if time.time() >= deadline:
                raise WorkCancelled("deadline")
            # Pause/revocation is checked even when the source WAL has not changed.
            latest=w.get("policy",policy["id"])
            if (setting(w,"paused",False) or setting(w,"resume_at",0)!=resume_at or
                not enabled(latest) or latest.get("updated_at")!=policy.get("updated_at")):
                cancelled="policy_changed"
                raise WorkCancelled(cancelled)
            revision = source_revision(w)
            if not injected_reader and revision == checked_revision:
                return
            current = read_context(jid, 30)
            checked_revision = revision
            if current["context_fingerprint"] == fingerprint:
                return
            messages = current["messages"]
            anchor = next((i for i,m in enumerate(messages) if m["id"]==mid),None)
            if anchor is not None and any(m["is_from_me"] for m in messages[anchor+1:]):
                cancelled = "outgoing_message"
            elif messages and messages[-1]["is_from_me"]:
                cancelled = "outgoing_message"
            else:
                cancelled = "context_changed"
            raise WorkCancelled(cancelled)

    def abandon(reason):
        if reason == "outgoing_message":
            record("handled_outgoing", {"reason": reason})
            with w.db() as db:
                for earlier in burst[:-1]:
                    old_id=earlier["id"]
                    row=db.execute("SELECT state FROM reply_queue WHERE jid=? AND mid=?",(jid,old_id)).fetchone()
                    if row and row[0] in ("queued","expired","media_failed","exception","superseded"):
                        reply_queue.transition(db,jid,old_id,"handled_outgoing",reason)
            return False
        if reason == "worker_shutdown":
            with w.db() as db:
                db.execute("DELETE FROM decisions WHERE jid=? AND message_id=? AND fingerprint=? AND state='analyzing'",(jid,mid,fingerprint))
                reply_queue.transition(db,jid,mid,"queued",reason)
            return False
        if reason == "deadline":
            record("expired", {"reason":reason})
            return False
        if reason in ("policy_changed","media_revoked"):
            record("cancelled_policy_changed",{"reason":reason})
            return False
        if retry("context_retry"):
            return True
        record("superseded",{"reason":reason})
        return False

    def retry(reason):
        if stop.is_set() or deadline - time.time() < 18:
            return False
        with w.db() as db:
            count = db.execute("SELECT count(*) FROM reply_events WHERE jid=? AND mid=? AND state='queued' AND reason IN ('generation_retry','media_retry','context_retry')", (jid, mid)).fetchone()[0]
            if count >= 2:
                return False
            if db.execute("DELETE FROM decisions WHERE jid=? AND message_id=? AND fingerprint=? AND state='analyzing'",
                          (jid, mid, fingerprint)).rowcount != 1:
                return False
            reply_queue.transition(db, jid, mid, "queued", reason)
        return True

    phase = "generation"
    try:
        checkpoint()
        from service import reply_decision
        if reply_decision.contact_opt_out(context["messages"]):
            record("needs_owner",{"action":"ask_user","reason":"contact_opt_out","message":""})
            return False
        with w.pending_db() as db:
            generated = {json.loads(row[0]).get("message") for row in db.execute(
                "SELECT payload FROM pending WHERE json_extract(payload,'$.recipient')=? AND state IN ('sent','dispatching','unknown_no_retry') ORDER BY rowid DESC LIMIT 200", (jid,)
            )}
        context["own_style_examples"] = [
            m["content"][:400] for m in reversed(context["messages"])
            if m["is_from_me"] and m.get("content") and m["content"] not in generated
        ][:5]
        example = setting(w, "style:"+jid, "")
        if example:
            context["own_style_examples"] = [example] + context["own_style_examples"][:4]
        # A diagnostic test never grants permission to export attachments to Gemini.
        media_allowed = setting(w, "media:"+jid, False) is True
        checkpoint()
        def media_checkpoint():
            checkpoint()
            if media_allowed and setting(w,"media:"+jid,False) is not True:
                raise WorkCancelled("media_revoked")
        failures = operator_media.enrich_context(w,jid,context,deadline-25,media_allowed,checkpoint=media_checkpoint)
        media_checkpoint()
        with w.db() as db:
            for attachment in burst:
                if attachment.get("media_status") == "ready":
                    reply_queue.event(db, jid, attachment["id"], "media_ready")
            for attachment_id, error_type in failures:
                reply_queue.event(db, jid, attachment_id, "media_failed", error_type)
        if failures and not any(m.get("content") or m.get("media_analysis") for m in burst):
            if retry("media_retry"):
                return True
            record("media_failed", {"reason": "attachment_unavailable"})
            return False
        checkpoint()
        reply_context.enrich(w, jid, context, setting(w, "memory:"+jid, {}))
        context["expressive"] = setting(w, "expressive:"+jid, True) and jid.endswith("@s.whatsapp.net")
        checkpoint()
        from service import reply_decision
        if reply_decision.contact_opt_out(context["messages"]):
            result={"action":"ask_user","message":"","format":"text","reason":"contact_opt_out"}
        else:
            result = reply_decision.validate(model({"policy":policy,"context":context,"deadline":deadline-8,"checkpoint":media_checkpoint}),policy,context)
        media_checkpoint()
        latest = w.get("policy", policy["id"])
        current = read_context(jid, 1)
        if stop.is_set() and fresh(message, policy):
            with w.db() as db:
                db.execute("DELETE FROM decisions WHERE jid=? AND message_id=? AND fingerprint=? AND state='analyzing'",
                           (jid, mid, fingerprint))
                reply_queue.transition(db, jid, mid, "queued", "worker_shutdown")
        elif not fresh(message, policy):
            record("expired", {"reason": "deadline"})
        elif (setting(w, "paused", False) or setting(w, "resume_at", 0) != resume_at
              or not enabled(latest) or latest.get("updated_at") != policy.get("updated_at")):
            record("cancelled_policy_changed", {})
        elif current["context_fingerprint"] != fingerprint:
            newest = current["messages"][-1] if current["messages"] else None
            reason = ("outgoing_message" if newest["is_from_me"] else "newer_incoming"
                      ) if newest and newest["id"] != mid else "context_changed"
            return abandon("outgoing_message" if reason=="outgoing_message" else "context_changed")
        elif result["action"] != "reply":
            record({"no_reply":"no_reply","ask_user":"needs_owner","blocked":"blocked"}[result["action"]],result)
        else:
            record("dispatching", {})
            phase = "dispatch"
            request_id = "auto_" + hashlib.sha256((jid + mid + fingerprint).encode()).hexdigest()[:48]
            options = {"reply_format":result["format"]} if result.get("format") in ("sticker","reaction") else {}
            delivery = send(dict(**options,chat_jid=jid, reply_to=mid, message=result["message"],
                                 context_fingerprint=fingerprint, request_id=request_id))
            record(delivery["status"], {"delivery": delivery, "format": result.get("format","text"), "sources": [s["id"] for s in context["history_sources"]]})
    except WorkCancelled as error:
        if phase != "dispatch":
            return abandon(str(error))
        record("unknown_no_retry",{"reason":"dispatch_interrupted"})
    except Exception as error:
        if phase != "dispatch":
            try: checkpoint()
            except WorkCancelled as cancelled_error: return abandon(str(cancelled_error))
        log.warning("automatic_reply_failed phase=%s error=%s", phase, type(error).__name__)
        if phase != "dispatch" and retry("generation_retry"):
            return True
        record("unknown_no_retry" if phase == "dispatch" else "exception",
               {"reason": f"{phase}: {type(error).__name__}"})


def source_revision(w):
    # A filesystem stat is much cheaper than reconstructing every chat's
    # canonical SQLite snapshot. Include both database and WAL files.
    from pathlib import Path
    files = (w.messages, w.messages.parent / "whatsapp.db")
    revision = []
    for path in files:
        for file in (path, Path(str(path) + "-wal")):
            try:
                st = file.stat()
                revision.append((st.st_ino, st.st_size, st.st_mtime_ns, st.st_ctime_ns))
            except FileNotFoundError:
                revision.append(None)
    return tuple(revision)


def source_signatures(w, jids):
    """Cheap per-chat metadata, not copies of conversation history."""
    import aliasdb
    mapping = aliasdb.mapping(w.messages)
    signatures = {}
    with contextlib.closing(sqlite3.connect(w.messages.resolve().as_uri() + "?mode=ro", uri=True, timeout=2)) as db:
        for jid in jids:
            canonical = mapping.get(jid, jid)
            aliases = sorted({jid, canonical} | {a for a, v in mapping.items() if v == canonical and "@" in a})
            marks = ",".join("?" for _ in aliases)
            rows = db.execute(
                "SELECT id,chat_jid,rowid,timestamp,is_from_me,content,media_type FROM messages "
                "WHERE chat_jid IN (" + marks + ") ORDER BY julianday(timestamp) DESC,rowid DESC LIMIT 30", aliases
            ).fetchall()
            signatures[jid] = hashlib.sha256(repr(rows).encode()).digest()
    return signatures


async def run_async(factory, send, stop):
    """Bounded lanes and durable tickets, with a single active job per canonical chat."""
    from service.operator_api import save
    from service import app, reply_schedule, voice_manager, outbound_control
    w=await asyncio.to_thread(factory)
    await asyncio.to_thread(init_operator,w)
    await asyncio.to_thread(reply_queue.init,w,True)
    due=await asyncio.to_thread(reply_schedule.load,w)
    last_online=await asyncio.to_thread(setting,w,"last_connected",time.time())
    policies,active,seen={}, {}, {}
    next_check=next_policy=next_full=0.0
    revision=None
    connected=paused=False
    workers=min(4,max(1,int(os.getenv("COPILOT_REPLY_CONCURRENCY","2"))))
    from service.db_wake import DatabaseWake
    wake=DatabaseWake(w.messages)
    def voice_busy():
        with voice_manager.LOCK:
            return bool(voice_manager.PROCESSES) or voice_manager.BENCH_RUNNING or (
                voice_manager.PAIR_PROCESS is not None and voice_manager.PAIR_PROCESS.poll() is None)
    async def put(changes):
        due.update(await asyncio.to_thread(reply_schedule.schedule,w,changes))
    try:
        while not stop.is_set():
            now=time.time()
            try:
                for jid,(task,ticket,kind) in list(active.items()):
                    if not task.done():continue
                    try:
                        retry=task.result() is True
                        delay=2
                    except Exception as error:
                        log.warning("automatic_reply_worker_failed error=%s",type(error).__name__)
                        retry=True
                        delay=5
                    # A new incoming event may already have replaced this ticket.
                    if retry and jid in policies and jid not in due:
                        await put({jid:now+delay})
                    await asyncio.to_thread(reply_schedule.acknowledge,w,ticket)
                    del active[jid]
                if now>=next_policy:
                    new={p["chat_jid"]:p for p in await asyncio.to_thread(w.records,"policy",limit=200) if enabled(p)}
                    removed=(set(policies)|set(due))-set(new)
                    if removed:
                        await asyncio.to_thread(reply_schedule.discard,w,removed)
                        for jid in removed:due.pop(jid,None);seen.pop(jid,None)
                    await put({jid:now for jid,policy in new.items() if policies.get(jid)!=policy and jid not in due and jid not in active})
                    policies=new
                    paused=(await asyncio.to_thread(setting,w,"paused",False) or await asyncio.to_thread(outbound_control.paused,app.STATE))
                    next_policy=now+4
                if now>=next_check:
                    previous=connected
                    connected=await asyncio.to_thread(app.bridge_connected)
                    next_check=now+10
                    if connected and not paused:
                        if not previous and now-last_online>20:
                            resume=await asyncio.to_thread(setting,w,"resume_at",0)
                            for policy in policies.values():
                                await asyncio.to_thread(reply_context.recover_gap,w,policy,max(last_online,resume),now)
                        await asyncio.to_thread(save,w,"last_connected",now)
                        last_online=now
                if connected and not paused and policies:
                    current=await asyncio.to_thread(source_revision,w)
                    if current!=revision or now>=next_full or set(policies)!=set(seen):
                        signatures=await asyncio.to_thread(source_signatures,w,tuple(policies))
                        # Restart gets the same owner grace, never immediate inference.
                        await put({jid:now+OWNER_GRACE for jid,signature in signatures.items() if seen.get(jid)!=signature})
                        seen=signatures
                        revision=current
                        next_full=now+20
                    busy=await asyncio.to_thread(voice_busy)
                    for jid,ticket in sorted(list(due.items()),key=lambda row:row[1].due):
                        if len(active)>=workers:break
                        if jid in active or jid not in policies or ticket.due>now:continue
                        try:
                            kind=await asyncio.to_thread(reply_schedule.lane,w,jid)
                        except (ValueError,sqlite3.Error,OSError):
                            kind="media"  # Conservative admission on unavailable metadata.
                        if not reply_schedule.admit([v[2] for v in active.values()],workers,kind,busy):continue
                        due.pop(jid,None)
                        task=asyncio.create_task(asyncio.to_thread(process,w,policies[jid],send,stop))
                        active[jid]=(task,ticket,kind)
                        task.add_done_callback(wake.notify)
            except Exception as error:
                log.warning("automatic_reply_scan_failed error=%s",type(error).__name__)
            now=time.time()
            deadlines=[next_policy,next_check]
            if connected and not paused and policies:
                deadlines.append(next_full)
                if len(active)<workers:
                    deadlines.extend(t.due if t.due>now else now+.5 for j,t in due.items() if j not in active)
            await wake.wait(max(.1,min(deadlines)-now))
    finally:
        wake.close()
        if active:
            # Leave unacknowledged tickets for restart reconciliation; the
            # send journal still prevents retries after uncertain dispatch.
            await asyncio.gather(*(v[0] for v in active.values()),return_exceptions=True)


def run(factory, send, stop):
    # Compatibility for the local CLI profile; Railway awaits run_async.
    asyncio.run(run_async(factory, send, stop))
