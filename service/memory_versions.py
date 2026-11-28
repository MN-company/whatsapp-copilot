"""Versioned, source-backed local knowledge. No inferred fact becomes confirmed."""
import json,time
from datetime import datetime,timezone

def schema(c):
 c.execute('CREATE TABLE IF NOT EXISTS record_versions(kind TEXT,record_id TEXT,version INTEGER,data TEXT,recorded_at REAL,PRIMARY KEY(kind,record_id,version))')
def append(c,kind,id,data):
 schema(c)
 n=c.execute('SELECT COALESCE(MAX(version),0)+1 FROM record_versions WHERE kind=? AND record_id=?',(kind,id)).fetchone()[0]
 c.execute('INSERT INTO record_versions VALUES(?,?,?,?,?)',(kind,id,n,json.dumps(dict(data,version=n),ensure_ascii=False),time.time()))
 return n

def effective(data,now=None):
 now=now or datetime.now(timezone.utc)
 if data.get('status','active')!='active':return False
 for key,op in [('valid_from','start'),('valid_until','end')]:
  if data.get(key):
   d=datetime.fromisoformat(data[key].replace('Z','+00:00'))
   if d.tzinfo is None:raise ValueError('Memory validity requires timezone')
   if op=='start' and d>now:return False
   if op=='end' and d<=now:return False
 return True

def history(w,kind,id):
 if kind not in ('memory','correction'):raise ValueError('History applies to memory and correction records')
 with w.db() as c:
  schema(c);rows=c.execute('SELECT version,data,recorded_at FROM record_versions WHERE kind=? AND record_id=? ORDER BY version DESC',(kind,id)).fetchall()
 return {'record_id':id,'kind':kind,'versions':[dict(version=r[0],data=json.loads(r[1]),recorded_at=r[2]) for r in rows],'current':w.get(kind,id)}
def conflicts(w,jid):
 groups={}
 for d in w.records('memory',jid=jid,limit=200):
  if d.get('memory_key'):groups.setdefault(d['memory_key'],[]).append(d)
 return [{'memory_key':key,'record_ids':[d['id'] for d in rows],'resolution':'Requires user confirmation; no automatic choice'} for key,rows in groups.items() if len({r.get('text') for r in rows})>1]
