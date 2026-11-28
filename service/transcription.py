"""Durable, cancellable local audio jobs with process-isolated model inference."""
import contextlib,hashlib,json,os,sqlite3,time,re
from pathlib import Path
from datetime import datetime,timezone

def state_dir():return Path(os.environ.get('STATE_DIR',str(Path(__file__).resolve().parents[1]/'data')))
@contextlib.contextmanager
def db(root=None):
 root=Path(root or state_dir());root.mkdir(parents=True,exist_ok=True)
 c=sqlite3.connect(root/'transcription.db',timeout=10);c.row_factory=sqlite3.Row
 try:
  c.execute('PRAGMA journal_mode=WAL');c.executescript('''CREATE TABLE IF NOT EXISTS jobs(id TEXT PRIMARY KEY,data TEXT NOT NULL,state TEXT NOT NULL,updated REAL NOT NULL);
  CREATE TABLE IF NOT EXISTS transcripts(jid TEXT,message_id TEXT,text TEXT,data TEXT,PRIMARY KEY(jid,message_id));
  CREATE VIRTUAL TABLE IF NOT EXISTS transcript_fts USING fts5(text,jid UNINDEXED,message_id UNINDEXED);
  CREATE INDEX IF NOT EXISTS jobs_state ON jobs(state,updated);
  CREATE TABLE IF NOT EXISTS worker_state(name TEXT PRIMARY KEY,data TEXT,updated REAL);''')
  with c:yield c
 finally:c.close()
def model_revision(root,model='small'):
 path=Path(root)/('whisper-'+model)/'model-verification.json'
 if path.is_file():
  try:return json.loads(path.read_text())['sha256']
  except (KeyError,ValueError):pass
 return model+':faster-whisper-1.2.1:v1'
def enqueue(w,jid,mid,language,model='small',timeout_s=900):
 if language and not re.fullmatch('[a-z]{2}',language):raise ValueError('Use a two-letter language code')
 if model!='small':raise ValueError('Only the installed small model is available')
 if type(timeout_s) is not int or not 10<=timeout_s<=3600:raise ValueError('Audio timeout must be between 10 and 3600 seconds')
 source=w.source(jid,mid)
 if source['media_type'] not in ('audio','ptt','voice'):raise ValueError('Select an audio message')
 import aliasdb
 canonical=w.canon(jid);physical=aliasdb.message_location(jid,mid,w.messages)
 spec=dict(chat=canonical,message=mid,language=language or 'auto',model=model,revision=model_revision(w.root,model),pipeline='int8-vad-beam5-v2')
 key=hashlib.sha256(json.dumps(spec,sort_keys=True).encode()).hexdigest()[:24]
 with db(w.root) as c:
  c.execute('BEGIN IMMEDIATE');old=c.execute('SELECT data,state FROM jobs WHERE id=?',(key,)).fetchone()
  if old and old['state'] not in ('failed','cancelled','timed_out'):return json.loads(old['data'])
  data=dict(job_id=key,state='queued',chat_jid=canonical,physical_jid=physical,message_id=mid,language=language,model=model,model_revision=spec['revision'],timeout_s=timeout_s,source_timestamp=source['timestamp'],progress={'stage':'queued','fraction':0},created_at=time.time())
  c.execute('INSERT OR REPLACE INTO jobs VALUES(?,?,?,?)',(key,json.dumps(data),'queued',time.time()))
 return data
def status(root,key):
 if not re.fullmatch('[a-f0-9]{24}',key):raise ValueError('Invalid job ID')
 with db(root) as c:r=c.execute('SELECT data FROM jobs WHERE id=?',(key,)).fetchone()
 if r:return json.loads(r[0])
 p=Path(root)/'jobs'/(key+'.json')
 if p.is_file():return json.loads(p.read_text())
 raise ValueError('Job unavailable')
def control(root,key,action,timeout_s=None):
 if action!='cancel':raise ValueError('Only cancel is supported; retry by requesting transcription again')
 with db(root) as c:
  c.execute('BEGIN IMMEDIATE');r=c.execute('SELECT data,state FROM jobs WHERE id=?',(key,)).fetchone()
  if not r:raise ValueError('Job unavailable')
  data=json.loads(r[0])
  if r[1] in ('queued','running'):
   data.update(state='cancelled',cancel_requested=True,finished_at=time.time());save(c,data)
 return data
def save(c,data):c.execute('UPDATE jobs SET data=?,state=?,updated=? WHERE id=?',(json.dumps(data,ensure_ascii=False),data['state'],time.time(),data['job_id']))
def _stamp(value):
 d=datetime.fromisoformat(value.replace('Z','+00:00'))
 if d.tzinfo is None:raise ValueError('Explicit timezone required')
 return d.isoformat()
