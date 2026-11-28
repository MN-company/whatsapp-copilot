"""Bounded processing of exact voice notes and images, without changing original captions."""
import base64
import contextlib
import hashlib
import json
import sqlite3
import mimetypes
import time
import threading
from pathlib import Path

from service import bridge_client

_MEDIA_LIMIT = threading.BoundedSemaphore(2)
_FLIGHTS = tuple(threading.Lock() for _ in range(64))
CACHE_TTL = 7 * 86400
CACHE_SCHEMA = 2

SUPPORTED = {"audio", "ptt", "voice", "image"}
MAX_BYTES = 8_000_000


def mime_for(path, kind, raw):
    # Older bridge builds used .ogg/.jpg regardless of the actual encoding.
    if raw.startswith((b"GIF87a", b"GIF89a")):
        return "image/gif"
    if raw.startswith(b"OggS"):
        return "audio/ogg"
    if raw.startswith(b"RIFF") and raw[8:12] == b"WAVE":
        return "audio/wav"
    if raw.startswith(b"RIFF") and raw[8:12] == b"WEBP":
        return "image/webp"
    if raw.startswith(b"\xff\xd8\xff"):
        return "image/jpeg"
    if raw.startswith(b"\x89PNG\r\n\x1a\n"):
        return "image/png"
    if kind in {"audio", "ptt", "voice"}:
        if raw[4:8] == b"ftyp":
            return "audio/mp4"
        if raw.startswith(b"ID3") or (len(raw) > 2 and raw[0] == 255 and raw[1] & 224 == 224):
            return "audio/mpeg"
    if path.suffix.lower() in (".opus", ".ogg"):
        return "audio/ogg"
    return mimetypes.guess_type(path.name)[0]


def _understand(chat, message, deadline=None, checkpoint=None):
    if checkpoint: checkpoint()
    from service import app
    physical = app.aliasdb.message_location(chat, message, app.wa.MESSAGES_DB_PATH)
    remaining = deadline - time.time() if deadline is not None else 80
    if remaining < 8:
        raise ValueError("Media processing deadline reached")
    # The Go bridge can take up to 50 seconds, including a phone/CDN retry.
    # Reserve time for Gemini and the outgoing reply.
    response = bridge_client.post("/download", {"message_id": message, "chat_jid": physical},
                                  timeout=(4, min(55, max(2, remaining - 7))))
    if checkpoint: checkpoint()
    path = Path(response.get("path") or "/").resolve()
    store = (app.ROOT / "vendor/whatsapp-bridge/store").resolve()
    if not path.is_relative_to(store) or not path.is_file() or not 0 < path.stat().st_size <= MAX_BYTES:
        raise ValueError("Media unavailable or exceeds 8 MB")
    raw = path.read_bytes()
    mime = mime_for(path, response.get("media_type", ""), raw)
    if mime not in {"audio/ogg", "audio/mp4", "audio/mpeg", "audio/wav", "image/jpeg", "image/png", "image/webp"}:
        raise ValueError("Unsupported media type")
    if checkpoint: checkpoint()
    part = {"inlineData": {"mimeType": mime, "data": base64.b64encode(raw).decode("ascii")}}
    instruction = "Transcribe speech faithfully in its original language; mark unclear parts." if mime.startswith("audio/") else "Describe visible details and text without guessing."
    from service import gemini
    return gemini.generate([], instruction, media=part, attempts=2, deadline=deadline, checkpoint=checkpoint)["draft"][:12000]


def understand(chat, message, deadline=None, checkpoint=None):
    """Bound media CPU/memory and network work across direct and automatic requests."""
    budget = max(0, deadline - time.time()) if deadline is not None else 85
    end = time.time() + budget - 7
    while True:
        if checkpoint: checkpoint()
        remaining = end - time.time()
        if remaining <= 0:
            raise ValueError("Media worker busy or deadline reached")
        if _MEDIA_LIMIT.acquire(timeout=min(0.5, remaining)):
            break
    try:
        if checkpoint: checkpoint()
        return _understand(chat, message, deadline=deadline, checkpoint=checkpoint)
    finally:
        _MEDIA_LIMIT.release()


