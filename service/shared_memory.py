"""Source-backed, versioned memory. Owner confirms facts and exact disclosure scope."""
import hashlib,json,re,sqlite3
from service.memory_versions import effective
from service.read_store import ReadStore

def source_digest(w,jid,mid):
    from service.operator_media import exact_message
    import aliasdb
    aliasdb.message_location(jid,mid,w.messages)
    source=exact_message(w,jid,mid)
    return hashlib.sha256(json.dumps([source.get("chat_jid"),source.get("id"),source.get("content"),source.get("media_type")],ensure_ascii=False,separators=(",",":")).encode()).hexdigest()

def save_record(w,kind,data,record_id=""):
    data=dict(data)
    if kind in ("memory","correction"):
        if not isinstance(data.get("text"),str) or not data["text"].strip() or len(data["text"])>6000:raise ValueError("Memory requires bounded text")
        if data.get("confirmed_by_user") is not True:raise ValueError("Explicit owner confirmation required")
        if data.get("source_message_id"):
            data["source_digest"]=source_digest(w,w.canon(data.get("chat_jid","")),data["source_message_id"])
        else:data.pop("source_digest",None)
        if data.get("shareable") is True and not data.get("allowed_chat_jids"):raise ValueError("Shared memory requires exact allowed conversations")
    return w.save(kind,data,record_id)

def _valid(w,r,share_only=False):
    try:
        if r.get("confirmed_by_user") is not True or not effective(r):return False
    except (ValueError,TypeError):return False
    if r.get("source_message_id"):
        try:actual=source_digest(w,r["chat_jid"],r["source_message_id"])
        except (ValueError,OSError,KeyError,sqlite3.Error):return False
        digest=r.get("source_digest")
        if digest:return digest==actual
        if share_only:return False
    return True

def candidates(w,jid=""):
    rows=[]
    for kind in ("memory","correction"):
        for r in w.records(kind,jid=jid,limit=200):
            if _valid(w,r):rows.append(dict(r,kind=kind))
    return rows

def _conflicts(rows):
    groups={}
    for r in rows:
        key=r.get("memory_key")
        if key:groups.setdefault((r.get("chat_jid"),key),set()).add(r.get("text",""))
    return {key for key,values in groups.items() if len(values)>1}

def conflict_keys(w,jid=""):
    return [{"chat_jid":jid,"memory_key":key,"resolution":"owner_review"} for jid,key in sorted(_conflicts(candidates(w,jid)),key=str)]

def records(w,jid="",query="",limit=12,share_only=False):
    if type(limit) is not int or not 1<=limit<=30:raise ValueError("Invalid memory limit")
    if not isinstance(query,str) or len(query)>300:raise ValueError("Invalid memory query")
    target=w.canon(jid) if jid else ""
    all_rows=candidates(w,target)
    conflicts=_conflicts(all_rows)
    terms=set(re.findall(r"[^\W_]+",query.casefold()))
    scored=[]
    for r in all_rows:
        if share_only and (not target or r.get("shareable") is not True or target not in r.get("allowed_chat_jids",[]) or (r.get("source_message_id") and not r.get("source_digest"))):continue
        conflict=(r.get("chat_jid"),r.get("memory_key")) in conflicts
        if share_only and conflict:continue
        hay=(str(r.get("text",""))+" "+str(r.get("memory_key",""))).casefold()
        score=sum(t in hay for t in terms)
        if terms and not score:continue
        keys=("id","kind","text","valid_until") if share_only else ("id","kind","text","memory_key","chat_jid","valid_from","valid_until","version","provenance","source_message_id","updated_at","shareable","allowed_chat_jids")
        result={k:r[k] for k in keys if k in r}
        if share_only:result["text"]=result.get("text","")[:1200]
        else:result["conflict"]=conflict
        scored.append((score,str(r.get("updated_at","")),result))
    return [r for _,__,r in sorted(scored,key=lambda x:(x[0],x[1]),reverse=True)[:limit]]

def retrieve(w,query,jid="",limit=12):
    if not isinstance(query,str) or not query.strip() or len(query)>300 or type(limit) is not int or not 1<=limit<=30:raise ValueError("Nonempty bounded memory query required")
    target=w.canon(jid) if jid else None
    store=ReadStore(w.messages)
    messages=[]
    if w.messages.is_file():
        for term in dict.fromkeys([query.strip()[:120],*re.findall(r"[^\W_]{4,}",query.casefold())[:5]]):
            for m in store.messages(chat_jid=target,query=term,limit=limit):
                if str(m.get("media_type") or "").startswith("view_once_"):continue
                if any(x["chat_jid"]==m["chat_jid"] and x["id"]==m["id"] for x in messages):continue
                messages.append(m)
            if len(messages)>=limit:break
    return {"records":records(w,target or "",query,limit),"messages":messages[:limit],"conflicts":conflict_keys(w,target or ""),"retrieval":"current canonical SQLite + confirmed versioned memory","history_complete":False,"restricted_to_chat":target,"private_owner_context":True}
