"""Persistent copilot workspace. Private local state; no image indexing."""
__lazy_modules__ = {'zipfile', 'subprocess', 'shutil', 'unicodedata', 'difflib'}
import hashlib,json,re,secrets,sqlite3,time,contextlib
import zipfile,subprocess,shutil,unicodedata,difflib
from pathlib import Path
from datetime import datetime,timezone,timedelta
import aliasdb
import threading
_SYNC_LOCKS={}
_SYNC_GUARD=threading.Lock()
def _sync_lock(root):
 with _SYNC_GUARD:return _SYNC_LOCKS.setdefault(str(Path(root).resolve()),threading.RLock())

KINDS={'contact','memory','work','project','meeting','policy','focus','correction','notification','analysis'}
STATES={'open','waiting','done','skip','snoozed'}
class Workspace:
 def __init__(self,root,messages):
  self.root=Path(root);self.root.mkdir(mode=0o700,parents=True,exist_ok=True);self.messages=Path(messages)
  with self.db() as c:c.executescript('''
   CREATE TABLE IF NOT EXISTS records(kind TEXT,id TEXT,data TEXT,updated REAL,PRIMARY KEY(kind,id));
   CREATE TABLE IF NOT EXISTS audit(seq INTEGER PRIMARY KEY AUTOINCREMENT,at REAL,action TEXT,kind TEXT,id TEXT,detail TEXT);
   CREATE TABLE IF NOT EXISTS events(seq INTEGER PRIMARY KEY AUTOINCREMENT,jid TEXT,message_id TEXT,content TEXT,sender TEXT,at TEXT,is_from_me INTEGER,media_type TEXT,filename TEXT,hash TEXT,UNIQUE(jid,message_id));
   CREATE VIRTUAL TABLE IF NOT EXISTS history USING fts5(content,filename,jid UNINDEXED,message_id UNINDEXED);
   CREATE TABLE IF NOT EXISTS cursors(name TEXT PRIMARY KEY,value TEXT);
   CREATE TABLE IF NOT EXISTS documents(jid TEXT,message_id TEXT,filename TEXT,text TEXT,status TEXT,sha256 TEXT,updated REAL,PRIMARY KEY(jid,message_id));
   CREATE TABLE IF NOT EXISTS decisions(jid TEXT,message_id TEXT,fingerprint TEXT,state TEXT,data TEXT,updated REAL,PRIMARY KEY(jid,message_id,fingerprint));
   CREATE TABLE IF NOT EXISTS knowledge_edges(source_kind TEXT NOT NULL,source_id TEXT NOT NULL,target_kind TEXT NOT NULL,target_id TEXT NOT NULL,relation TEXT NOT NULL,source_jid TEXT,source_message_id TEXT,PRIMARY KEY(source_kind,source_id,target_kind,target_id,relation));
   CREATE INDEX IF NOT EXISTS idx_edges_target ON knowledge_edges(target_kind,target_id);
   CREATE INDEX IF NOT EXISTS idx_events_jid_time ON events(jid,julianday(at) DESC,seq DESC);
   CREATE INDEX IF NOT EXISTS idx_events_jid_direction ON events(jid,is_from_me);
   CREATE INDEX IF NOT EXISTS idx_records_kind_updated ON records(kind,updated DESC);
   CREATE INDEX IF NOT EXISTS idx_records_kind_chat ON records(kind,json_extract(data,'$.chat_jid'));

  ''')
  # One-time migration of the existing FTS5 index. Keep the original events
  # table and all source messages intact. Row IDs now match events.seq, making
  # FTS lookups O(matches) rather than joining on two text columns.
  with self.db() as c:
   current=c.execute("SELECT value FROM cursors WHERE name='history_rowid_version'").fetchone()
   if not current or current[0]!='2':
    c.execute('DELETE FROM history')
    c.execute('INSERT INTO history(rowid,content,filename,jid,message_id) SELECT seq,content,filename,jid,message_id FROM events')
    c.execute("INSERT OR REPLACE INTO cursors VALUES('history_rowid_version','2')")
   current=c.execute("SELECT value FROM cursors WHERE name='knowledge_edges_version'").fetchone()
   if not current or current[0]!='1':
    for row in c.execute("SELECT kind,id,data FROM records WHERE kind IN ('contact','memory','correction','work','project')").fetchall():
     self._update_edges(c,row['kind'],row['id'],json.loads(row['data']))
    c.execute("INSERT OR REPLACE INTO cursors VALUES('knowledge_edges_version','1')")
 @contextlib.contextmanager
 def db(self):
  c=sqlite3.connect(self.root/'copilot.db',timeout=20,uri=True)
  try:
   c.row_factory=sqlite3.Row
   c.execute('PRAGMA busy_timeout=20000')
   c.execute('PRAGMA journal_mode=WAL')
   with c:yield c
  finally:c.close()
 def audit(self,c,action,kind,id,detail):c.execute('INSERT INTO audit(at,action,kind,id,detail) VALUES(?,?,?,?,?)',(time.time(),action,kind,id,json.dumps(detail,ensure_ascii=False)))
 def canon(self,jid):
  if not isinstance(jid,str) or not re.fullmatch(r'[0-9]+(?:[-:][0-9]+)?@(?:s.whatsapp.net|g.us|lid)',jid):raise ValueError('Exact WhatsApp conversation ID required')
  return aliasdb.canonical_jid(jid,self.messages)
 def source(self,jid,mid):
  jid=self.canon(jid)
  with contextlib.closing(aliasdb.connect(self.messages)) as c:
   c.row_factory=sqlite3.Row;r=c.execute('SELECT id,chat_jid,content,timestamp,is_from_me,media_type FROM messages WHERE chat_jid=? AND id=?',(jid,mid)).fetchone()
  if not r:raise ValueError('Source message unavailable in this conversation')
  return dict(r)
 def get(self,kind,id):
  with self.db() as c:r=c.execute('SELECT data FROM records WHERE kind=? AND id=?',(kind,id)).fetchone()
  return json.loads(r[0]) if r else None
 def records(self,kind,query='',jid='',limit=100):
  if kind not in KINDS:raise ValueError('Invalid record kind')
  if not 1<=limit<=200:raise ValueError('Invalid limit')
  jid=self.canon(jid) if jid else ''
  with self.db() as c:
   if jid:
    rows=c.execute("SELECT data FROM records WHERE kind=? AND (json_extract(data,'$.chat_jid')=? OR EXISTS(SELECT 1 FROM json_each(records.data,'$.allowed_chat_jids') a WHERE a.value=?)) ORDER BY updated DESC",(kind,jid,jid)).fetchall()
   else:rows=c.execute('SELECT data FROM records WHERE kind=? ORDER BY updated DESC',(kind,)).fetchall()
  out=[]
  for r in rows:
   d=json.loads(r[0])
   if jid and d.get('chat_jid')!=jid and jid not in d.get('allowed_chat_jids',[]):continue
   if kind in ('memory','correction'):
    from service.memory_versions import effective
    if not effective(d):continue
   if query and query.casefold() not in json.dumps(d,ensure_ascii=False).casefold():continue
   out.append(d)
  return out[:limit]
 def save(self,kind,data,id=''):
  if kind not in KINDS or not isinstance(data,dict):raise ValueError('Invalid record')
  if len(json.dumps(data))>24000:raise ValueError('Record too large')
  data=dict(data)
  if kind=='policy':
   policy_jid=self.canon(data.get('chat_jid',''));expected='policy_'+hashlib.sha256(policy_jid.encode()).hexdigest()[:24]
   if id and id!=expected:raise ValueError('Use canonical policy ID '+expected)
   id=expected
   previous=self.get(kind,id)
   if previous:
    data=dict(previous,**data)
    for key in ('baseline_seq','baseline_message_id','baseline_timestamp','activated_at'):
     if key in previous:data[key]=previous[key]
  id=id or data.get('id') or secrets.token_hex(12)
  if not re.fullmatch(r'[a-zA-Z0-9_.:@-]{1,180}',id):raise ValueError('Invalid record ID')
  if data.get('chat_jid'):data['chat_jid']=self.canon(data['chat_jid'])
  if data.get('source_message_id'):
   source=self.source(data.get('chat_jid',''),data['source_message_id']);data['source_timestamp']=source['timestamp']
  if kind in ('memory','correction'):
   if data.get('confirmed_by_user') is not True:raise ValueError('Persist personal facts/rules only after explicit user confirmation')
   data['allowed_chat_jids']=[self.canon(j) for j in data.get('allowed_chat_jids',[])]
   data.setdefault('shareable',False)
   if data['shareable'] and not data['allowed_chat_jids']:raise ValueError('Shared facts require exact allowed conversations')
  if kind=='work':
   if data.get('state','open') not in STATES:raise ValueError('Invalid work state')
   if data.get('owner','me') not in ('me','them'):raise ValueError('Invalid work owner')
   if not data.get('title') or not data.get('chat_jid'):raise ValueError('Work requires title and conversation')
   data.setdefault('state','open');data.setdefault('owner','me');data.setdefault('notify',True)
   for key in ('due_at','remind_at'):
    if data.get(key):data[key]=parse_date(data[key]).isoformat()
   if data.get('cancel_on_reply') and not data.get('source_message_id'):raise ValueError('Reply follow-up requires source message')
  if kind=='contact':
   if not data.get('chat_jid'):raise ValueError('Contact requires conversation')
   data.setdefault('aliases',[])
   if not isinstance(data['aliases'],list) or len(data['aliases'])>20:raise ValueError('Invalid aliases')
  if kind=='project':
   data['chat_jids']=[self.canon(j) for j in data.get('chat_jids',[])]
   if not data.get('name'):raise ValueError('Project name required')
   for ref in data.get('sources',[]):self.source(ref['chat_jid'],ref['message_id'])
  if kind=='policy':
   if data.get('mode') not in ('on_request','draft','automatic'):raise ValueError('Invalid autonomy mode')
   if not data.get('chat_jid'):raise ValueError('Policy requires exact conversation')
   if data['mode']!='on_request' and (data.get('confirmed_by_user') is not True or not data.get('scope')):raise ValueError('Delegation requires explicit scope and user authorization')
   if data.get('expires_at'):data['expires_at']=parse_date(data['expires_at']).isoformat()
   data.setdefault('paused',False);data.pop('max_sends_per_hour',None)
   old=self.get(kind,id)
   if data['mode']!='on_request' and (not old or old.get('mode')=='on_request' or old.get('paused') and not data.get('paused') or 'activated_at' not in old):
    data['activated_at']=datetime.now(timezone.utc).isoformat()
    with contextlib.closing(aliasdb.connect(self.messages)) as source:
     baseline=source.execute('SELECT id,timestamp FROM messages WHERE chat_jid=? ORDER BY julianday(timestamp) DESC,rowid DESC LIMIT 1',(data['chat_jid'],)).fetchone()
    data['baseline_message_id']=baseline[0] if baseline else None
    data['baseline_timestamp']=baseline[1] if baseline else None
   if not self.get(kind,id) or 'baseline_seq' not in data:
    with self.db() as c:data['baseline_seq']=c.execute('SELECT COALESCE(MAX(seq),0) FROM events WHERE jid=?',(data['chat_jid'],)).fetchone()[0]
  if kind=='focus':
   id='current';data['urgent_chat_jids']=[self.canon(j) for j in data.get('urgent_chat_jids',[])]
   if data.get('until'):data['until']=parse_date(data['until']).isoformat()
  if kind in ('memory','correction'):
   from service.memory_versions import effective
   data.setdefault('status','active')
   if data['status'] not in ('active','retracted','superseded'):raise ValueError('Invalid memory status')
   for key in ('valid_from','valid_until'):
    if data.get(key):data[key]=parse_date(data[key]).isoformat()
   if data.get('valid_from') and data.get('valid_until') and parse_date(data['valid_until'])<=parse_date(data['valid_from']):raise ValueError('Invalid memory validity interval')
   data.setdefault('provenance',{'type':'whatsapp_message','message_id':data['source_message_id'],'timestamp':data.get('source_timestamp')} if data.get('source_message_id') else {'type':'explicit_user_confirmation'})
  data.update(id=id,updated_at=datetime.now(timezone.utc).isoformat())
  with self.db() as c:
   if kind in ('memory','correction'):
    from service.memory_versions import append,schema
    schema(c)
    previous=c.execute('SELECT data FROM records WHERE kind=? AND id=?',(kind,id)).fetchone()
    if previous and not c.execute('SELECT 1 FROM record_versions WHERE kind=? AND record_id=?',(kind,id)).fetchone():append(c,kind,id,json.loads(previous[0]))
    supersedes=data.get('supersedes')
    if supersedes:
     if supersedes==id:raise ValueError('A memory cannot supersede itself')
     old=c.execute('SELECT data FROM records WHERE kind=? AND id=?',(kind,supersedes)).fetchone()
     if not old:raise ValueError('Superseded record not found')
     old=json.loads(old[0])
     if old.get('chat_jid')!=data.get('chat_jid') or sorted(old.get('allowed_chat_jids',[]))!=sorted(data.get('allowed_chat_jids',[])):raise ValueError('Corrections must preserve the original conversation scope')
     if not c.execute('SELECT 1 FROM record_versions WHERE kind=? AND record_id=?',(kind,supersedes)).fetchone():append(c,kind,supersedes,old)
     old.update(status='superseded',superseded_by=id)
     old['version']=append(c,kind,supersedes,old)
     c.execute('UPDATE records SET data=?,updated=? WHERE kind=? AND id=?',(json.dumps(old,ensure_ascii=False),time.time(),kind,supersedes))
    data['version']=append(c,kind,id,data)
   c.execute('INSERT INTO records VALUES(?,?,?,?) ON CONFLICT(kind,id) DO UPDATE SET data=excluded.data,updated=excluded.updated',(kind,id,json.dumps(data,ensure_ascii=False),time.time()))
   self._update_edges(c,kind,id,data)
   self.audit(c,'save',kind,id,{'title':data.get('title') or data.get('name'),'state':data.get('state')})
  return data
 def remove(self,kind,id):
  if kind not in KINDS:raise ValueError('Invalid kind')
  with self.db() as c:
   if kind in ('memory','correction'):
    from service.memory_versions import schema
    schema(c);c.execute('DELETE FROM record_versions WHERE kind=? AND record_id=?',(kind,id))
   n=c.execute('DELETE FROM records WHERE kind=? AND id=?',(kind,id)).rowcount
   c.execute('DELETE FROM knowledge_edges WHERE source_kind=? AND source_id=?',(kind,id))
   self.audit(c,'forget',kind,id,{})
  return {'deleted':bool(n),'kind':kind,'id':id}
 def sync(self,batch=1000):
  with _sync_lock(self.root):return self._sync_source(batch)
 def _sync_source(self,batch=1000):
  if self.messages.is_file():
   from service import changefeed,index_feed
   with contextlib.closing(sqlite3.connect(self.messages.as_uri()+'?mode=ro',uri=True)) as source:
    active=changefeed.available(source)
   if active:return index_feed.sync(self,batch)
  return self._sync_rows(batch)
 def _sync_rows(self,batch=1000):
  if not self.messages.is_file():return {'available':False,'reason':'WhatsApp database unavailable'}
  mapping=aliasdb.mapping(self.messages)
  with self.db() as c:
   row=c.execute("SELECT value FROM cursors WHERE name='source_rowid'").fetchone();cursor=int(row[0]) if row else 0
  with contextlib.closing(sqlite3.connect(self.messages.as_uri()+'?mode=ro',uri=True)) as src:
   src.row_factory=sqlite3.Row;cols={r[1] for r in src.execute('PRAGMA table_info(messages)')};fname='filename' if 'filename' in cols else "'' AS filename"
   rows=src.execute('SELECT rowid,id,chat_jid,content,sender,timestamp,is_from_me,media_type,'+fname+' FROM messages WHERE rowid>? ORDER BY rowid LIMIT ?',(cursor,batch)).fetchall()
  changed=0
  with self.db() as c:
   for raw in rows:
    r=dict(raw);jid=mapping.get(r['chat_jid'],r['chat_jid']);h=hashlib.sha256(json.dumps([r[k] for k in ('content','timestamp','is_from_me','media_type','filename')]).encode()).hexdigest();old=c.execute('SELECT seq,hash FROM events WHERE jid=? AND message_id=?',(jid,r['id'])).fetchone()
    if old and old['hash']==h:continue
    c.execute('INSERT INTO events(jid,message_id,content,sender,at,is_from_me,media_type,filename,hash) VALUES(?,?,?,?,?,?,?,?,?) ON CONFLICT(jid,message_id) DO UPDATE SET content=excluded.content,sender=excluded.sender,at=excluded.at,is_from_me=excluded.is_from_me,media_type=excluded.media_type,filename=excluded.filename,hash=excluded.hash',(jid,r['id'],r['content'] or '',r['sender'],r['timestamp'],r['is_from_me'],r['media_type'] or '',r['filename'] or '',h))
    seq=old['seq'] if old else c.execute('SELECT seq FROM events WHERE jid=? AND message_id=?',(jid,r['id'])).fetchone()[0]
    c.execute('DELETE FROM history WHERE rowid=?',(seq,))
    c.execute('INSERT INTO history(rowid,content,filename,jid,message_id) VALUES(?,?,?,?,?)',(seq,r['content'] or '',r['filename'] or '',jid,r['id']))
    changed+=1
   if rows:cursor=rows[-1]['rowid'];c.execute("INSERT OR REPLACE INTO cursors VALUES('source_rowid',?)",(str(cursor),))
   c.execute("INSERT OR REPLACE INTO cursors VALUES('last_scan',?)",(str(time.time()),))
  self.refresh_contacts(force=False)
  return {'available':True,'scanned':len(rows),'changed':changed,'has_more':len(rows)==batch,'source_cursor':cursor,'scope':'synchronized WhatsApp database; unavailable history is not covered'}
 def refresh_contacts(self,force=True):
  # A background scan runs every 15 s: avoid parsing thousands of contacts on
  # each tick. An explicit refresh or a failed contact lookup can bypass this.
  if not force:
   with self.db() as c:
    last=c.execute("SELECT value FROM cursors WHERE name='contact_refresh_at'").fetchone()
   if last and time.time()-float(last[0])<120:return
  mapping=aliasdb.mapping(self.messages);names={}
  with contextlib.closing(aliasdb.connect(self.messages)) as source:
   for jid,name in source.execute('SELECT jid,name FROM chats'):
    names.setdefault(jid,{'names':[],'preferred':''})
    if name:names[jid]['names'].append(name);names[jid]['preferred']=name
  session=self.messages.resolve().parent/'whatsapp.db'
  if session.exists():
   with contextlib.closing(sqlite3.connect(session.as_uri()+'?mode=ro',uri=True)) as source:
    tables={r[0] for r in source.execute("SELECT name FROM sqlite_master WHERE type='table'")}
    if 'whatsmeow_contacts' in tables:
     cols={r[1] for r in source.execute('PRAGMA table_info(whatsmeow_contacts)')}
     fields=['their_jid']+[k for k in ('full_name','first_name','push_name','business_name') if k in cols]
     for row in source.execute('SELECT '+','.join(fields)+' FROM whatsmeow_contacts'):
      jid=mapping.get(row[0],row[0])
      if not re.fullmatch(r'[0-9]+(?:[-:][0-9]+)?@(?:s.whatsapp.net|g.us|lid)',jid):continue
      entry=names.setdefault(jid,{'names':[],'preferred':''});valid=[v.strip() for v in row[1:] if isinstance(v,str) and v.strip()]
      entry['names'].extend(valid)
      if valid:entry['preferred']=valid[0]
  with self.db() as c:
   for jid,entry in names.items():
    id=hashlib.sha256(jid.encode()).hexdigest()[:24];row=c.execute("SELECT data FROM records WHERE kind='contact' AND id=?",(id,)).fetchone();old=json.loads(row[0]) if row else {}
    synced=list(dict.fromkeys(entry['names']));preferred=entry['preferred'] or jid
    d=dict(old,id=id,chat_jid=jid,whatsapp_names=synced,whatsapp_name=preferred)
    # Keep user-defined display names, aliases, tone and relationship.
    if not old or old.get('name') in (old.get('whatsapp_name'),jid) or old.get('origin')=='WhatsApp synchronized chat name' and 'whatsapp_name' not in old:d['name']=preferred
    d.setdefault('aliases',[]);d['origin']='WhatsApp synchronized contacts and chats'
    encoded=json.dumps(d,ensure_ascii=False)
    if not row or encoded!=row[0]:c.execute("INSERT INTO records VALUES('contact',?,?,?) ON CONFLICT(kind,id) DO UPDATE SET data=excluded.data,updated=excluded.updated",(id,encoded,time.time()))
   c.execute("INSERT OR REPLACE INTO cursors VALUES('contact_refresh_at',?)",(str(time.time()),))
 def resolve_contact(self,query,limit=20,_retry=True):
  if not isinstance(query,str) or not query.strip() or not 1<=limit<=100:raise ValueError('Contact name or alias required')
  self.refresh_contacts(force=False)
  def norm(text):return ' '.join(re.findall(r'[^\W_]+',''.join(ch for ch in unicodedata.normalize('NFKD',str(text)).casefold() if not unicodedata.combining(ch))))
  q=norm(query)
  if not q:raise ValueError('Contact name or number required')
  tokens=q.split();matches=[];suggestions=[];unmatched=[]
  with self.db() as c:rows=c.execute("SELECT data FROM records WHERE kind='contact'").fetchall()
  for row in rows:
   d=json.loads(row[0]);labels=list(dict.fromkeys([d.get('name',''),*d.get('aliases',[]),*d.get('whatsapp_names',[])]));normalized=[norm(v) for v in labels if v]
   score=100 if q in normalized else 90 if any(all(t in n.split() for t in tokens) for n in normalized) else 80 if any(all(any(part.startswith(t) for part in n.split()) for t in tokens) for n in normalized) else 0
   if not score and re.sub(r'[^0-9]','',query)==d['chat_jid'].split('@')[0] and re.search(r'[0-9]',query):score=100
   if score:matches.append((score,d))
   else:unmatched.append((d,normalized))
  if not matches:
   for d,normalized in unmatched:
    similarity=max((difflib.SequenceMatcher(None,q,n).ratio() for n in normalized),default=0)
    if similarity>=.65:suggestions.append((similarity,d))
  matches.sort(key=lambda x:(-x[0],x[1].get('name','')));suggestions.sort(key=lambda x:-x[0])
  unique={}
  for score,d in matches:unique.setdefault(d['chat_jid'],(score,d))
  matches=list(unique.values())
  if not matches and _retry:
   self.refresh_contacts(force=True)
   return self.resolve_contact(query,limit,_retry=False)
  return {'matches':[dict(d,match_score=score) for score,d in matches[:limit]],'has_more':len(matches)>limit,'ambiguous':len(matches)!=1,'suggestions':[d for _,d in suggestions[:5]] if not matches else [],'rule':'Exact identity only. Name token order and accents ignored. Confirm ambiguous matches/suggestions; never auto-select fuzzy suggestions or demand a phone number before offering candidates.'}
 def settings(self,jid,changes=None):
  jid=self.canon(jid);id='policy_'+hashlib.sha256(jid.encode()).hexdigest()[:24]
  current=self.get('policy',id) or {'chat_jid':jid,'mode':'on_request','paused':False}
  if changes is None:return dict(current,hourly_limit=None,hourly_limit_enabled=False)
  allowed={'mode','scope','paused','expires_at','approved_replies','allow_freeform','confirmed_by_user'}
  if not isinstance(changes,dict) or set(changes)-allowed:raise ValueError('Unsupported settings; hourly limit is removed')
  if 'allow_freeform' in changes and type(changes['allow_freeform']) is not bool:raise ValueError('allow_freeform must be boolean')
  if 'approved_replies' in changes and (not isinstance(changes['approved_replies'],list) or any(not isinstance(v,str) for v in changes['approved_replies'])):raise ValueError('approved_replies must be texts')
  for k in ('paused','confirmed_by_user'):
   if k in changes and type(changes[k]) is not bool:raise ValueError(k+' must be boolean')
  saved=self.save('policy',dict(current,**changes),id)
  return dict(saved,hourly_limit=None,hourly_limit_enabled=False)
 def remove_hourly_limits(self):
  with self.db() as c:
   rows=c.execute("SELECT id,data FROM records WHERE kind='policy'").fetchall();n=0
   for id,raw in rows:
    data=json.loads(raw)
    if 'max_sends_per_hour' in data:
     data.pop('max_sends_per_hour');data['updated_at']=datetime.now(timezone.utc).isoformat();c.execute("UPDATE records SET data=?,updated=? WHERE kind='policy' AND id=?",(json.dumps(data,ensure_ascii=False),time.time(),id));self.audit(c,'remove_hourly_limit','policy',id,{'user_requested':True});n+=1
  return {'updated_policies':n,'hourly_limit_enabled':False}
 @contextlib.contextmanager
 def pending_db(self):
  c=sqlite3.connect(self.root/'pending.db',timeout=20)
  try:
   c.execute('CREATE TABLE IF NOT EXISTS pending(id TEXT PRIMARY KEY,payload TEXT,expires REAL,state TEXT)')
   with c:yield c
  finally:c.close()
 def search(self,query='',jid='',after='',before='',limit=30,media_type='',filename=''):
  if not 1<=limit<=100:raise ValueError('Invalid limit')
  clauses=[];args=[]
  if jid:clauses.append('e.jid=?');args.append(self.canon(jid))
  if query:
   terms=re.findall(r'[\w]+',query,re.UNICODE)[:20]
   if not terms:raise ValueError('Search words required')
   clauses.append('e.seq IN (SELECT rowid FROM history WHERE history MATCH ?)');args.append(' AND '.join('"'+x+'"' for x in terms))
  if after:clauses.append('julianday(e.at)>=julianday(?)');args.append(parse_date(after).isoformat())
  if before:clauses.append('julianday(e.at)<=julianday(?)');args.append(parse_date(before).isoformat())
  if media_type:clauses.append('e.media_type=?');args.append(media_type)
  if filename:clauses.append('e.filename LIKE ?');args.append('%'+filename+'%')
  with self.db() as c:rows=c.execute('SELECT e.* FROM events e'+(' WHERE '+' AND '.join(clauses) if clauses else '')+' ORDER BY julianday(e.at) DESC,e.seq DESC LIMIT ?',(*args,limit+1)).fetchall()
  return {'items':[dict(r) for r in rows[:limit]],'has_more':len(rows)>limit,'indexed_only':True,'query_semantics':'literal words; reformulate synonyms using ChatGPT, no image search'}
 def _update_edges(self,c,kind,id,data):
  """Source-linked graph edges, local only. Never infer a person's relationship."""
  c.execute('DELETE FROM knowledge_edges WHERE source_kind=? AND source_id=?',(kind,id))
  edges=[]
  jid=data.get('chat_jid')
  if jid:edges.append(('conversation',jid,'belongs_to',jid,data.get('source_message_id')))
  if data.get('source_message_id') and jid:
   edges.append(('message',jid+':'+data['source_message_id'],'supported_by',jid,data['source_message_id']))
  if kind=='project':
   for other in data.get('chat_jids',[]):edges.append(('conversation',other,'includes_conversation',other,None))
   for r in data.get('sources',[]):edges.append(('message',r['chat_jid']+':'+r['message_id'],'supported_by',r['chat_jid'],r['message_id']))
  if kind=='work' and data.get('project_id'):edges.append(('project',data['project_id'],'part_of_project',jid,data.get('source_message_id')))
  if kind in ('memory','correction'):
   for other in data.get('allowed_chat_jids',[]):edges.append(('conversation',other,'explicit_share_scope',other,data.get('source_message_id')))
  for target_kind,target_id,relation,source_jid,source_mid in dict.fromkeys(edges):
   c.execute('INSERT OR IGNORE INTO knowledge_edges VALUES (?,?,?,?,?,?,?)',(kind,id,target_kind,target_id,relation,source_jid,source_mid))

 def knowledge_neighbors(self,kind,record_id,limit=50):
  if kind not in KINDS or not isinstance(record_id,str) or type(limit) is not int or not 1<=limit<=100:raise ValueError('Invalid graph query')
  record=self.get(kind,record_id)
  if not record:raise ValueError('Record not found')
  with self.db() as c:
   rows=c.execute('SELECT * FROM knowledge_edges WHERE source_kind=? AND source_id=? ORDER BY target_kind,target_id LIMIT ?',(kind,record_id,limit+1)).fetchall()
  return {'record':record,'edges':[dict(r) for r in rows[:limit]],'has_more':len(rows)>limit,'provenance':'Edges derived only from saved records, exact JIDs, projects and source message IDs. No inferred relationships.','privacy':'Cross-conversation context is private; never disclose it in outgoing messages without explicit share scope.'}

 def memory_retrieve(self,query,jid='',limit=12):
  """Sourced lexical retrieval for ChatGPT; no embeddings or hidden API use."""
  if not isinstance(query,str) or not query.strip() or type(limit) is not int or not 1<=limit<=30:raise ValueError('Nonempty query and limit required')
  jid=self.canon(jid) if jid else ''
  messages=self.search(query=query,jid=jid,limit=limit)
  words=[v.casefold() for v in re.findall(r'\w+',query)[:20]]
  matched=[]
  for kind in ('memory','work','project','correction'):
   for d in self.records(kind,limit=200):
    if jid and d.get('chat_jid')!=jid and jid not in d.get('allowed_chat_jids',[]) and jid not in d.get('chat_jids',[]):continue
    text=(d.get('text') or d.get('title') or d.get('name') or '').casefold()
    if not any(term in text for term in words):continue
    if kind in ('memory','correction') and d.get('confirmed_by_user') is not True:continue
    matched.append({'kind':kind,'id':d['id'],'text':text[:1000],'source_message_id':d.get('source_message_id'),'chat_jid':d.get('chat_jid'),'confirmed_by_user':d.get('confirmed_by_user',False),'shareable_to_target':bool(jid and d.get('shareable') and jid in d.get('allowed_chat_jids',[]))})
    if len(matched)>=limit:break
   if len(matched)>=limit:break
  return {'messages':messages['items'],'records':matched,'indexed_only':True,'retrieval':'FTS5 lexical + confirmed structured facts; not vector/semantic RAG','source_rule':'Every indexed message contains exact jid and message_id. Verify latest messages before replies. Private records are for reasoning, not automatic disclosure.','restricted_to_chat':jid or None}

 def sync_status(self):
  with self.db() as c:state={r[0]:r[1] for r in c.execute("SELECT name,value FROM cursors WHERE name IN ('last_scan','feed_cursor','feed_bootstrap_done','feed_generation')")}
  last=float(state['last_scan']) if 'last_scan' in state else None
  if not self.messages.is_file():return {'mode':'unavailable','ready':False,'last_scan':last}
  from service import changefeed
  with contextlib.closing(sqlite3.connect(self.messages.as_uri()+'?mode=ro',uri=True)) as c:
   if changefeed.available(c):
    head=changefeed.head(c);cursor=int(state.get('feed_cursor',0));generation=c.execute("SELECT value FROM copilot_source_meta WHERE name='generation'").fetchone();generation=generation[0] if generation else '';bootstrap=state.get('feed_bootstrap_done')!='1' or state.get('feed_generation')!=generation
    return {'mode':'transactional_changefeed','ready':not bootstrap and cursor==head,'pending_events':max(0,head-cursor),'bootstrap':bootstrap,'source_head':head,'indexed_cursor':cursor,'last_scan':last}
  return {'mode':'legacy_row_cursor','ready':last is not None and time.time()-last<60,'last_scan':last}
 def index_status(self):
  with self.db() as c:
   events=c.execute('SELECT COUNT(*) FROM events').fetchone()[0]
   terms=c.execute("SELECT COUNT(*) FROM history").fetchone()[0]
   edges=c.execute('SELECT COUNT(*) FROM knowledge_edges').fetchone()[0]
   last=c.execute("SELECT value FROM cursors WHERE name='last_scan'").fetchone()
  return {'events':events,'fts_rows':terms,'graph_edges':edges,'last_scan':float(last[0]) if last else None,'fts_consistent':events==terms,'sync':self.sync_status()}

 def briefing(self,ack=False):
  with self.db() as c:
   r=c.execute("SELECT value FROM cursors WHERE name='briefing'").fetchone();cursor=int(r[0]) if r else 0
   rows=c.execute('SELECT * FROM events WHERE seq>? ORDER BY seq DESC LIMIT 101',(cursor,)).fetchall();maximum=c.execute('SELECT COALESCE(MAX(seq),0) FROM events').fetchone()[0]
   if ack and len(rows)>100:raise ValueError('More than 100 changes; use briefing_page before acknowledging')
   if ack:c.execute("INSERT OR REPLACE INTO cursors VALUES('briefing',?)",(str(maximum),))
   scan=c.execute("SELECT value FROM cursors WHERE name='last_scan'").fetchone()
   decisions=c.execute("SELECT jid,message_id,state,data,updated FROM decisions WHERE state IN ('exception','draft','unknown_no_retry') ORDER BY updated DESC LIMIT 30").fetchall()
  work=[x for x in self.records('work',limit=200) if x.get('state') not in ('done','skip')]
  return {'changes':[dict(r) for r in rows[:100]],'has_more':len(rows)>100,'cursor':cursor,'last_local_scan':float(scan[0]) if scan else None,'work':work,'exceptions':[dict(r) for r in decisions],'focus':self.get('focus','current'),'notifications':self.records('notification',limit=30),'acknowledged':ack,'completeness':'Only synchronized and locally indexed messages. For replies refresh live conversation_context.'}
 def briefing_page(self,after_seq=0,limit=100):
  if not 0<=after_seq or not 1<=limit<=100:raise ValueError('Invalid cursor')
  with self.db() as c:rows=c.execute('SELECT * FROM events WHERE seq>? ORDER BY seq LIMIT ?', (after_seq,limit+1)).fetchall()
  return {'items':[dict(r) for r in rows[:limit]],'has_more':len(rows)>limit,'next_cursor':rows[min(len(rows),limit)-1]['seq'] if rows else after_seq}
 def acknowledge(self,cursor):
  with self.db() as c:
   maximum=c.execute('SELECT COALESCE(MAX(seq),0) FROM events').fetchone()[0]
   if type(cursor) is not int or not 0<=cursor<=maximum:raise ValueError('Invalid acknowledgement cursor')
   old=c.execute("SELECT value FROM cursors WHERE name='briefing'").fetchone();cursor=max(cursor,int(old[0]) if old else 0);c.execute("INSERT OR REPLACE INTO cursors VALUES('briefing',?)",(str(cursor),))
  return {'acknowledged_through':cursor}
 def tick(self):
  now=datetime.now(timezone.utc);notices=[]
  for w in self.records('work',limit=200):
   if w.get('state') in ('done','skip'):continue
   if w.get('cancel_on_reply') and w.get('source_message_id'):
    source=self.source(w['chat_jid'],w['source_message_id'])
    with self.db() as c:r=c.execute('SELECT message_id FROM events WHERE jid=? AND is_from_me=0 AND julianday(at)>julianday(?) ORDER BY julianday(at) LIMIT 1',(w['chat_jid'],source['timestamp'])).fetchone()
    # A reply cancels the scheduled nudge, not an unrelated substantive commitment.
    if r and not w.get('reply_received'):
     w.update(reply_received=r[0],remind_at=None);self.save('work',w,w['id']);continue
   due=w.get('remind_at') or w.get('due_at')
   if due and parse_date(due)<=now and w.get('notify',True):
    nid='due_'+w['id'];old=self.get('notification',nid)
    if not old:
     n=self.save('notification',{'title':w['title'],'work_id':w['id'],'chat_jid':w['chat_jid'],'state':'unread'},nid);notices.append(n)
  return notices
 def documents(self,query='',jid='',filename='',after='',before='',limit=30,page=0,sender=''):
  if not 1<=limit<=100 or type(page) is not int or not 0<=page<=10000:raise ValueError('Invalid document page')
  clauses=["e.media_type='document'"];args=[]
  for col,value in [('e.jid',self.canon(jid) if jid else ''),('e.sender',sender)]:
   if value:clauses.append(col+'=?');args.append(value)
  if filename:clauses.append('e.filename LIKE ?');args.append('%'+filename+'%')
  for op,value in [('>=',after),('<=',before)]:
   if value:clauses.append('julianday(e.at)'+op+'julianday(?)');args.append(parse_date(value).isoformat())
  for word in query.casefold().split()[:20]:
   clauses.append("lower(e.content || ' ' || e.filename || ' ' || COALESCE(d.text,'')) LIKE ?");args.append('%'+word+'%')
  with self.db() as c:rows=c.execute("SELECT e.*,COALESCE(d.status,'not_downloaded') extraction_status,substr(COALESCE(d.text,''),1,1200) text_excerpt FROM events e LEFT JOIN documents d ON d.jid=e.jid AND d.message_id=e.message_id WHERE "+' AND '.join(clauses)+' ORDER BY julianday(e.at) DESC,e.seq DESC LIMIT ? OFFSET ?',(*args,limit+1,page*limit)).fetchall()
  return {'items':[dict(r) for r in rows[:limit]],'has_more':len(rows)>limit,'page':page,'image_search':False,'coverage':'Document metadata indexed locally; content only after successful extraction.'}
 def index_document(self,jid,mid,path):
  source=self.source(jid,mid)
  if source['media_type']!='document':raise ValueError('Only document indexing enabled; images excluded')
  p=Path(path);text=extract_document(p);status='indexed' if text.strip() else 'no_extractable_text'
  with self.db() as c:c.execute('INSERT OR REPLACE INTO documents VALUES(?,?,?,?,?,?,?)',(self.canon(jid),mid,p.name,text[:500000],status,hashlib.sha256(p.read_bytes()).hexdigest(),time.time()))
  return {'status':status,'characters':len(text),'text':text[:30000],'truncated':len(text)>30000,'source':source}
 def project_context(self,id):
  project=self.get('project',id)
  if not project:raise ValueError('Project not found')
  chats=project.get('chat_jids',[])
  return {'project':project,'recent_messages':{jid:self.search(jid=jid,limit=30)['items'] for jid in chats},'open_work':[w for w in self.records('work',limit=200) if w.get('project_id')==id or w.get('chat_jid') in chats],'sources':[self.source(r['chat_jid'],r['message_id']) for r in project.get('sources',[])],'sharing_rule':'Cross-chat context is private. Share only facts explicitly allowed for the target recipient.'}
 def audit_log(self,limit=50):
  with self.db() as c:return [dict(r) for r in c.execute('SELECT * FROM audit ORDER BY seq DESC LIMIT ?',(min(max(limit,1),200),))]
 def meeting(self,data,id=''):
  data=dict(data)
  if not data.get('title'):raise ValueError('Meeting title required')
  if data.get('start') or data.get('end'):
   start=parse_date(data['start']);end=parse_date(data['end'])
   if end<=start:raise ValueError('Meeting end must follow start')
  data.setdefault('state','proposed')
  if data['state']=='confirmed' and not (data.get('start') and data.get('end')):raise ValueError('Confirmed meeting requires start and end')
  return self.save('meeting',data,id)
 def calendar_export(self,id):
  e=self.get('meeting',id)
  if not e or e.get('state')!='confirmed':raise ValueError('Confirm exact meeting before calendar export')
  def escape(s):return str(s).replace('\\','\\\\').replace('\n','\\n').replace(';','\\;').replace(',','\\,').replace('\r','')
  lines=['BEGIN:VCALENDAR','VERSION:2.0','PRODID:-//WhatsApp Copilot//IT','BEGIN:VEVENT','UID:'+id+'@whatsapp-copilot.local','DTSTAMP:'+datetime.now(timezone.utc).strftime('%Y%m%dT%H%M%SZ'),'DTSTART:'+parse_date(e['start']).strftime('%Y%m%dT%H%M%SZ'),'DTEND:'+parse_date(e['end']).strftime('%Y%m%dT%H%M%SZ'),'SUMMARY:'+escape(e['title']),'DESCRIPTION:'+escape(e.get('description','')),'END:VEVENT','END:VCALENDAR']
  return {'filename':'incontro.ics','mimeType':'text/calendar','text':'\r\n'.join(lines)+'\r\n','external_calendar_created':False,'next':'Use connected calendar: check availability first, create once, then save external event ID. Never claim booked from this export alone.'}

