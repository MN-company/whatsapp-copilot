"""Durable bounded jobs: parallel across chats, ordered within a canonical chat.

Inference/read retries are safe; a possibly dispatched WhatsApp write is never
replayed. Fenced owner tokens prevent an expired worker overwriting a new one.
"""
import concurrent.futures, contextlib, hashlib, json, os, re, secrets, sqlite3, time
from pathlib import Path

PUBLIC_OPERATIONS = {'reply_context','conversation_context','semantic_recall','identity_lookup',
                     'document_extract','media_transcribe','prepare_reply','generate_reply','send_reply'}
WRITE_OPERATIONS = {'send_reply'}
TERMINAL = {'completed','failed','cancelled','expired','unknown_no_retry'}

@contextlib.contextmanager
def db(root):
    c=sqlite3.connect(Path(root)/'async-jobs.db',timeout=10);c.row_factory=sqlite3.Row
    try:
        c.execute('PRAGMA journal_mode=WAL')
        c.executescript('''
        CREATE TABLE IF NOT EXISTS batches(id TEXT PRIMARY KEY,request_id TEXT UNIQUE,spec TEXT,created REAL);
        CREATE TABLE IF NOT EXISTS jobs(id TEXT PRIMARY KEY,batch_id TEXT,pos INTEGER,jid TEXT,operation TEXT,args TEXT,
          state TEXT,stage TEXT,checkpoint TEXT,result TEXT,error TEXT,owner TEXT,lease REAL,deadline REAL,
          attempts INTEGER DEFAULT 0,created REAL,updated REAL);
        CREATE INDEX IF NOT EXISTS queue_state ON jobs(state,created,pos);
        CREATE INDEX IF NOT EXISTS queue_chat ON jobs(jid,state);
        CREATE TABLE IF NOT EXISTS runtime(name TEXT PRIMARY KEY,data TEXT,updated REAL);
        ''')
        with c:yield c
    finally:c.close()

def enqueue(root,request_id,items,ttl_s=900,internal=False):
    if not isinstance(request_id,str) or not re.fullmatch(r'[A-Za-z0-9_.:-]{8,128}',request_id):raise ValueError('Stable request_id required (8-128 characters)')
    if type(ttl_s) is not int or not 10<=ttl_s<=3600:raise ValueError('ttl_s must be 10-3600')
    if not isinstance(items,list) or not 1<=len(items)<=25:raise ValueError('Use 1-25 jobs per batch')
    for item in items:
        if item['operation'] not in PUBLIC_OPERATIONS|({'policy_analysis'} if internal else set()):raise ValueError('Operation is not available asynchronously')
        if not item.get('chat_jid'):raise ValueError('Resolved canonical chat required')
    spec=json.dumps({'items':items,'ttl_s':ttl_s},sort_keys=True,ensure_ascii=False)
    if len(spec)>200000:raise ValueError('Batch too large')
    bid=hashlib.sha256(request_id.encode()).hexdigest()[:24];now=time.time()
    with db(root) as c:
        c.execute('BEGIN IMMEDIATE')
        old=c.execute('SELECT spec FROM batches WHERE id=?',(bid,)).fetchone()
        if old:
            if old[0]!=spec:raise ValueError('request_id already used for another batch')
        else:
            if c.execute("SELECT count(*) FROM jobs WHERE state IN ('queued','running','dispatching')").fetchone()[0]+len(items)>500:raise ValueError('Queue full; wait for pending jobs')
            c.execute('INSERT INTO batches VALUES(?,?,?,?)',(bid,request_id,spec,now))
            for pos,item in enumerate(items):
                jid=hashlib.sha256((bid+':'+str(pos)).encode()).hexdigest()[:24]
                c.execute('INSERT INTO jobs(id,batch_id,pos,jid,operation,args,state,stage,deadline,created,updated) VALUES(?,?,?,?,?,?,\'queued\',\'queued\',?,?,?)',
                    (jid,bid,pos,item['chat_jid'],item['operation'],json.dumps(item['arguments'],ensure_ascii=False),now+ttl_s,now,now))
    return status(root,bid)

def status(root,batch_id):
    with db(root) as c:
        if not c.execute('SELECT 1 FROM batches WHERE id=?',(batch_id,)).fetchone():raise ValueError('Unknown batch')
        rows=c.execute('SELECT * FROM jobs WHERE batch_id=? ORDER BY pos',(batch_id,)).fetchall()
    items=[]
    for r in rows:
        d={k:r[k] for k in ('id','jid','operation','state','stage','attempts','created','updated','error')}
        d['chat_jid']=d.pop('jid');d['job_id']=d.pop('id')
        d['result']=json.loads(r['result']) if r['result'] else None
        d['checkpoint_available']=bool(r['checkpoint']);items.append(d)
    terminal=all(i['state'] in TERMINAL for i in items)
    return {'batch_id':batch_id,'state':'finished' if terminal else 'running','finished':terminal,'jobs':items,
            'completed':sum(i['state']=='completed' for i in items),'total':len(items),'ordering':'one active job per canonical chat; bounded parallel chats'}

def cancel(root,batch_id):
    status(root,batch_id)
    with db(root) as c:
        # dispatching includes operations that may have reached WhatsApp. Never
        # claim those were cancelled or safe to replay.
        c.execute("UPDATE jobs SET state='cancelled',stage='cancelled',owner=NULL,updated=? WHERE batch_id=? AND state IN ('queued','running')",(time.time(),batch_id))
    result=status(root,batch_id);result['dispatching_not_recalled']=any(j['state']=='dispatching' for j in result['jobs']);return result