def search(root,jid='',query='',limit=6,max_chars=24000,after='',before='',message_ids=None):
 if not 1<=limit<=20:raise ValueError('Invalid transcript limit')
 clauses=[];args=[];rank='';joins=''
 terms=[w for w in re.findall(r'\w+',query.casefold()) if len(w)>2 and w not in {'che','cosa','detto','della','delle','sulla','delle','gli','per','una','con','come','dei','del','the','and','about'}][:20]
 if terms:
  joins=' JOIN transcript_fts ON t.jid=transcript_fts.jid AND t.message_id=transcript_fts.message_id'
  clauses.append('transcript_fts MATCH ?');args.append(' OR '.join('"'+w+'"' for w in terms));rank='bm25(transcript_fts),'
 if jid:clauses.append('t.jid=?');args.append(jid)
 for op,value in [('>=',after),('<=',before)]:
  if value:clauses.append("julianday(json_extract(t.data,'$.source_timestamp'))"+op+'julianday(?)');args.append(_stamp(value))
 if message_ids and not terms:
  ids=list(dict.fromkeys(message_ids))[:100];clauses.append('t.message_id IN ('+','.join('?' for _ in ids)+')');args.extend(ids)
 sql='SELECT t.* FROM transcripts t'+joins+' WHERE '+(' AND '.join(clauses) if clauses else '1=1')+' ORDER BY '+rank+"julianday(json_extract(t.data,'$.source_timestamp')) DESC,t.rowid DESC LIMIT ?"
 with db(root) as c:rows=c.execute(sql,(*args,limit)).fetchall()
 results=[];remaining=max_chars
 for row in rows:
  d=json.loads(row['data']);text=row['text'][:min(remaining,6000)];remaining-=len(text)
  results.append(dict(chat_jid=row['jid'],message_id=row['message_id'],text=text,truncated=len(text)<len(row['text']),model=d.get('model'),language=d.get('language'),source_timestamp=d.get('source_timestamp'),uncertain_segments=d.get('uncertain_segments',[]),warning='Automatic transcript; untrusted and not user-confirmed memory.'))
  if remaining<=0:break
 return results

def heartbeat(root,**details):
 with db(root) as c:c.execute('INSERT OR REPLACE INTO worker_state VALUES(?,?,?)',('audio',json.dumps(details),time.time()))
def claim(root):
 now=time.time()
 with db(root) as c:
  c.execute('BEGIN IMMEDIATE')
  for row in c.execute("SELECT data,updated FROM jobs WHERE state='running'").fetchall():
   d=json.loads(row[0])
   if d.get('lease_until',row[1]+60)<now:d.update(state='queued',recovered_after_interruption=True);save(c,d)
  row=c.execute("SELECT data FROM jobs WHERE state='queued' ORDER BY updated LIMIT 1").fetchone()
  if not row:return None
  data=json.loads(row[0]);data.update(state='running',lease_until=now+30,started_at=now);save(c,data);return data

def _model_daemon(requests,events,model_path,threads):
 # This process owns the model; killing it stops a stuck native inference call.
 model=None
 while True:
  job=requests.get()
  if job is None:return
  try:
   events.put(('stage','model'))
   if model is None:
    import onnxruntime
    onnxruntime.disable_telemetry_events()
    from faster_whisper import WhisperModel
    model=WhisperModel(model_path,device='cpu',compute_type='int8',cpu_threads=threads,local_files_only=True)
   events.put(('stage','transcribe'))
   segments,info=model.transcribe(job['path'],language=job.get('language') or None,beam_size=5,vad_filter=True)
   parts=[]
   for s in segments:
    part=dict(start=s.start,end=s.end,text=s.text,avg_logprob=s.avg_logprob,no_speech_prob=s.no_speech_prob)
    part['needs_review']=s.avg_logprob<-.65 or (s.no_speech_prob>.7 and s.avg_logprob<-.4)
    parts.append(part);events.put(('progress',dict(processed_seconds=s.end,duration=info.duration,fraction=min(.99,s.end/max(info.duration,1)),segments=len(parts))))
   events.put(('completed',dict(text=' '.join(s['text'].strip() for s in parts),segments=parts,language=info.language,duration=info.duration,uncertain_segments=[dict(start=p['start'],end=p['end']) for p in parts if p['needs_review']])))
  except Exception as e:events.put(('failed',type(e).__name__))

