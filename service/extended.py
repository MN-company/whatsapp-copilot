"""Extended adapter: schema checks, confined files, durable write deduplication."""
import asyncio,hashlib,json,os,sqlite3,sys,uuid,contextlib,time,tempfile,shutil
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
STATE=Path(os.environ.get('STATE_DIR',str(ROOT/'data')))
CATALOG=json.loads((ROOT/'service/extended-tools.json').read_text())
class Worker:
 def __init__(self):self.process=None
 async def stop(self):
  p=self.process;self.process=None
  if p is not None:
   if p.returncode is None:
    try:p.kill()
    except ProcessLookupError:pass
   await p.wait()
 async def call(self,request):
  if self.process is None or self.process.returncode is not None:
   self.process=await asyncio.create_subprocess_exec(sys.executable,str(ROOT/'service/extended_worker.py'),stdin=asyncio.subprocess.PIPE,stdout=asyncio.subprocess.PIPE,stderr=asyncio.subprocess.DEVNULL,limit=8_000_000,env=dict({k:v for k,v in os.environ.items() if not k.startswith("ICLOUD_CALENDAR_")}, API_KEY=os.environ.get('COPILOT_BRIDGE_TOKEN') or (STATE/'bridge-token').read_text().strip()))
  p=self.process
  try:
   p.stdin.write(json.dumps(request).encode()+b'\n');await p.stdin.drain()
   out=await asyncio.wait_for(p.stdout.readline(),timeout=90)
   if not out:raise ValueError('Extended adapter disconnected; no automatic retry')
   return json.loads(out)
  except BaseException:
   await self.stop();raise

_POOLS={}
def _pool():
 loop=asyncio.get_running_loop()
 pool=_POOLS.get(loop)
 if pool is None:
  # Two isolated workers: a slow attachment does not monopolize normal reads.
  pool=asyncio.Queue()
  for _ in range(2):pool.put_nowait(Worker())
  _POOLS[loop]=pool
 return pool
async def worker(request):
 pool=_pool();item=await pool.get()
 started=time.perf_counter();status='error'
 try:
  result=await item.call(request);status='error' if isinstance(result,dict) and result.get('isError') else 'ok';return result
 finally:
  pool.put_nowait(item)
  from service import observability
  observability.event(STATE,'gateway','extended_worker',started,status)
async def shutdown():
 pool=_POOLS.pop(asyncio.get_running_loop(),None)
 if pool:
  while not pool.empty():await (await pool.get()).stop()

def catalog():return CATALOG
_TOOLS={t['name']:t for t in CATALOG}
_VALIDATORS=None
def validators():
 global _VALIDATORS
 if _VALIDATORS is None:
  import jsonschema
  _VALIDATORS={n:jsonschema.validators.validator_for(t['inputSchema'])(t['inputSchema']) for n,t in _TOOLS.items()}
 return _VALIDATORS
async def call(name,args,read_backend=None):
 t=_TOOLS[name]
 validators()[name].validate(args)
 a=dict(args);request_id=a.pop('request_id',None)
 # Disallow arbitrary Mac file access. Only explicitly staged uploads may be sent.
 if a.get('media_path'):
  p=Path(a['media_path']).resolve()
  if not p.is_relative_to((STATE/'uploads').resolve()) or not p.is_file():raise ValueError('Only staged user uploads may be sent')
  if p.stat().st_size>5_000_000:raise ValueError('Attachment limit is 5 MB')
 if a.get('file_content_base64') and len(a['file_content_base64'])>6_666_668:raise ValueError('Attachment limit is 5 MB')
 write=not t['annotations'].get('readOnlyHint',False)
 payload_hash=hashlib.sha256(json.dumps([name,a],sort_keys=True).encode()).hexdigest()
 if write:
  from service import outbound_control
  outbound_control.ensure(STATE)
  if not isinstance(request_id,str):raise ValueError('Stable UUID request_id required')
  request_id=str(uuid.UUID(request_id))
  with contextlib.closing(sqlite3.connect(STATE/'extended-operations.db')) as c,c:
   c.execute('CREATE TABLE IF NOT EXISTS operations(id TEXT PRIMARY KEY, hash TEXT, state TEXT, result TEXT)')
   c.execute('BEGIN IMMEDIATE')
   previous=c.execute('SELECT hash,state,result FROM operations WHERE id=?',(request_id,)).fetchone()
   if previous:
    if previous[0]!=payload_hash:raise ValueError('request_id already used for different operation')
    return json.loads(previous[2]) if previous[1]=='completed' else {'content':[{'type':'text','text':'unknown_no_retry: inspect WhatsApp before retrying'}],'isError':True}
   c.execute('INSERT INTO operations VALUES(?,?,?,NULL)',(request_id,payload_hash,'dispatching'))
 if not write and read_backend is not None:
  shared=await asyncio.to_thread(read_backend,name,a)
  if shared is not NotImplemented:
   return {'content':[{'type':'text','text':json.dumps(shared,ensure_ascii=False)}],'isError':False}
 # Go's extended media path allowlist includes /tmp, not the persistent upload directory.
 # Only a previously validated owner-staged upload is copied, never an arbitrary path.
 if a.get('media_path'):
  with tempfile.TemporaryDirectory(prefix='copilot-send-',dir='/tmp') as tmp:
   staged=Path(tmp)/Path(a['media_path']).name
   shutil.copyfile(a['media_path'],staged)
   staged.chmod(0o600)
   result=await worker({'method':'call','name':name.removeprefix('extended_'),'arguments':dict(a,media_path=str(staged)),'request_id':request_id})
 else:
  result=await worker({'method':'call','name':name.removeprefix('extended_'),'arguments':a,'request_id':request_id})
 if write and not result.get('isError'):
  for item in result.get('content',[]):
   if item.get('type')=='text':
    try:value=json.loads(item.get('text',''))
    except (ValueError,TypeError):continue
    if isinstance(value,dict) and value.get('success') is False:result['isError']=True
 if write:
  with contextlib.closing(sqlite3.connect(STATE/'extended-operations.db')) as c,c:c.execute('UPDATE operations SET state=?,result=? WHERE id=?',('completed',json.dumps(result),request_id))
 return result
