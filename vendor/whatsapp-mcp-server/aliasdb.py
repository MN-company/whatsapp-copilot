"""Read-only, unified views using WhatsApp's authoritative phone/LID mapping.
No names are used to merge identities; no source messages are rewritten.
"""
from sqlite3 import *
import sqlite3 as _sql
from contextlib import closing,suppress
from pathlib import Path
from collections import OrderedDict
import threading
_SNAPSHOTS=OrderedDict()
_SNAPSHOT_LOCK=threading.Lock()

def _revision(path):
    result=[]
    for db in (path,):
        for f in (db,Path(str(db)+"-wal")):
            try:
                st=f.stat();result.append(None if str(f).endswith('-wal') and st.st_size<=32 else (st.st_ino,st.st_size,st.st_mtime_ns,st.st_ctime_ns))
            except FileNotFoundError:result.append(None)
    return tuple(result)


def source_revision(path,aliases=None):
    """Use transactional chat versions when installed; otherwise conservative files."""
    try:
        with closing(_sql.connect(Path(path).resolve().as_uri()+'?mode=ro',uri=True)) as c:
            if c.execute("SELECT 1 FROM sqlite_master WHERE name='copilot_source_meta'").fetchone():
                active=c.execute("SELECT value FROM copilot_source_meta WHERE name='active'").fetchone()
                if active and active[0]=='1':
                    generation=c.execute("SELECT value FROM copilot_source_meta WHERE name='generation'").fetchone()
                    schema=(c.execute('PRAGMA schema_version').fetchone()[0],generation[0] if generation else '')
                    if aliases:
                        rows=c.execute('SELECT chat_jid,revision FROM copilot_chat_versions WHERE chat_jid IN ('+','.join('?' for _ in aliases)+') ORDER BY chat_jid',aliases).fetchall()
                        return ('chats-v1',schema,tuple(rows))
                    return ('all-v1',schema,c.execute('SELECT COALESCE(MAX(seq),0) FROM copilot_source_changes').fetchone()[0])
    except _sql.Error:pass
    return ('files',_revision(Path(path)))

def mapping(path):
    session=Path(path).resolve().parent/'whatsapp.db'
    aliases={}
    if session.exists():
        with closing(_sql.connect(session.as_uri()+'?mode=ro',uri=True)) as c:
            if c.execute("SELECT 1 FROM sqlite_master WHERE name='whatsmeow_lid_map'").fetchone():
                for lid,pn in c.execute('SELECT lid,pn FROM whatsmeow_lid_map'):
                    lid=lid if '@' in lid else lid+'@lid';pn=pn if '@' in pn else pn+'@s.whatsapp.net'
                    for a in (lid,pn,lid.split('@')[0],pn.split('@')[0]):aliases[a]=pn
    return aliases

def canonical_jid(jid,path):return mapping(path).get(jid,jid)
def chat_aliases(jid,path):
    m=mapping(path);canonical=m.get(jid,jid)
    return sorted({canonical,jid}|{a for a,c in m.items() if c==canonical and '@' in a})

def message_location(jid,message_id,path):
    aliases=chat_aliases(jid,path)
    with closing(_sql.connect(Path(path).resolve().as_uri()+'?mode=ro',uri=True)) as c:
        marks=','.join('?' for _ in aliases)
        args=[message_id,*aliases]
        cols={r[1] for r in c.execute('PRAGMA table_info(messages)')}
        if 'media_type' in cols and c.execute("SELECT 1 FROM messages WHERE id=? AND chat_jid IN ("+marks+") AND media_type LIKE 'view_once_%' LIMIT 1",args).fetchone():
            raise ValueError('View-once content is unavailable')
        completeness="(length(media_key)=32 AND file_length>0 AND COALESCE(url,'')!='') DESC," if {'media_key','file_length','url'}<=cols else ''
        row=c.execute('SELECT chat_jid FROM messages WHERE id=? AND chat_jid IN ('+marks+') ORDER BY '+completeness+'julianday(timestamp) DESC,rowid DESC LIMIT 1',args).fetchone()
    if not row:raise ValueError('Message not available in this conversation')
    return row[0]

