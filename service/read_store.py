"""Canonical read model used by Copilot, legacy MCP and Extended adapters.
Only public message fields leave this layer: never media keys or download URLs.
"""
import contextlib
import hashlib
import json
import re
import sqlite3
from pathlib import Path
from datetime import datetime
import aliasdb
from service import read_fast

FIELDS=('id','chat_jid','sender','content','timestamp','is_from_me','media_type','filename','file_length','sender_name','quoted_message_id','quoted_sender_name','reply_to_message_id','edit_count','is_edited','is_forwarded','is_system_message','system_message_type')

def bounds(value,maximum=100,minimum=1):
    if type(value) is not int or not minimum<=value<=maximum:raise ValueError('Read limit out of bounds')
    return value

class ReadStore:
    def __init__(self,path):self.path=Path(path).resolve()
    def canonical(self,jid):return aliasdb.canonical_jid(jid,self.path)
    @contextlib.contextmanager
    def connection(self,jid=None):
        with contextlib.closing(aliasdb.connect(self.path,chat_jid=jid)) as c:
            c.row_factory=sqlite3.Row
            c.execute("BEGIN")
            yield c
    @staticmethod
    def tables(c):return {r[0] for r in c.execute("SELECT name FROM sqlite_master WHERE type IN ('table','view') UNION SELECT name FROM sqlite_temp_master WHERE type IN ('table','view')")}
    @staticmethod
    def rows_for_chat(c,jid,limit=40):
        if 'message_attention' in ReadStore.tables(c):
            rows=c.execute('''SELECT m.id,m.chat_jid,m.sender,m.content,m.timestamp,m.is_from_me,m.media_type,
                COALESCE(a.read_state,'unknown') AS read_state,a.source AS read_evidence,a.sender_jid
                FROM messages m LEFT JOIN message_attention a ON a.chat_jid=m.chat_jid AND a.message_id=m.id
                WHERE m.chat_jid=? ORDER BY julianday(m.timestamp) DESC,m.rowid DESC LIMIT ?''',(jid,limit)).fetchall()
        else:
            rows=c.execute("SELECT id,chat_jid,sender,content,timestamp,is_from_me,media_type,'unknown' AS read_state,NULL AS read_evidence,NULL AS sender_jid FROM messages WHERE chat_jid=? ORDER BY julianday(timestamp) DESC,rowid DESC LIMIT ?",(jid,limit)).fetchall()
        return [dict(r) for r in reversed(rows)]
    def revision(self,c,jid):
        if 'copilot_chat_versions' not in self.tables(c):return {'available':False,'scope':'local bridge snapshot'}
        generation=''
        if 'copilot_source_meta' in self.tables(c):
            meta={r[0]:r[1] for r in c.execute('SELECT name,value FROM copilot_source_meta')}
            if meta.get('active')!='1':return {'available':False,'scope':'local bridge snapshot'}
            generation=meta.get('generation','')
        aliases=aliasdb.chat_aliases(jid,self.path)
        values=c.execute('SELECT chat_jid,revision FROM copilot_chat_versions WHERE chat_jid IN ('+','.join('?' for _ in aliases)+') ORDER BY chat_jid',aliases).fetchall()
        digest=hashlib.sha256(json.dumps([generation,*[tuple(r) for r in values]]).encode()).hexdigest()
        return {'available':True,'version':digest,'scope':'transactional chat revision; not phone-history completeness'}
    @staticmethod
    def _fields(c):
        cols={r[1] for r in c.execute('PRAGMA table_info(messages)')}
        return ','.join('m."'+f+'"' if f in cols else 'NULL AS "'+f+'"' for f in FIELDS)
    def _query(self,c):
        base='SELECT '+self._fields(c)+',c.name AS chat_name'
        if 'message_attention' in self.tables(c):
            return base+",COALESCE(a.read_state,'unknown') AS read_state,a.source AS read_evidence FROM messages m LEFT JOIN chats c ON c.jid=m.chat_jid LEFT JOIN message_attention a ON a.chat_jid=m.chat_jid AND a.message_id=m.id"
        return base+",'unknown' AS read_state FROM messages m LEFT JOIN chats c ON c.jid=m.chat_jid"
    @staticmethod
    def _message(row):
        out={k:v for k,v in dict(row).items() if v is not None}
        out['is_from_me']=bool(out.get('is_from_me'));out['is_group']=out.get('chat_jid','').endswith('@g.us')
        out['read_state']=out.get('read_state','unknown')
        return out
    def messages(self,after=None,before=None,chat_jid=None,query=None,limit=20,page=0,include_context=False,context_before=1,context_after=1,sender_phone_number=None,media_types=None,filename=None):
        bounds(limit);bounds(page,10000,0);bounds(context_before,100,0);bounds(context_after,100,0)
        jid=self.canonical(chat_jid) if chat_jid else None
        for value in (after,before):
            if value:datetime.fromisoformat(value.replace('Z','+00:00'))
        try:
            # Measured selection: the revision-scoped legacy snapshot is faster
            # for individual conversations; direct indexed SQL wins globally.
            if jid and not media_types:raise read_fast.Unsupported()
            rows=read_fast.messages(self.path,FIELDS,chat_jid=jid,after=after,before=before,query=query,limit=limit,page=page,sender_phone_number=sender_phone_number,media_types=media_types,filename=filename)
            result=[self._message(r) for r in rows]
        except (read_fast.Unsupported,sqlite3.Error):
            result=self._legacy_messages(after,before,jid,query,limit,page,sender_phone_number,media_types,filename)
        if not include_context:return result
        result_with_context=[];seen=set()
        for row in result:
            context=self.message_context(row['id'],context_before,context_after,jid=row['chat_jid'])
            for item in [*context['before'],context['message'],*context['after']]:
                key=(item['chat_jid'],item['id'])
                if key not in seen:result_with_context.append(item);seen.add(key)
        return result_with_context
    def _legacy_messages(self,after,before,jid,query,limit,page,sender_phone_number,media_types=None,filename=None):
        with self.connection(jid) as c:
            clauses=[];params=[]
            if jid:clauses.append('m.chat_jid=?');params.append(jid)
            for value,op in ((after,'>'),(before,'<')):
                if value:
                    datetime.fromisoformat(value.replace('Z','+00:00'));clauses.append('julianday(m.timestamp)'+op+'julianday(?)');params.append(value)
            cols={r[1] for r in c.execute('PRAGMA table_info(messages)')}
            if media_types:clauses.append('m.media_type IN ('+','.join('?' for _ in media_types)+')');params.extend(media_types)
            if filename:
                if 'filename' not in cols:return []
                clauses.append("instr(lower(COALESCE(m.filename,'')),lower(?))>0");params.append(filename)
            if query:
                if media_types:
                    expr="COALESCE(m.content,'')"+(" || ' ' || COALESCE(m.filename,'')" if 'filename' in cols else '')
                    clauses.append('instr(lower('+expr+'),lower(?))>0');params.append(query)
                else:clauses.append('LOWER(m.content) LIKE LOWER(?)');params.append('%'+query+'%')
            if sender_phone_number:clauses.append('m.sender=?');params.append(sender_phone_number)
            sql=self._query(c)
            if clauses:sql+=' WHERE '+' AND '.join(clauses)
            rows=c.execute(sql+' ORDER BY julianday(m.timestamp) DESC,m.rowid DESC LIMIT ? OFFSET ?',[*params,limit,page*limit]).fetchall()
            return [self._message(r) for r in rows]
    def message_context(self,message_id,before=5,after=5,jid=None):
        bounds(before,100,0);bounds(after,100,0)
        jid=self.canonical(jid) if jid else None
        with self.connection(jid) as c:
            rows=c.execute('SELECT rowid,chat_jid,timestamp FROM messages WHERE id=?'+(' AND chat_jid=?' if jid else ''),[message_id,*([jid] if jid else [])]).fetchall()
            if len(rows)!=1:raise ValueError('Message unavailable or ambiguous; use exact conversation')
            target=rows[0];chat=target['chat_jid'];sql=self._query(c)
            anchor=self._message(c.execute(sql+' WHERE m.rowid=?',(target['rowid'],)).fetchone())
            older=c.execute(sql+' WHERE m.chat_jid=? AND (julianday(m.timestamp),m.rowid)<(julianday(?),?) ORDER BY julianday(m.timestamp) DESC,m.rowid DESC LIMIT ?',(chat,target['timestamp'],target['rowid'],before)).fetchall()
            newer=c.execute(sql+' WHERE m.chat_jid=? AND (julianday(m.timestamp),m.rowid)>(julianday(?),?) ORDER BY julianday(m.timestamp),m.rowid LIMIT ?',(chat,target['timestamp'],target['rowid'],after)).fetchall()
            return {'message':anchor,'before':[self._message(r) for r in reversed(older)],'after':[self._message(r) for r in newer]}
    def chats(self,query=None,limit=20,page=0,include_last_message=True,sort_by='last_active',jid=None):
        bounds(limit);bounds(page,10000,0)
        if sort_by not in ('last_active','name'):raise ValueError('Invalid sort order')
        jid=self.canonical(jid) if jid else None
        try:
            rows=read_fast.chats(self.path,query=query,limit=limit,page=page,sort_by=sort_by,jid=jid)
        except (read_fast.Unsupported,sqlite3.Error):
            rows=self._legacy_chats(query,limit,page,sort_by,jid)
        result=[]
        for r in rows:
            d=dict(r);d['is_group']=d['jid'].endswith('@g.us');d['chat_type']='group' if d['is_group'] else 'individual'
            if d['last_is_from_me'] is not None:d['last_is_from_me']=bool(d['last_is_from_me'])
            if not include_last_message:
                for k in ('last_message','last_message_id','last_sender','last_is_from_me','last_media_type'):d[k]=None
            result.append(d)
        return result
    def _legacy_chats(self,query,limit,page,sort_by,jid):
        with self.connection(jid) as c:
            sql='''SELECT c.jid,c.name,COALESCE(m.timestamp,c.last_message_time) AS last_message_time,
                m.content AS last_message,m.id AS last_message_id,m.sender AS last_sender,m.is_from_me AS last_is_from_me,m.media_type AS last_media_type
                FROM chats c LEFT JOIN messages m ON m.rowid=(SELECT rowid FROM messages WHERE chat_jid=c.jid ORDER BY julianday(timestamp) DESC,rowid DESC LIMIT 1)'''
            clauses=[];params=[]
            if jid:clauses.append('c.jid=?');params.append(jid)
            if query:clauses.append('(LOWER(c.name) LIKE LOWER(?) OR c.jid LIKE ?)');params.extend(['%'+query+'%']*2)
            if clauses:sql+=' WHERE '+' AND '.join(clauses)
            order='c.name,c.jid' if sort_by=='name' else 'julianday(COALESCE(m.timestamp,c.last_message_time)) DESC,c.jid'
            return c.execute(sql+' ORDER BY '+order+' LIMIT ? OFFSET ?',[*params,limit,page*limit]).fetchall()
    def chat(self,chat_jid,include_last_message=True):
        return next(iter(self.chats(jid=chat_jid,limit=1,include_last_message=include_last_message)),None)
    def last_interaction(self,jid):return next(iter(self.messages(chat_jid=jid,limit=1)),None)
    def direct_chat(self,phone_number=None,sender_phone_number=None):
        number=phone_number or sender_phone_number or ''
        if not re.fullmatch(r'[0-9]+',number):raise ValueError('Exact phone number required')
        # Do not pick an arbitrary contact from partial-number matches.
        exact=self.chat(number+'@s.whatsapp.net')
        if exact:return exact
        with self.connection() as c:
            matches=[dict(r) for r in c.execute("SELECT jid,name FROM chats WHERE jid LIKE ? AND jid LIKE '%@s.whatsapp.net'",('%'+number+'%',))]
        if len(matches)>1:return {'ambiguous':True,'matches':matches}
        return self.chat(matches[0]['jid']) if matches else None
    def contact_chats(self,jid,limit=20,page=0):
        jid=self.canonical(jid);bounds(limit);bounds(page,10000,0)
        with self.connection() as c:
            rows=c.execute('SELECT DISTINCT chat_jid FROM messages WHERE chat_jid=? OR sender=? OR sender=?',(jid,jid,jid.split('@')[0])).fetchall()
        allowed={r[0] for r in rows}
        # Preserve global time ordering and paginate after selecting contact chats.
        all_chats=[];offset=0
        while True:
            batch=self.chats(limit=100,page=offset);all_chats.extend(r for r in batch if r['jid'] in allowed)
            if len(batch)<100:break
            offset+=1
        return all_chats[page*limit:(page+1)*limit]
