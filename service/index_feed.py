"""Drain source events into FTS with an atomic destination cursor.
A bootstrap bridges pre-upgrade history; regular ticks touch only changed IDs.
"""
import contextlib
import hashlib
import json
import sqlite3
import time
import aliasdb
from service import changefeed


def sync(w,batch=1000):
    mapping=aliasdb.mapping(w.messages)
    digest=hashlib.sha256(json.dumps(sorted(mapping.items())).encode()).hexdigest()
    groups={}
    for alias,canonical in mapping.items():
        if '@' in alias:groups.setdefault(canonical,set()).update((alias,canonical))
    with w.db() as c:
        cursors={r[0]:r[1] for r in c.execute('SELECT name,value FROM cursors')}
    reset=cursors.get('feed_mapping')!=digest
    boot=cursors.get('feed_bootstrap_done')!='1' or reset
    origin=None if reset else cursors.get('feed_origin')
    row_cursor=0 if reset else int(cursors.get('feed_bootstrap_rowid','0'))
    cursor=int(cursors.get('feed_cursor','0'))
    with contextlib.closing(sqlite3.connect(w.messages.as_uri()+'?mode=ro',uri=True)) as src:
        src.row_factory=sqlite3.Row;src.execute('BEGIN')
        generation=src.execute("SELECT value FROM copilot_source_meta WHERE name='generation'").fetchone()
        generation=generation[0] if generation else ''
        if cursors.get('feed_generation')!=generation:
            boot=True;row_cursor=0;origin=None
        current=changefeed.head(src)
        first=src.execute(f'SELECT MIN(seq) FROM {changefeed.FEED}').fetchone()[0]
        if not boot and (cursor>current or (first is not None and cursor<first-1)):
            boot=True;row_cursor=0;origin=None
        cols={r[1] for r in src.execute('PRAGMA table_info(messages)')}
        fields='id,chat_jid,content,sender,timestamp,is_from_me,media_type,'+('filename' if 'filename' in cols else "'' AS filename")
        if boot:
            if origin is None:origin=str(current)
            rows=src.execute('SELECT rowid,'+fields+' FROM messages WHERE rowid>? ORDER BY rowid LIMIT ?',(row_cursor,batch)).fetchall()
            keys={(mapping.get(r['chat_jid'],r['chat_jid']),r['id']) for r in rows}
            if rows:row_cursor=rows[-1]['rowid']
            has_more=len(rows)==batch
            if not has_more:cursor=int(origin)
            scanned=len(rows)
        else:
            events=src.execute(f'SELECT * FROM {changefeed.FEED} WHERE seq>? ORDER BY seq LIMIT ?',(cursor,batch)).fetchall()
            keys={(mapping.get(r['chat_jid'],r['chat_jid']),r['message_id']) for r in events if r['operation'] in ('message_upsert','message_delete')}
            if events:cursor=events[-1]['seq']
            has_more=cursor<current;scanned=len(events)
        valid_pairs={(mapping.get(r[0],r[0]),r[1]) for r in src.execute('SELECT chat_jid,id FROM messages')} if boot and not has_more else None
        jobs=[]
        for jid,mid in keys:
            aliases=sorted(groups.get(jid,{jid}))
            row=src.execute('SELECT '+fields+' FROM messages WHERE id=? AND chat_jid IN ('+','.join('?' for _ in aliases)+') ORDER BY julianday(timestamp) DESC,rowid DESC LIMIT 1',[mid,*aliases]).fetchone()
            jobs.append((jid,mid,aliases,dict(row) if row else None))
    changed=0
    with w.db() as c:
        for jid,mid,aliases,r in jobs:
            # Only derived index entries are reconciled, never source messages.
            for alias in aliases:
                if alias!=jid:
                    c.execute('DELETE FROM history WHERE rowid IN (SELECT seq FROM events WHERE jid=? AND message_id=?)',(alias,mid))
                    c.execute('DELETE FROM events WHERE jid=? AND message_id=?',(alias,mid))
            old=c.execute('SELECT seq,hash FROM events WHERE jid=? AND message_id=?',(jid,mid)).fetchone()
            if r is None:
                if old:
                    c.execute('DELETE FROM history WHERE rowid=?',(old['seq'],));c.execute('DELETE FROM events WHERE seq=?',(old['seq'],));changed+=1
                continue
            h=hashlib.sha256(json.dumps([r[k] for k in ('content','timestamp','is_from_me','media_type','filename','sender')]).encode()).hexdigest()
            if old and old['hash']==h:continue
            c.execute('INSERT INTO events(jid,message_id,content,sender,at,is_from_me,media_type,filename,hash) VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(jid,message_id) DO UPDATE SET content=excluded.content,sender=excluded.sender,at=excluded.at,is_from_me=excluded.is_from_me,media_type=excluded.media_type,filename=excluded.filename,hash=excluded.hash',(jid,mid,r['content'] or '',r['sender'],r['timestamp'],r['is_from_me'],r['media_type'] or '',r['filename'] or '',h))
            seq=old['seq'] if old else c.execute('SELECT seq FROM events WHERE jid=? AND message_id=?',(jid,mid)).fetchone()[0]
            c.execute('DELETE FROM history WHERE rowid=?',(seq,));c.execute('INSERT INTO history(rowid,content,filename,jid,message_id) VALUES(?,?,?,?,?)',(seq,r['content'] or '',r['filename'] or '',jid,mid));changed+=1
        if valid_pairs is not None:
            for row in c.execute('SELECT seq,jid,message_id FROM events').fetchall():
                if (row['jid'],row['message_id']) not in valid_pairs:
                    c.execute('DELETE FROM history WHERE rowid=?',(row['seq'],));c.execute('DELETE FROM events WHERE seq=?',(row['seq'],))
        for name,value in {'feed_generation':generation,'feed_mapping':digest,'feed_cursor':str(cursor),'feed_origin':str(origin if origin is not None else cursors.get('feed_origin',0)),'feed_bootstrap_rowid':str(row_cursor),'feed_bootstrap_done':'0' if boot and has_more else '1','last_scan':str(time.time())}.items():
            c.execute('INSERT OR REPLACE INTO cursors VALUES(?,?)',(name,value))
    # Retain a recovery window, pruning only after the destination cursor commits.
    if cursor>100000 and not has_more:
        with contextlib.suppress(sqlite3.Error):
            with contextlib.closing(sqlite3.connect(w.messages,timeout=.1)) as source:
                with source:source.execute(f'DELETE FROM {changefeed.FEED} WHERE seq<?',(cursor-50000,))
    w.refresh_contacts(force=False)
    return {'available':True,'mode':'transactional_changefeed','scanned':scanned,'changed':changed,'has_more':has_more or cursor<current,'source_cursor':cursor,'source_head':current,'bootstrap':boot and has_more,'scope':'synchronized bridge events; phone-history completeness unknown'}
