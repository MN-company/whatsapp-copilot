"""Read-only native WhatsApp evidence. Never imports or invents messages.
Native desktop storage is itself a snapshot, not proof of phone completeness.
"""
import contextlib,sqlite3
from pathlib import Path
from datetime import datetime,timezone
import aliasdb
NATIVE=Path.home()/'Library/Group Containers/group.net.whatsapp.WhatsApp.shared/ChatStorage.sqlite'
def compare(messages,jid):
    result={'native_snapshot_available':False,'phone_completeness':'unknown'}
    if not NATIVE.is_file():return result
    aliases=aliasdb.chat_aliases(jid,messages)
    slots=','.join('?' for _ in aliases)
    try:
        with contextlib.closing(sqlite3.connect(NATIVE.as_uri()+'?mode=ro',uri=True,timeout=1)) as c:
            rows=c.execute('SELECT Z_PK FROM ZWACHATSESSION WHERE ZCONTACTJID IN ('+slots+')',aliases).fetchall()
            if not rows:return result
            keys=[r[0] for r in rows];marks=','.join('?' for _ in keys)
            # Text/media rows are comparable; empty rows cannot safely be classified.
            latest=c.execute('SELECT ZMESSAGEDATE,ZSTANZAID FROM ZWAMESSAGE WHERE ZCHATSESSION IN ('+marks+') AND (length(ZTEXT)>0 OR ZMEDIAITEM IS NOT NULL) ORDER BY ZMESSAGEDATE DESC LIMIT 1',keys).fetchone()
            event=c.execute('SELECT MAX(ZMESSAGEDATE) FROM ZWAMESSAGE WHERE ZCHATSESSION IN ('+marks+')',keys).fetchone()[0]
        with contextlib.closing(sqlite3.connect(Path(messages).resolve().as_uri()+'?mode=ro',uri=True,timeout=1)) as c:
            bridge=c.execute('SELECT id,unixepoch(timestamp) FROM messages WHERE chat_jid IN ('+slots+') ORDER BY julianday(timestamp) DESC,rowid DESC LIMIT 1',aliases).fetchone()
            present=bool(latest and c.execute('SELECT 1 FROM messages WHERE chat_jid IN ('+slots+') AND id=?',[*aliases,latest[1]]).fetchone())
        stamp=lambda t:datetime.fromtimestamp(t+978307200,timezone.utc).isoformat() if t is not None else None
        result.update(native_snapshot_available=True,native_latest_message_at=stamp(latest[0]) if latest else None,native_latest_event_at=stamp(event),native_latest_unclassified_at=stamp(event) if latest and event>latest[0] else None,native_has_unclassified_newer=bool(latest and event>latest[0]),
                      native_latest_message_present=present,stale_vs_native=bool(latest and (not bridge or latest[0]+978307200>bridge[1]+1 or not present)),
                      comparison_scope='Native Mac snapshot only; phone history may be newer. Rows without text/media are unclassified, and may include unavailable view-once messages.')
    except (sqlite3.Error,OSError):pass
    return result


# Native Mac metadata can be slow or locked. It must not hold up chat context.
# Cached evidence is usable only for the exact native/source file revisions.
from collections import OrderedDict
from concurrent.futures import ThreadPoolExecutor, TimeoutError
import threading
_PROBES=OrderedDict()
_PROBE_LOCK=threading.Lock()
_PROBE_POOL=ThreadPoolExecutor(max_workers=1,thread_name_prefix='wa-native-metadata')
def _file_revision(path):
    rows=[]
    for p in (Path(path),Path(str(path)+'-wal')):
        try:
            st=p.stat();rows.append((st.st_ino,st.st_size,st.st_mtime_ns,st.st_ctime_ns))
        except OSError:rows.append(None)
    return tuple(rows)
def compare_bounded(messages,jid,budget=.03):
    if __import__("os").environ.get("DISABLE_NATIVE_COMPARISON")=="1":return {"native_snapshot_available":False,"phone_completeness":"unknown","native_comparison_state":"disabled","comparison_scope":"Only the shared bridge snapshot is used."}
    unknown={'native_snapshot_available':False,'phone_completeness':'unknown','native_comparison_state':'pending',
             'comparison_scope':'Native comparison pending; no completeness claim.'}
    if not NATIVE.is_file():return dict(unknown,native_comparison_state='unavailable')
    aliases=tuple(aliasdb.chat_aliases(jid,messages))
    key=(str(Path(messages).resolve()),aliases,_file_revision(messages),_file_revision(NATIVE))
    with _PROBE_LOCK:
        future=_PROBES.get(key)
        if future is None:
            while len(_PROBES)>=8:
                done=next((k for k,v in _PROBES.items() if v.done()),None)
                if done is None:return unknown
                _PROBES.pop(done)
            future=_PROBE_POOL.submit(compare,messages,jid);_PROBES[key]=future
        _PROBES.move_to_end(key)
    try:
        result=future.result(timeout=budget)
        return dict(result,native_comparison_state='checked' if result.get('native_snapshot_available') else 'unavailable')
    except TimeoutError:return unknown
    except Exception:return dict(unknown,native_comparison_state='unavailable')