def _build_snapshot(path,*args,chat_jid=None,_mapping=None,**kwargs):
    source=Path(path).resolve();m=mapping(source) if _mapping is None else _mapping
    if not m:return _sql.connect(path,*args,**kwargs)
    canonical=m.get(chat_jid,chat_jid)
    scope=sorted({chat_jid,canonical}|{a for a,v in m.items() if v==canonical and '@' in a}) if chat_jid else []
    predicate=' WHERE m.chat_jid IN ('+','.join('?' for _ in scope)+')' if scope else ''
    c=_sql.connect(':memory:',uri=True)
    try:
        c.execute('ATTACH DATABASE ? AS src',(source.as_uri()+'?mode=ro',))
        c.execute('CREATE TABLE _aliases(alias TEXT PRIMARY KEY,canonical TEXT,canonical_user TEXT)')
        c.executemany('INSERT INTO _aliases VALUES(?,?,?)',[(a,v,v.split('@')[0]) for a,v in m.items()])
        # The old correlated scalar subquery referenced v.canonical from a
        # grouped view. That is not resolvable on some SQLite versions (including
        # the test environment). Prefer the canonical chat's name, then any
        # nonempty alias name, without a correlated reference.
        c.execute('''CREATE TABLE chats AS
            SELECT canonical AS jid,
                   COALESCE(MAX(CASE WHEN original_jid=canonical THEN NULLIF(name,'') END),
                            MAX(NULLIF(name,''))) AS name,
                   MAX(last_message_time) AS last_message_time
            FROM (SELECT COALESCE(a.canonical,c.jid) AS canonical,
                         c.jid AS original_jid,c.name,c.last_message_time
                  FROM src.chats c LEFT JOIN _aliases a ON a.alias=c.jid)
            GROUP BY canonical''')
        if c.execute("SELECT 1 FROM src.sqlite_master WHERE name='contact_nicknames'").fetchone():
            for alias,nickname in c.execute("SELECT jid,nickname FROM src.contact_nicknames WHERE nickname IS NOT NULL AND nickname!='' ORDER BY rowid").fetchall():
                c.execute('UPDATE chats SET name=? WHERE jid=?',(nickname,m.get(alias,alias)))
        columns=[r[1] for r in c.execute('PRAGMA src.table_info(messages)')]
        expressions=[]
        for name in columns:
            if name=='chat_jid':expr='COALESCE(a.canonical,m.chat_jid)'
            elif name=='sender':expr='COALESCE((SELECT canonical_user FROM _aliases WHERE alias=m.sender),m.sender)'
            else:expr='m."'+name+'"'
            expressions.append(expr+' AS "'+name+'"')
        # Prefer privacy markers, then the newest nonempty text/caption.
        ordering = "julianday(m.timestamp) DESC,m.rowid DESC"
        if 'content' in columns:
            ordering = "julianday(m.timestamp) DESC,(COALESCE(m.content,'')!='') DESC,m.rowid DESC"
        if 'media_type' in columns:
            ordering = "(COALESCE(m.media_type,'') LIKE 'view_once_%') DESC," + ordering
        c.execute('CREATE TABLE messages AS SELECT rowid,'+','.join('"'+n+'"' for n in columns)+' FROM (SELECT m.rowid AS rowid,'+','.join(expressions)+',ROW_NUMBER() OVER(PARTITION BY COALESCE(a.canonical,m.chat_jid),m.id ORDER BY '+ordering+') AS _rank FROM src.messages m LEFT JOIN _aliases a ON a.alias=m.chat_jid'+predicate+') WHERE _rank=1',scope)
        tables={r[0] for r in c.execute("SELECT name FROM src.sqlite_master WHERE type='table'")}
        if 'message_attention' in tables:
            c.execute('''CREATE TABLE message_attention AS SELECT chat_jid,message_id,sender_jid,read_state,source,observed_at FROM
                (SELECT COALESCE(a.canonical,m.chat_jid) AS chat_jid,m.message_id,m.sender_jid,m.read_state,m.source,m.observed_at,ROW_NUMBER() OVER(PARTITION BY COALESCE(a.canonical,m.chat_jid),m.message_id ORDER BY (m.read_state='read') DESC,m.observed_at DESC) AS _rank FROM src.message_attention m LEFT JOIN _aliases a ON a.alias=m.chat_jid'''+predicate+') WHERE _rank=1',scope)
        if 'chat_read_state' in tables:
            c.execute('''CREATE TABLE chat_read_state AS SELECT chat_jid,unread_count,marked_unread,source,event_time,observed_at FROM
                (SELECT COALESCE(a.canonical,m.chat_jid) AS chat_jid,m.unread_count,m.marked_unread,m.source,m.event_time,m.observed_at,ROW_NUMBER() OVER(PARTITION BY COALESCE(a.canonical,m.chat_jid) ORDER BY m.event_time DESC,m.observed_at DESC) AS _rank FROM src.chat_read_state m LEFT JOIN _aliases a ON a.alias=m.chat_jid'''+predicate+') WHERE _rank=1',scope)
        if 'copilot_source_meta' in tables:
            c.execute('CREATE TABLE copilot_source_meta AS SELECT * FROM src.copilot_source_meta')
        if 'copilot_chat_versions' in tables:
            c.execute('CREATE TABLE copilot_chat_versions AS SELECT * FROM src.copilot_chat_versions')
        c.execute('CREATE INDEX messages_chat_latest ON messages(chat_jid,julianday(timestamp) DESC,rowid DESC)')
        c.execute('CREATE INDEX messages_id_chat ON messages(id,chat_jid)')
        c.execute('CREATE UNIQUE INDEX messages_source_row ON messages(rowid)')
        if 'message_attention' in tables:c.execute('CREATE INDEX attention_chat_message ON message_attention(chat_jid,message_id)')
        c.commit()
        return c
    except Exception:c.close();raise


