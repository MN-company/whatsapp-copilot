"""Context and operational checks confined to one WhatsApp conversation."""
import re
import time

from service import reply_queue
from service.read_store import ReadStore

STOP = set("allora anche ancora avevo aveva abbiamo come cosa cose della dello delle degli questa questo quella quello quando quindi sempre sono siamo stata stato volta altra altro prima perché possiamo facciamo dello tutto tutti grazie oggi ieri domani fare fatto così dici detto proprio".split())


def enrich(w, jid, context, memory):
    recent = context["messages"][-12:]
    words = re.findall(r"[^\W\d_]{4,}", (recent[-1].get("content") or "").casefold())
    if any(x in words for x in ("volta", "ricordi", "scorsa", "prima")):
        for m in recent[-4:-1]:
            words.extend(re.findall(r"[^\W\d_]{4,}", (m.get("content") or "").casefold()))
    terms = [t for t in dict.fromkeys(words) if t not in STOP][:6]
    sources = []
    if terms and recent[0].get("timestamp") and w.messages.is_file():
        scores = "+".join("(instr(lower(content),?)>0)" for _ in terms)
        with ReadStore(w.messages).connection(jid) as db:
            sources = [dict(r) for r in db.execute(
                "SELECT id,timestamp,substr(content,1,400) AS text, is_from_me, ("+scores+") AS score "
                "FROM messages WHERE chat_jid=? AND julianday(timestamp)<julianday(?) AND score>0 AND COALESCE(media_type,'') NOT LIKE 'view_once_%' "
                "ORDER BY score DESC,julianday(timestamp) DESC LIMIT 3", (*terms,jid,recent[0]["timestamp"]))]
    context["history_sources"] = sources
    context["owner_memory"] = memory


def recover_gap(w, policy, start, end):
    from workspace import parse_date
    jid = policy["chat_jid"]
    start = max(start,parse_date(policy["activated_at"]).timestamp())
    with ReadStore(w.messages).connection(jid) as source, w.db() as db:
        rows = source.execute("""SELECT id, timestamp FROM messages WHERE chat_jid=? AND is_from_me=0
            AND julianday(timestamp) BETWEEN julianday(?,'unixepoch') AND julianday(?,'unixepoch')""",(jid,start,end))
        found = False
        for row in rows:
            deadline = parse_date(row["timestamp"]).timestamp()+120
            if deadline < time.time():
                existing = db.execute("SELECT 1 FROM reply_queue WHERE jid=? AND mid=?", (jid,row["id"])).fetchone()
                found = True
                if not existing:
                    reply_queue.observe(db,jid,row["id"],deadline,"expired")
                    reply_queue.event(db,jid,row["id"],"expired","bridge_offline")
        return found


def recovery_draft(w, policy, mid=None):
    from service import assistant, gemini
    from service.operator_api import save, setting
    jid = policy["chat_jid"]
    ctx = assistant.conversation_context(jid,30)
    if not ctx["messages"]:
        raise ValueError("Conversazione vuota")
    last = ctx["messages"][-1]
    if last["is_from_me"] or (mid and mid != last["id"]):
        raise ValueError("La conversazione è proseguita")
    with w.db() as db:
        row = db.execute("SELECT state FROM reply_queue WHERE jid=? AND mid=?",(jid,last["id"])).fetchone()
    if not row or row[0] not in ("expired","exception","media_failed","needs_owner","blocked"):
        raise ValueError("Messaggio già gestito")
    cached = setting(w,"recovery:"+jid,{})
    # Do not reuse legacy drafts or a draft generated under different consent.
    allowed = setting(w,"media:"+jid,False) is True
    if cached.get("fingerprint") == ctx["context_fingerprint"] and cached.get("media_allowed") is allowed and cached.get("schema")==2:
        return cached
    from service import operator_media
    # Draft requests never implicitly opt in to processing the media burst.
    deadline = time.time() + 85
    def guard():
        if allowed and setting(w,"media:"+jid,False) is not True:
            raise gemini.WorkCancelled("media_revoked")
    operator_media.enrich_context(w,jid,ctx,deadline-25,allowed,checkpoint=guard)
    guard()
    enrich(w,jid,ctx,setting(w,"memory:"+jid,{}))
    result = gemini.analyze({"policy":dict(policy,mode="automatic",allow_freeform=True),"context":ctx,"deadline":deadline,"checkpoint":guard})
    guard()
    if assistant.conversation_context(jid,1)["context_fingerprint"] != ctx["context_fingerprint"]:
        raise ValueError("La conversazione è cambiata")
    draft = dict(draft=result["message"],fingerprint=ctx["context_fingerprint"],mid=last["id"],
                 action=result["action"],reason=result.get("reason","none"),media_allowed=allowed,schema=2)
    save(w,"recovery:"+jid,draft)
    return draft