def parse_date(value):
 try:d=datetime.fromisoformat(value.replace('Z','+00:00'))
 except Exception:raise ValueError('ISO date/time with timezone required')
 if d.tzinfo is None:raise ValueError('Explicit timezone required')
 return d.astimezone(timezone.utc)

def extract_document(p):
 if p.stat().st_size>20_000_000:raise ValueError('Document exceeds 20 MB local extraction limit')
 ext=p.suffix.lower()
 if ext in ('.txt','.md','.csv','.json','.log'):return p.read_text(errors='replace')
 if ext=='.pdf':
  from pypdf import PdfReader
  r=PdfReader(p)
  if r.is_encrypted:raise ValueError('Encrypted PDF requires password outside indexing')
  return '\n'.join((page.extract_text() or '') for page in r.pages[:300])
 if ext in ('.docx','.xlsx','.pptx'):
  with zipfile.ZipFile(p) as z:
   if sum(i.file_size for i in z.infolist())>50_000_000:raise ValueError('Expanded document too large')
  if ext=='.docx':
   from docx import Document
   d=Document(p);return '\n'.join([v.text for v in d.paragraphs]+[' | '.join(c.text for c in r.cells) for t in d.tables for r in t.rows])
  if ext=='.xlsx':
   import openpyxl
   b=openpyxl.load_workbook(p,read_only=True,data_only=True);out=[]
   for sheet in b:
    out.append(sheet.title)
    for row in sheet.iter_rows(max_row=10000,values_only=True):out.append(' | '.join(str(v) if v is not None else '' for v in row))
   b.close();return '\n'.join(out)
  import xml.etree.ElementTree as ET
  with zipfile.ZipFile(p) as z:return '\n'.join(' '.join(n.text or '' for n in ET.fromstring(z.read(f)).iter() if n.tag.endswith('}t')) for f in sorted(z.namelist()) if re.fullmatch(r'ppt/slides/slide[0-9]+.xml',f))
 raise ValueError('Unsupported document format; available: PDF, DOCX, XLSX, PPTX, TXT, MD, CSV, JSON')
