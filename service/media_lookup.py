"""Read-only search of current attachment metadata and existing verified cache."""
import sqlite3
from service.read_store import ReadStore,bounds
from service.operator_media import cached_analysis,exact_message
TYPES={"image","audio","voice","ptt","document","video","sticker","location"}
def search(w,query="",chat_jid="",media_types=None,filename="",after="",before="",limit=20,page=0,sender=""):
    bounds(limit,50);bounds(page,1000,0)
    if not isinstance(query,str) or len(query)>200 or not isinstance(filename,str) or len(filename)>200:raise ValueError("Invalid media search")
    if media_types is None:media_types=sorted(TYPES)
    if not isinstance(media_types,list) or not media_types or len(media_types)>len(TYPES) or any(t not in TYPES for t in media_types):raise ValueError("Unsupported media search type")
    jid=w.canon(chat_jid) if chat_jid else None
    store=ReadStore(w.messages)
    rows=store.messages(chat_jid=jid,query=query or None,media_types=media_types,filename=filename or None,
                        after=after or None,before=before or None,limit=limit,page=page,sender_phone_number=sender or None)
    items=[dict(r,match="source_metadata",caption=r.get("content","")) for r in rows]
    matches=[];cache_truncated=False
    enabled=bool(query and page==0 and not(filename or sender or after or before))
    if enabled:
        with w.db() as c:
            if c.execute("SELECT 1 FROM sqlite_master WHERE name='media_cache_v2'").fetchone():
                candidates=c.execute("SELECT jid,mid FROM media_cache_v2 WHERE instr(lower(analysis),lower(?))>0"+(" AND jid=?" if jid else "")+" ORDER BY created DESC LIMIT 21",(query,*([jid] if jid else []))).fetchall()
            else:candidates=[]
        cache_truncated=len(candidates)>20
        for chat,mid in candidates[:20]:
            if len(matches)>=limit:cache_truncated=True;break
            try:
                source=exact_message(w,chat,mid)
                if source["media_type"] not in media_types:continue
                analysis=cached_analysis(w,chat,mid)
                if analysis is not None and query.casefold() in analysis.casefold():
                    matches.append(dict(source,caption=source.get("content",""),analysis=analysis[:1600],match="cached_ai_interpretation"))
            except (ValueError,sqlite3.Error,OSError):continue
    return {"items":items,"derived_matches":matches,"page":page,"has_more":len(items)==limit,
            "derived_matches_truncated":cache_truncated,"derived_search_available":enabled,
            "history_complete":False,"coverage":"Current synced source metadata plus existing validated AI cache only; no automatic download or inference. Document body search not included."}