def exact_message(w, jid, mid):
    from service.read_store import ReadStore
    jid = w.canon(jid)
    with ReadStore(w.messages).connection(jid) as db:
        row = db.execute("SELECT id,chat_jid,content,media_type FROM messages WHERE chat_jid=? AND id=?", (jid, mid)).fetchone()
    if not row:
        raise ValueError("Message unavailable in this conversation")
    source = dict(row)
    if str(source.get("media_type") or "").startswith("view_once_"):
        raise ValueError("View-once content is unavailable")
    return source


def source_version(w,jid,mid):
    """Fingerprint current authorized source metadata, not URLs or secret keys.

    Every physical alias is checked, including view-once markers. If no verified
    content hash exists, the attachment may be processed but never cached.
    """
    import aliasdb
    mapping=aliasdb.mapping(w.messages)
    canonical=mapping.get(jid,jid)
    if canonical!=jid:
        raise ValueError("Conversation identity changed; refresh")
    aliases=sorted({jid}|{a for a,v in mapping.items() if v==jid and "@" in a})
    marks=",".join("?" for _ in aliases)
    with contextlib.closing(sqlite3.connect(w.messages.resolve().as_uri()+"?mode=ro",uri=True,timeout=2)) as db:
        db.execute("BEGIN")
        cols={r[1] for r in db.execute("PRAGMA table_info(messages)")}
        optional=[x for x in ("file_sha256","file_enc_sha256","file_length","edit_count","is_edited") if x in cols]
        rows=db.execute("SELECT chat_jid,media_type,content,timestamp"+(","+",".join(optional) if optional else "")+
                        " FROM messages WHERE id=? AND chat_jid IN ("+marks+") ORDER BY chat_jid,rowid",(mid,*aliases)).fetchall()
    if not rows or any(str(r[1] or "").startswith("view_once_") for r in rows):
        raise ValueError("Media unavailable or view-once")
    if not any(r[1] in SUPPORTED for r in rows):
        raise ValueError("Media unavailable")
    if aliasdb.mapping(w.messages)!=mapping:
        raise ValueError("Conversation identity changed; refresh")
    # The bridge verifies the downloaded plaintext hash. Do not cache if
    # any candidate physical media copy lacks that hash.
    verified=False
    if "file_sha256" in optional:
        idx=4+optional.index("file_sha256")
        candidates=[r for r in rows if r[1] in SUPPORTED]
        verified=all(isinstance(r[idx],bytes) and len(r[idx])==32 for r in candidates)
    # Different physical copies with different hashes never share a cache entry.
    version=hashlib.sha256(json.dumps(rows,default=lambda x:x.hex() if isinstance(x,bytes) else str(x),
                                      ensure_ascii=False,sort_keys=True).encode()).hexdigest()
    return version,bool(verified)


def init_cache(db):
    db.execute("""CREATE TABLE IF NOT EXISTS media_cache_v2(
        jid TEXT NOT NULL,mid TEXT NOT NULL,version TEXT NOT NULL,model TEXT NOT NULL,
        analysis TEXT NOT NULL,created REAL NOT NULL,PRIMARY KEY(jid,mid))""")
    db.execute("CREATE INDEX IF NOT EXISTS media_cache_v2_created ON media_cache_v2(created)")


def _cached(w,jid,mid,version,model):
    with w.db() as db:
        init_cache(db)
        row=db.execute("SELECT analysis FROM media_cache_v2 WHERE jid=? AND mid=? AND version=? AND model=? AND created>?",
                       (jid,mid,version,model,time.time()-CACHE_TTL)).fetchone()
        return row[0] if row else None


def cached_analysis(w,jid,mid):
    """Read-only display path: never return legacy, stale, deleted or private media."""
    from service import gemini
    try:
        version,verified=source_version(w,jid,mid)
        if not verified:return None
        value=_cached(w,jid,mid,version,gemini.MODEL)
        return value if source_version(w,jid,mid)==(version,verified) else None
    except (ValueError,sqlite3.Error,OSError):
        return None


