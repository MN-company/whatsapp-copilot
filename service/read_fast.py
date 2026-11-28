"""Indexed, bounded canonical reads without copying the message archive.

The legacy snapshot implementation remains the compatibility reference.
Canonical identity is exclusively the authoritative phone/LID map. For each
(canonical chat, message ID) the winning source row uses exactly the legacy
privacy/timestamp/caption/rowid precedence. Filtering applies to that winner.
No durable copies, new service, message mutations, or media secret fields.
"""
import contextlib
import os
from pathlib import Path
import sqlite3

import aliasdb

class Unsupported(Exception):pass

def enabled():
    return os.getenv("COPILOT_FAST_READS","1")!="0"

@contextlib.contextmanager
def connection(path,jid=None):
    if not enabled():raise Unsupported()
    source=Path(path).resolve()
    aliases=aliasdb.mapping(source)
    if not aliases:raise Unsupported()
    with contextlib.closing(sqlite3.connect(source.as_uri()+"?mode=ro",uri=True,timeout=3,isolation_level=None)) as c:
        c.row_factory=sqlite3.Row
        c.execute("PRAGMA cache_size=-4096")
        c.execute("PRAGMA temp_store=MEMORY")
        c.execute("CREATE TEMP TABLE _fast_aliases(alias TEXT PRIMARY KEY,canonical TEXT NOT NULL,canonical_user TEXT NOT NULL)")
        c.executemany("INSERT INTO _fast_aliases VALUES(?,?,?)",
                      [(a,v,v.split('@')[0]) for a,v in aliases.items()])
        c.execute("CREATE INDEX _fast_alias_target ON _fast_aliases(canonical,alias)")
        c.execute("BEGIN")
        c.execute("""CREATE TEMP TABLE _fast_chats AS
            SELECT canonical AS jid,
                   COALESCE(MAX(CASE WHEN original_jid=canonical THEN NULLIF(name,'') END),
                            MAX(NULLIF(name,''))) AS name,
                   MAX(last_message_time) AS last_message_time
            FROM (SELECT COALESCE(a.canonical,c.jid) AS canonical,
                         c.jid AS original_jid,c.name,c.last_message_time
                  FROM main.chats c LEFT JOIN _fast_aliases a ON a.alias=c.jid)
            GROUP BY canonical""")
        c.execute("CREATE UNIQUE INDEX _fast_chat_key ON _fast_chats(jid)")
        if c.execute("SELECT 1 FROM main.sqlite_master WHERE name='contact_nicknames'").fetchone():
            for alias,nickname in c.execute("SELECT jid,nickname FROM main.contact_nicknames WHERE nickname IS NOT NULL AND nickname!='' ORDER BY rowid").fetchall():
                c.execute("UPDATE _fast_chats SET name=? WHERE jid=?",(nickname,aliases.get(alias,alias)))
        columns={r[1] for r in c.execute("PRAGMA main.table_info(messages)")}
        required={"id","chat_jid","sender","content","timestamp","is_from_me","media_type"}
        if not required<=columns:raise Unsupported()
        attention=bool(c.execute("SELECT 1 FROM main.sqlite_master WHERE name='message_attention'").fetchone())
        yield c,columns,attention,aliases.get(jid,jid)

def canonical(row):
    return "COALESCE((SELECT canonical FROM _fast_aliases WHERE alias="+row+".chat_jid),"+row+".chat_jid)"

def canonical_sender(row):
    return "COALESCE((SELECT canonical_user FROM _fast_aliases WHERE alias="+row+".sender),"+row+".sender)"

def alias_set(expr):
    return "(SELECT alias FROM _fast_aliases WHERE canonical="+expr+" UNION SELECT "+expr+")"

def winner(row,canon):
    # id is the leading field of the native (id,chat_jid) primary key.
    # A view-once marker must win even if it is older than a duplicated row.
    return ("(SELECT x.rowid FROM main.messages x WHERE x.id="+row+".id AND x.chat_jid IN "+alias_set(canon)
            +" ORDER BY (COALESCE(x.media_type,'') LIKE 'view_once_%') DESC,"
             "julianday(x.timestamp) DESC,(COALESCE(x.content,'')!='') DESC,x.rowid DESC LIMIT 1)")