def _apply_delta(source,data,old_revision,new_revision,mapping):
    """Patch an account-wide snapshot using only chats named in committed events."""
    if old_revision[0]!='all-v1' or new_revision[0]!='all-v1' or old_revision[1]!=new_revision[1] or new_revision[2]<old_revision[2]:return None
    with closing(_sql.connect(source.as_uri()+'?mode=ro',uri=True)) as src:
        first=src.execute('SELECT MIN(seq) FROM copilot_source_changes').fetchone()[0]
        if first is not None and old_revision[2]<first-1:return None
        affected={mapping.get(r[0],r[0]) for r in src.execute('SELECT DISTINCT chat_jid FROM copilot_source_changes WHERE seq>? AND seq<=?',(old_revision[2],new_revision[2]))}
    if len(affected)>32:return None
    c=_sql.connect(':memory:');c.deserialize(data)
    try:
        tables={r[0] for r in c.execute("SELECT name FROM sqlite_master WHERE type='table'")}
        for jid in affected:
            aliases=sorted({jid}|{a for a,v in mapping.items() if v==jid and '@' in a})
            with closing(_build_snapshot(source,chat_jid=jid,_mapping=mapping)) as patch:
                for table,column,keys in [('messages','chat_jid',[jid]),('chats','jid',[jid]),('message_attention','chat_jid',[jid]),('chat_read_state','chat_jid',[jid]),('copilot_chat_versions','chat_jid',aliases)]:
                    if table not in tables:continue
                    marks=','.join('?' for _ in keys)
                    c.execute('DELETE FROM '+table+' WHERE '+column+' IN ('+marks+')',keys)
                    rows=patch.execute('SELECT * FROM '+table+' WHERE '+column+' IN ('+marks+')',keys).fetchall()
                    if rows:c.executemany('INSERT INTO '+table+' VALUES('+','.join('?' for _ in rows[0])+')',rows)
        c.commit()
        if source_revision(source)!=new_revision:c.close();return None
        return c
    except BaseException:c.close();raise

def connect(path,*args,chat_jid=None,**kwargs):
    """Fresh revision-checked snapshot, independent connection per caller.

    Cache contains only serialized in-memory SQLite, never message responses.
    Source database/WAL or authoritative mapping changes invalidate reuse.
    """
    source=Path(path).resolve()
    with _SNAPSHOT_LOCK:
        aliases=mapping(source)
        alias_revision=tuple(sorted(aliases.items()))
        key=(str(source),aliases.get(chat_jid,chat_jid))
        scope=sorted({chat_jid,aliases.get(chat_jid,chat_jid)}|{a for a,v in aliases.items() if v==aliases.get(chat_jid,chat_jid) and '@' in a}) if chat_jid else None
        revision=(source_revision(source,scope),alias_revision)
        cached=_SNAPSHOTS.get(key)
        if cached and cached[0]==revision:
            data=cached[1];_SNAPSHOTS.move_to_end(key)
        else:
            built=None
            if not chat_jid and cached and cached[0][1]==alias_revision:
                with suppress(_sql.Error):
                    built=_apply_delta(source,cached[1],cached[0][0],revision[0],aliases)
            if built is None:built=_build_snapshot(source,*args,chat_jid=chat_jid,_mapping=aliases,**kwargs)
            # No authoritative aliases: keep the original direct connection.
            if not built.execute("SELECT 1 FROM sqlite_master WHERE name='_aliases'").fetchone():return built
            try:data=built.serialize()
            finally:built.close()
            if (source_revision(source,scope),tuple(sorted(mapping(source).items())))==revision:
                if len(data)<=6_000_000:
                    _SNAPSHOTS[key]=(revision,data);_SNAPSHOTS.move_to_end(key)
                    while len(_SNAPSHOTS)>8 or sum(len(entry[1]) for entry in _SNAPSHOTS.values())>12_000_000:
                        _SNAPSHOTS.popitem(last=False)
                else:
                    _SNAPSHOTS.pop(key,None)
    c=_sql.connect(':memory:')
    try:c.deserialize(data);return c
    except BaseException:c.close();raise