def cached_understand(w,jid,mid,deadline=None,checkpoint=None):
    """One inference per version; waiting requests keep their own deadline/guard."""
    from service import gemini
    if checkpoint:checkpoint()
    key=int.from_bytes(hashlib.sha256((jid+"\x00"+mid).encode()).digest()[:4],"big")
    flight=_FLIGHTS[key%len(_FLIGHTS)]
    end=deadline if deadline is not None else time.time()+85
    while True:
        if checkpoint:checkpoint()
        remaining=end-time.time()
        if remaining<=7:raise ValueError("Media processing deadline reached")
        if flight.acquire(timeout=min(.25,remaining-7)):break
    try:
        if checkpoint:checkpoint()
        before=source_version(w,jid,mid)
        version,verified=before
        if verified:
            cached=_cached(w,jid,mid,version,gemini.MODEL)
            if cached is not None:
                if checkpoint:checkpoint()
                if source_version(w,jid,mid)!=before:raise ValueError("Media source changed")
                return cached
        interpreted=understand(jid,mid,deadline=end,checkpoint=checkpoint)
        if checkpoint:checkpoint()
        if source_version(w,jid,mid)!=before:
            raise ValueError("Media source changed during processing")
        if not isinstance(interpreted,str) or not interpreted.strip():
            raise ValueError("Empty media interpretation")
        if verified:
            with w.db() as db:
                init_cache(db)
                db.execute("INSERT OR REPLACE INTO media_cache_v2 VALUES(?,?,?,?,?,?)",
                           (jid,mid,version,gemini.MODEL,interpreted[:12000],time.time()))
                db.execute("DELETE FROM media_cache_v2 WHERE created<=?",(time.time()-CACHE_TTL,))
                db.execute("DELETE FROM media_cache_v2 WHERE rowid IN (SELECT rowid FROM media_cache_v2 ORDER BY created DESC,rowid DESC LIMIT -1 OFFSET 512)")
        return interpreted
    finally:
        flight.release()


def interpret(w, jid, mid, *, audio_only=False):
    source = exact_message(w,jid,mid)
    kind = source.get("media_type")
    if kind not in SUPPORTED or (audio_only and kind not in {"audio","ptt","voice"}):
        raise ValueError("Select an available voice note or image")
    analysis = cached_understand(w,source["chat_jid"],mid,deadline=time.time()+85)
    return {"status":"completed","message_id":mid,"chat_jid":source["chat_jid"],
            "media_type":kind,"caption":source.get("content") or "",
            "transcript" if kind in {"audio","ptt","voice"} else "description":analysis,
            "note":"AI interpretation; original caption is separate. Unclear details are not verified."}


def incoming_burst(messages, limit=12):
    """Only recent inbound messages since the last outgoing message."""
    result = []
    for message in reversed(messages[-limit:]):
        if message.get("is_from_me"):
            break
        result.append(message)
    return list(reversed(result))


def enrich_context(w, jid, context, deadline, allowed, checkpoint=None):
    from service.gemini import WorkCancelled
    if checkpoint: checkpoint()
    """Interpret recent attachments separately without changing original captions."""
    failures = []
    burst = incoming_burst(context["messages"])
    targets = [m for m in reversed(burst) if m.get("media_type") in SUPPORTED]
    if not allowed:
        for message in targets:
            message["media_status"] = "disabled"
        return failures

    def apply(message):
        try:
            if checkpoint: checkpoint()
            if deadline - time.time() < 8:
                raise ValueError("Media processing deadline reached")
            message["media_analysis"] = cached_understand(w,jid,message["id"],deadline=deadline,checkpoint=checkpoint)
            message["media_status"] = "ready"
            return None
        except WorkCancelled:
            raise
        except Exception as error:
            message["media_status"] = "unavailable"
            return (message["id"],type(error).__name__)

    if len(targets) > 1:
        from concurrent.futures import ThreadPoolExecutor
        with ThreadPoolExecutor(max_workers=2) as pool:
            failures.extend(result for result in pool.map(apply,targets) if result)
    elif targets:
        result = apply(targets[0])
        if result:
            failures.append(result)
    return failures