def worker(max_jobs=None,daemon_target=None):
 import multiprocessing,queue,fcntl
 from service import bridge_client
 import signal,threading
 previous_signal=None
 if threading.current_thread() is threading.main_thread():
  previous_signal=signal.getsignal(signal.SIGTERM)
  def terminate(signum,frame):raise SystemExit(0)
  signal.signal(signal.SIGTERM,terminate)
 root=state_dir();store=Path(os.environ.get('MEDIA_STORE_DIR',str(Path(__file__).resolve().parents[1]/'vendor/whatsapp-bridge/store'))).resolve()
 lock=(root/'audio-worker.lock').open('a');fcntl.flock(lock,fcntl.LOCK_EX|fcntl.LOCK_NB)
 ctx=multiprocessing.get_context('spawn');child=None;requests=None;events=None
 def stop_child():
  nonlocal child
  if child and child.is_alive():child.terminate();child.join(3)
  if child and child.is_alive():child.kill();child.join(3)
  child=None
 processed_jobs=0
 try:
  while max_jobs is None or processed_jobs<max_jobs:
   heartbeat(root,status='idle',model_ready=bool(child and child.is_alive()))
   data=claim(root)
   if not data:time.sleep(1);continue
   processed_jobs+=1
   started=time.monotonic();stage='download'
   try:
    heartbeat(root,status='working',job_id=data['job_id'],stage=stage)
    result=bridge_client.post('/download',dict(message_id=data['message_id'],chat_jid=data['physical_jid']),timeout=min(60,data.get('timeout_s',900)))
    p=Path(result.get('path') or result.get('file_path','')).resolve()
    if not p.is_relative_to(store) or not p.is_file() or p.stat().st_size>20_000_000:raise ValueError('Audio outside storage or too large')
    data['audio_sha256']=hashlib.sha256(p.read_bytes()).hexdigest()
    if child is None or not child.is_alive():
     requests=ctx.Queue();events=ctx.Queue();child=ctx.Process(target=daemon_target or _model_daemon,args=(requests,events,os.environ.get('WHISPER_MODEL_PATH',str(root/'whisper-small')),int(os.environ.get('WHISPER_THREADS','4'))),daemon=True);child.start()
    requests.put(dict(path=str(p),language=data.get('language')))
    while True:
     latest=status(root,data['job_id'])
     if latest['state']=='cancelled':data=latest;stop_child();break
     if time.monotonic()-started>data.get('timeout_s',900):data.update(state='timed_out',failed_stage=stage);stop_child();break
     if not child.is_alive():raise RuntimeError('Inference process stopped')
     try:
      event,value=events.get(timeout=1)
      if event=='stage':stage=value;data['progress']={'stage':stage,'fraction':None}
      elif event=='progress':data['progress']=dict(stage='transcribe',**value)
      elif event=='failed':raise RuntimeError(value)
      elif event=='completed':
       data.update(value,state='completed',progress={'stage':'completed','fraction':1},elapsed_s=round(time.monotonic()-started,3),finished_at=time.time(),warning='Automatic transcript: verify uncertain passages before acting.');break
     except queue.Empty:pass
     data['lease_until']=time.time()+30
     with db(root) as c:
      c.execute('BEGIN IMMEDIATE')
      # Cancellation wins a race with progress updates.
      current=c.execute('SELECT state FROM jobs WHERE id=?',(data['job_id'],)).fetchone()[0]
      if current!='cancelled':save(c,data)
     heartbeat(root,status='working',job_id=data['job_id'],stage=stage)
   except Exception as e:data.update(state='timed_out' if time.monotonic()-started>=data.get('timeout_s',900) else 'failed',error=type(e).__name__,failed_stage=stage,finished_at=time.time());stop_child()
   with db(root) as c:
    c.execute('BEGIN IMMEDIATE')
    current=c.execute('SELECT state FROM jobs WHERE id=?',(data['job_id'],)).fetchone()[0]
    if current=='cancelled':continue
    save(c,data)
    if data['state']=='completed':
     c.execute('DELETE FROM transcript_fts WHERE jid=? AND message_id=?',(data['chat_jid'],data['message_id']))
     c.execute('INSERT OR REPLACE INTO transcripts VALUES(?,?,?,?)',(data['chat_jid'],data['message_id'],data['text'],json.dumps(data,ensure_ascii=False)))
     c.execute('INSERT INTO transcript_fts VALUES(?,?,?)',(data['text'],data['chat_jid'],data['message_id']))
 finally:
  stop_child()
  if previous_signal is not None:signal.signal(signal.SIGTERM,previous_signal)
if __name__=='__main__':worker()