def messages(path,fields,*,chat_jid=None,after=None,before=None,query=None,limit=20,page=0,sender_phone_number=None,media_types=None,filename=None):
    with connection(path,chat_jid) as (c,columns,attention,jid):
        canon=canonical("m")
        filters=[];filter_args=[]
        for value,op in ((after,">"),(before,"<")):
            if value:
                filters.append("julianday(m.timestamp)"+op+"julianday(?)")
                filter_args.append(value)
        if media_types:
            filters.append("m.media_type IN ("+",".join("?" for _ in media_types)+")");filter_args.extend(media_types)
        if filename:
            if "filename" not in columns:raise Unsupported()
            filters.append("instr(lower(COALESCE(m.filename,'')),lower(?))>0");filter_args.append(filename)
        if query:
            if media_types:
                expr="COALESCE(m.content,'')" + (" || ' ' || COALESCE(m.filename,'')" if "filename" in columns else "")
                filters.append("instr(lower("+expr+"),lower(?))>0");filter_args.append(query)
            else:
                filters.append("LOWER(m.content) LIKE LOWER(?)");filter_args.append("%"+query+"%")
        if sender_phone_number:
            filters.append(canonical_sender("m")+"=?")
            filter_args.append(sender_phone_number)
        # Exact chat: walk each source alias's (chat_jid,time) index and
        # stop after the requested page. Merging at most N rows per alias
        # is equivalent to taking the global top N canonical winners.
        if jid:
            needed=(page+1)*limit
            raw_jids=[r[0] for r in c.execute("SELECT alias FROM _fast_aliases WHERE canonical=? AND instr(alias,'@')>0 UNION SELECT ?",(jid,jid))]
            if needed*len(raw_jids)>20000:raise Unsupported()
            sql=("SELECT m.rowid AS rid,julianday(m.timestamp) AS stamp FROM main.messages m"
                 " WHERE m.chat_jid=? AND m.rowid="+winner("m","?"))
            if filters:sql+=" AND "+" AND ".join(filters)
            sql+=" ORDER BY julianday(m.timestamp) DESC,m.rowid DESC LIMIT ?"
            candidates=[]
            for raw in raw_jids:
                candidates.extend(c.execute(sql,[raw,jid,jid,*filter_args,needed]).fetchall())
            candidates.sort(key=lambda r:(r["stamp"] if r["stamp"] is not None else float("-inf"),r["rid"]),reverse=True)
            selected_ids=[r["rid"] for r in candidates[page*limit:needed]]
            if not selected_ids:return []
            selected="WITH chosen(rid) AS (VALUES "+",".join("(?)" for _ in selected_ids)+") "
            args=selected_ids
        else:
            clauses=["m.rowid="+winner("m",canon),*filters]
            # Read only winning rowids, in source-index order, before
            # fetching payload fields or joining read-state metadata.
            selected=("WITH chosen AS MATERIALIZED (SELECT m.rowid AS rid FROM main.messages m WHERE "+
                      " AND ".join(clauses)+" ORDER BY julianday(m.timestamp) DESC,m.rowid DESC LIMIT ? OFFSET ?) ")
            args=[*filter_args,limit,page*limit]
        projection=[]
        for field in fields:
            if field=="chat_jid":expr=canon
            elif field=="sender":expr=canonical_sender("m")
            else:expr='m."'+field+'"' if field in columns else "NULL"
            projection.append(expr+' AS "'+field+'"')
        sql=selected+"SELECT "+",".join(projection)+",c.name AS chat_name"
        if attention:
            sql+=",COALESCE(a.read_state,'unknown') AS read_state,a.source AS read_evidence"
        else:sql+=",'unknown' AS read_state"
        sql+=" FROM chosen JOIN main.messages m ON m.rowid=chosen.rid LEFT JOIN _fast_chats c ON c.jid="+canon
        if attention:
            sql+=(" LEFT JOIN main.message_attention a ON a.rowid=(SELECT aa.rowid FROM main.message_attention aa"
                  " WHERE aa.message_id=m.id AND aa.chat_jid IN "+alias_set(canon)+
                  " ORDER BY (aa.read_state='read') DESC,aa.observed_at DESC,aa.rowid LIMIT 1)")
        sql+=" ORDER BY julianday(m.timestamp) DESC,m.rowid DESC"
        return c.execute(sql,args).fetchall()

def chats(path,*,query=None,limit=20,page=0,sort_by="last_active",jid=None,allowed=None):
    with connection(path,jid) as (c,columns,attention,canonical_jid):
        # Select one newest winning message *per raw alias*, then merge
        # only those rowids. A chat/time index can stop after its first winner.
        # This avoids scanning every message in every chat to order chat cards.
        clauses=[];args=[]
        if canonical_jid:
            clauses.append("c.jid=?");args.append(canonical_jid)
        if query:
            clauses.append("(LOWER(c.name) LIKE LOWER(?) OR c.jid LIKE ?)");args.extend(("%"+query+"%","%"+query+"%"))
        if allowed is not None:
            if not allowed:return []
            c.execute("CREATE TEMP TABLE _fast_allowed(jid TEXT PRIMARY KEY)")
            c.executemany("INSERT OR IGNORE INTO _fast_allowed VALUES(?)",[(j,) for j in allowed])
            clauses.append("EXISTS(SELECT 1 FROM _fast_allowed f WHERE f.jid=c.jid)")
        where=" WHERE "+" AND ".join(clauses) if clauses else ""
        sql=("WITH selected_chats AS MATERIALIZED (SELECT c.* FROM _fast_chats c"+where+"),"
             " raw_sources AS MATERIALIZED (SELECT jid AS raw_jid,jid AS canonical FROM selected_chats"
             " UNION SELECT a.alias,c.jid FROM selected_chats c JOIN _fast_aliases a ON a.canonical=c.jid),"
             " raw_latest AS MATERIALIZED (SELECT r.canonical,(SELECT z.rowid FROM main.messages z"
             " WHERE z.chat_jid=r.raw_jid AND z.rowid="+winner("z","r.canonical")+
             " ORDER BY julianday(z.timestamp) DESC,z.rowid DESC LIMIT 1) AS rid FROM raw_sources r),"
             " ranked AS (SELECT r.canonical,r.rid,ROW_NUMBER() OVER(PARTITION BY r.canonical"
             " ORDER BY julianday(t.timestamp) DESC,t.rowid DESC) AS rk"
             " FROM raw_latest r JOIN main.messages t ON t.rowid=r.rid)"
             " SELECT c.jid,c.name,COALESCE(m.timestamp,c.last_message_time) AS last_message_time,"
             "m.content AS last_message,m.id AS last_message_id,"+canonical_sender("m")+" AS last_sender,"
             "m.is_from_me AS last_is_from_me,m.media_type AS last_media_type"
             " FROM selected_chats c LEFT JOIN ranked l ON l.canonical=c.jid AND l.rk=1"
             " LEFT JOIN main.messages m ON m.rowid=l.rid")
        sql+=" ORDER BY "+("c.name,c.jid" if sort_by=="name" else "julianday(COALESCE(m.timestamp,c.last_message_time)) DESC,c.jid")+" LIMIT ? OFFSET ?"
        return c.execute(sql,[*args,limit,page*limit]).fetchall()
