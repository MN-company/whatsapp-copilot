"""Readiness checks for actual dependencies; liveness remains a separate endpoint."""
import contextlib,json,os,shutil,sqlite3,time,urllib.request,threading
from pathlib import Path
_CACHE={};_LOCK=threading.Lock()
def _readable_db(path):
 if not path.is_file():return False
 try:
  with contextlib.closing(sqlite3.connect(path.as_uri()+'?mode=ro',uri=True,timeout=.5)) as c:c.execute('SELECT name FROM sqlite_master LIMIT 1').fetchone()
  return True
 except (OSError,sqlite3.Error):return False
def check(root=None,messages=None,bridge_probe=None,use_cache=True,essential=False):
 root=Path(root or os.environ.get('STATE_DIR',str(Path(__file__).resolve().parents[1]/'data'))).resolve()
 messages=Path(messages or Path(__file__).resolve().parents[1]/'vendor/whatsapp-bridge/store/messages.db').resolve()
 key=(str(root),str(messages),essential);now=time.time()
 with _LOCK:
  cached=_CACHE.get(key)
  if use_cache and cached and now-cached[0]<3:return cached[1]
 components={}
 if bridge_probe is None:
  def bridge_probe():
   from service.bridge_client import base_url
   opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
   with opener.open(base_url()+'/health',timeout=2) as r:return json.load(r)
 try:connected=bool(bridge_probe().get('connected'))
 except Exception:connected=False
 components['whatsapp']={'status':'ok' if connected else 'disconnected','automatic_pairing':False}
 readable=_readable_db(messages) and _readable_db(root/'copilot.db')
 components['database']={'status':'ok' if readable else 'unavailable'}
 try:
  tunnel=json.loads((root/'tunnel-health.json').read_text());components['tunnel']={'status':tunnel['status'] if now-tunnel['checked_at']<90 else 'stale','process_count':tunnel.get('process_count',0)}
 except (OSError,ValueError,KeyError):components['tunnel']={'status':'unverified'}
 try:free=shutil.disk_usage(root).free
 except OSError:free=0
 minimum=64_000_000 if essential else 500_000_000
 components['disk']={'status':'ok' if free>=minimum else 'low_space','free_bytes':free,'minimum_bytes':minimum}
 model=root/'whisper-small';model_ready=all((model/n).is_file() and (model/n).stat().st_size>0 for n in ('model.bin','config.json','tokenizer.json','vocabulary.txt'))
 audio={'status':'worker_unavailable','model_installed':model_ready,'queued':0,'running':0,'heartbeat_age_s':None,'queue_stalled':False}
 try:
  with contextlib.closing(sqlite3.connect((root/'transcription.db').as_uri()+'?mode=ro',uri=True,timeout=.5)) as c:
   row=c.execute("SELECT data,updated FROM worker_state WHERE name='audio'").fetchone()
   counts=dict(c.execute('SELECT state,count(*) FROM jobs GROUP BY state'))
   audio.update(queued=counts.get('queued',0),running=counts.get('running',0))
   if row:
    worker=json.loads(row[0]);age=max(0,now-row[1]);audio['heartbeat_age_s']=round(age,1)
    oldest=c.execute("SELECT min(updated) FROM jobs WHERE state='queued'").fetchone()[0]
    stalled=bool(oldest and now-oldest>60 and worker.get('status')=='idle')
    audio.update(status='ok' if model_ready and age<90 and not stalled else 'stale' if age>=90 else 'queue_stalled' if stalled else 'model_missing',queue_stalled=stalled,worker_stage=worker.get('stage','idle'))
    latest=c.execute("SELECT data,state FROM jobs ORDER BY updated DESC LIMIT 1").fetchone()
   if latest and latest[1]=='failed' and json.loads(latest[0]).get('failed_stage')=='model':audio['status']='model_load_failed'
 except (sqlite3.Error,OSError):pass
 components['transcription']=audio
 try:
  with contextlib.closing(sqlite3.connect((root/'async-jobs.db').as_uri()+'?mode=ro',uri=True,timeout=.5)) as c:
   row=c.execute("SELECT data,updated FROM runtime WHERE name='pool'").fetchone()
  age=now-row[1] if row else None
  components['async_jobs']={'status':'ok' if age is not None and age<30 else 'stale','heartbeat_age_s':round(age,1) if age is not None else None,'concurrency':json.loads(row[0]).get('concurrency') if row else None}
 except (sqlite3.Error,OSError):
  # Older deployments and isolated audio fixtures do not have the new pool.
  if (root/'async-jobs.db').exists():components['async_jobs']={'status':'unavailable'}
 if essential:
  components['transcription']={'status':'disabled','provider':'gemini','local_worker_required':False}
  if components['tunnel']['status']=='unverified':components['tunnel']['status']='external_unverified'
  if 'async_jobs' in components:components['async_jobs']={'status':'disabled'}
 result={'status':'ready' if all(x['status'] in ('ok','disabled','external_unverified') for x in components.values()) else 'degraded','components':components,'checked_at':now,'history_complete':False}
 with _LOCK:_CACHE[key]=(now,result)
 return result

def maintenance(db_factory,stop):
 from service.send_recovery import reconcile
 while not stop.wait(30):
  try:reconcile(db_factory,limit=10)
  except Exception:pass