def recover(c,now):
    c.execute("UPDATE jobs SET state='unknown_no_retry',stage='inspect_send_journal',owner=NULL,updated=? WHERE state='dispatching' AND lease<?",(now,now))
    c.execute("UPDATE jobs SET state=CASE WHEN deadline<=? THEN 'expired' WHEN attempts>=3 THEN 'failed' ELSE 'queued' END,stage='lease_recovered',owner=NULL,updated=? WHERE state='running' AND lease<?",(now,now,now))
    c.execute("UPDATE jobs SET state='expired',stage='expired',updated=? WHERE state='queued' AND deadline<=?",(now,now))

def claim(root):
    now=time.time()
    with db(root) as c:
        c.execute('BEGIN IMMEDIATE');recover(c,now)
        row=c.execute("""SELECT j.* FROM jobs j WHERE j.state='queued' AND j.deadline>?
          AND NOT EXISTS(SELECT 1 FROM jobs a WHERE a.jid=j.jid AND a.state IN ('running','dispatching'))
          AND NOT EXISTS(SELECT 1 FROM jobs p WHERE p.jid=j.jid AND p.state='queued' AND (p.created<j.created OR (p.created=j.created AND p.rowid<j.rowid)))
          AND (j.operation NOT IN ('send_reply') OR NOT EXISTS(SELECT 1 FROM jobs s WHERE s.state='dispatching'))
          ORDER BY j.created,j.pos,j.rowid LIMIT 1""",(now,)).fetchone()
        if not row:return None
        owner=secrets.token_hex(16)
        c.execute("UPDATE jobs SET state='running',stage='claimed',owner=?,lease=?,attempts=attempts+1,updated=? WHERE id=?",(owner,now+30,now,row['id']))
        return dict(row,owner=owner,args=json.loads(row['args']),attempts=row['attempts']+1)

class Context:
    def __init__(self,root,job,stop):self.root,self.job,self.stop=root,job,stop
    def cancelled(self):
        if self.stop.is_set() or time.time()>=self.job['deadline']:return True
        with db(self.root) as c:r=c.execute('SELECT state,owner FROM jobs WHERE id=?',(self.job['id'],)).fetchone()
        return not r or r['owner']!=self.job['owner'] or r['state'] not in ('running','dispatching')
    def checkpoint(self,stage,value):
        if self.cancelled():raise InterruptedError('Job cancelled or expired')
        with db(self.root) as c:
            c.execute('UPDATE jobs SET stage=?,checkpoint=?,updated=? WHERE id=? AND owner=? AND state IN (\'running\',\'dispatching\')',
                      (stage,json.dumps(value,ensure_ascii=False),time.time(),self.job['id'],self.job['owner']))
    def dispatch(self):
        # Serialize queued sends without serializing generation in other chats.
        while not self.cancelled():
            with db(self.root) as c:
                c.execute('BEGIN IMMEDIATE')
                busy=c.execute("SELECT 1 FROM jobs WHERE state='dispatching' AND id!=?",(self.job['id'],)).fetchone()
                if not busy:
                    changed=c.execute("UPDATE jobs SET state='dispatching',stage='dispatching',updated=? WHERE id=? AND owner=? AND state='running' AND deadline>?",(time.time(),self.job['id'],self.job['owner'],time.time())).rowcount
                    if not changed:raise InterruptedError('Job cancelled or expired')
                    return
            self.stop.wait(.1)
        raise InterruptedError('Job cancelled or expired')

def execute(root,job,handler,stop):
    ctx=Context(root,job,stop)
    try:
        if job['operation'] in WRITE_OPERATIONS:ctx.dispatch()
        result=handler(job['operation'],job['args'],ctx)
        state='completed';error=None
        if isinstance(result,dict) and (result.get('status')=='unknown_no_retry' or result.get('state')=='unknown_no_retry'):state='unknown_no_retry'
    except InterruptedError:result=None;state='cancelled';error='Cancelled or deadline exceeded'
    except Exception as exc:
        result=None
        with db(root) as c:current=c.execute('SELECT state FROM jobs WHERE id=?',(job['id'],)).fetchone()
        state='unknown_no_retry' if current and current[0]=='dispatching' else 'failed';error=type(exc).__name__+': '+str(exc)[:250]
    with db(root) as c:
        c.execute("UPDATE jobs SET state=?,stage=?,result=?,error=?,owner=NULL,updated=? WHERE id=? AND owner=? AND state IN ('running','dispatching')",(state,state,json.dumps(result,ensure_ascii=False),error,time.time(),job['id'],job['owner']))

def run(root,handler,stop,concurrency=4):
    concurrency=max(1,min(8,int(concurrency)));pool=concurrent.futures.ThreadPoolExecutor(max_workers=concurrency,thread_name_prefix='wa-job');active={}
    try:
        while not stop.is_set():
            for key,(future,job) in list(active.items()):
                if future.done():future.result();del active[key]
            while len(active)<concurrency:
                job=claim(root)
                if not job:break
                active[job['id']]=(pool.submit(execute,root,job,handler,stop),job)
            with db(root) as c:
                now=time.time()
                for _,job in active.values():c.execute("UPDATE jobs SET lease=? WHERE id=? AND owner=? AND state IN ('running','dispatching')",(now+30,job['id'],job['owner']))
                c.execute('INSERT OR REPLACE INTO runtime VALUES(?,?,?)',('pool',json.dumps({'concurrency':concurrency,'active':len(active)}),now))
            stop.wait(.25 if active else 1)
    finally:pool.shutdown(wait=True,cancel_futures=True)

def runtime(root):
    with db(root) as c:
        row=c.execute("SELECT data,updated FROM runtime WHERE name='pool'").fetchone()
        counts=dict(c.execute('SELECT state,count(*) FROM jobs GROUP BY state'))
    return {'counts':counts,'worker':json.loads(row[0]) if row else None,'heartbeat_age_s':round(time.time()-row[1],1) if row else None}
