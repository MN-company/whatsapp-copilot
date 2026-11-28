"""Bounded, local-only model executor and due-work scheduler.
Never enables contact policies itself. Model output cannot choose tools/recipients.
"""
import json,os,secrets,time,threading,subprocess,shutil,hashlib
from pathlib import Path
from datetime import datetime,timezone
import requests
import assistant
from workspace import parse_date
from service.model_backend import MODEL,model_url
MODEL_URL=model_url()
JOBS={};LOCK=threading.Lock();LAST_TICK=None;LAST_ERROR=None;WATCH_MODE='not_started'
SCHEMA={'type':'object','properties':{'action':{'type':'string','enum':['reply','no_reply','ask_user']},'message':{'type':'string'},'reason':{'type':'string'},'missing_facts':{'type':'array','items':{'type':'string'}},'work':{'type':'array','maxItems':8,'items':{'type':'object','properties':{'title':{'type':'string'},'source_message_id':{'type':'string'},'owner':{'type':'string','enum':['me','them']}},'required':['title','source_message_id','owner'],'additionalProperties':False}}},'required':['action','message','reason','missing_facts','work'],'additionalProperties':False}
def local_model(payload):
 from service.model_backend import local_model as generate
 return generate(payload)

def runtime(w):
 try:
  r=requests.get(MODEL_URL+'/api/tags',timeout=1);available=r.ok and any(m.get('name')==MODEL for m in r.json().get('models',[]))
 except Exception:available=False
 with w.db() as c:
  count=c.execute('SELECT COUNT(*) FROM events').fetchone()[0];last=c.execute("SELECT value FROM cursors WHERE name='last_scan'").fetchone()
 return {'model':MODEL,'local_model_ready':bool(available),'background_last_tick':LAST_TICK,'last_error':LAST_ERROR,'index_sync':w.sync_status(),'index_watch_mode':WATCH_MODE,'indexed_messages':count,'last_scan':float(last[0]) if last else None,'image_search':False,'automatic_contacts':sum(p.get('mode')=='automatic' and not p.get('paused') for p in w.records('policy')),'calendar':'Connected calendar tools in ChatGPT, plus local meeting ledger and ICS; autonomous calendar access is not configured','notifications':'Local private inbox; desktop notifications when not focused. No claim of notifications inside a closed ChatGPT chat.','cost':'Local inference; no paid API configured'}

def analyze_contact(w,policy,send,model=local_model,cancelled=lambda:False):
 jid=policy['chat_jid']
 if policy.get('paused') or policy.get('mode')=='on_request':return
 if policy.get('expires_at') and parse_date(policy['expires_at'])<=datetime.now(timezone.utc):return
 with w.db() as c:last=c.execute('SELECT * FROM events WHERE jid=? ORDER BY julianday(at) DESC,seq DESC LIMIT 1',(jid,)).fetchone()
 if not last or last['is_from_me'] or last['seq']<=policy.get('baseline_seq',0) or last['message_id']==policy.get('baseline_message_id'):return
 if policy.get('baseline_timestamp') and str(last['at'])<str(policy['baseline_timestamp']):return
 if policy.get('activated_at'):
  try:
   incoming_time=datetime.fromisoformat(str(last['at']).replace('Z','+00:00'))
   if incoming_time.tzinfo is None:incoming_time=incoming_time.replace(tzinfo=__import__('zoneinfo').ZoneInfo('Europe/Rome'))
   if incoming_time<=parse_date(policy['activated_at']):return
  except (ValueError,TypeError):return
 ctx=assistant.conversation_context(jid,30);fp=ctx['context_fingerprint'];mid=ctx['suggested_reply_to']
 with w.db() as c:
  if c.execute('SELECT 1 FROM decisions WHERE jid=? AND message_id=? AND fingerprint=?',(jid,mid,fp)).fetchone():return
  # Claim before inference. Crash is visible for review, never automatically re-dispatched.
  c.execute('INSERT INTO decisions VALUES(?,?,?,?,?,?)',(jid,mid,fp,'analyzing','{}',time.time()))
 phase='generation'
 try:
  contact=next(iter(w.records('contact',jid=jid)),{})
  facts=[m for m in w.records('memory',limit=200) if m.get('shareable') and jid in m.get('allowed_chat_jids',[])]
  corrections=[m for m in w.records('correction',limit=200) if jid in m.get('allowed_chat_jids',[]) or m.get('chat_jid')==jid]
  # The policy with no freeform and no approved response cannot send any
  # generated text. Escalate immediately instead of wasting 30-120s in Qwen.
  if policy['mode']=='automatic' and not policy.get('allow_freeform',False) and not policy.get('approved_replies'):
   result={'action':'ask_user','message':'','reason':'No approved replies for this automatic policy; choose draft mode or authorize exact responses.','missing_facts':['approved reply policy'],'work':[]}
  else:
   import observability
   started=time.perf_counter()
   try:result=model({'policy':policy,'contact':contact,'allowed_facts':facts,'style_rules':corrections,'context':ctx})
   finally:observability.record(w.root,'autoreply',started)
  allowed={m['id'] for m in ctx['messages']};work=result.get('work',[])
  for item in work[:8]:
   if item.get('source_message_id') in allowed:
    key='work_'+hashlib.sha256((jid+item['source_message_id']+item.get('title','')).encode()).hexdigest()[:24]
    if not w.get('work',key):w.save('work',{'title':item['title'],'chat_jid':jid,'source_message_id':item['source_message_id'],'owner':item.get('owner','me'),'state':'open','origin':'local_model_inference'},key)
  if cancelled():state='cancelled_shutdown'
  elif result['action']=='no_reply':state='no_reply'
  elif result['action']=='ask_user' or result.get('missing_facts') or not result.get('message','').strip():state='exception'
  elif policy['mode']=='automatic' and not policy.get('allow_freeform',False) and result['message'] not in policy.get('approved_replies',[]):
   state='exception';result['reason']='Generated response is outside the user-approved automatic replies. Review in ChatGPT or explicitly configure freeform autonomy.'
  elif policy['mode']=='draft':
   prepared=assistant.prepare_reply(w.pending_db,jid,mid,result['message'],fp);result['draft_id']=prepared['draft_id'];state='draft'
  else:
   # Re-read the delegation after inference so a pause/revocation takes effect before send.
   latest=w.get('policy',policy['id'])
   if not latest or latest.get('paused') or latest.get('mode')!='automatic' or latest.get('updated_at')!=policy.get('updated_at') or (latest.get('expires_at') and parse_date(latest['expires_at'])<=datetime.now(timezone.utc)):state='cancelled_policy_changed'
   else:
    with w.db() as c:c.execute('UPDATE decisions SET state=?,updated=? WHERE jid=? AND message_id=? AND fingerprint=?',('dispatching',time.time(),jid,mid,fp))
    phase='dispatch'
    delivered=send({'chat_jid':jid,'reply_to':mid,'message':result['message'],'context_fingerprint':fp,'request_id':'auto_'+hashlib.sha256((jid+mid+fp).encode()).hexdigest()[:48]});state=delivered['status'];result['delivery']=delivered
 except Exception as e:
  detail=str(e)
  known_detail=detail if isinstance(e,ValueError) and (detail.startswith('Gemini request failed (HTTP ') or detail in {
   'Gemini transport unavailable','Gemini returned no draft','Invalid Gemini decision',
   'Conversation changed; refresh context before drafting','Conversation changed since draft; prepare again',
  }) else type(e).__name__
  state='exception';result={'reason':phase+': '+known_detail,'message':''}
  print('automatic_reply_failed',phase,known_detail,flush=True)
 with w.db() as c:
  c.execute('UPDATE decisions SET state=?,data=?,updated=? WHERE jid=? AND message_id=? AND fingerprint=?',(state,json.dumps(result,ensure_ascii=False),time.time(),jid,mid,fp));w.audit(c,'autopilot', 'policy',policy['id'],{'chat_jid':jid,'message_id':mid,'state':state})
 if state in ('exception','draft','unknown_no_retry'):
  key='decision_'+hashlib.sha256((jid+mid+fp).encode()).hexdigest()[:24]
  w.save('notification',{'title':'Risposta da controllare','chat_jid':jid,'state':'unread','decision_state':state,'source_message_id':mid},key)
 return {'state':state,'result':result}

def notify_desktop(w,notices):
 focus=w.get('focus','current') or {};active=focus.get('until') and parse_date(focus['until'])>datetime.now(timezone.utc)
 eligible=[n for n in notices if not active or n.get('chat_jid') in focus.get('urgent_chat_jids',[])]
 if eligible and shutil.which('osascript'):
  # Fixed generic text: no contact data interpolated into executable AppleScript.
  subprocess.run(['osascript','-e','display notification "Hai nuove attività da controllare nel copilota WhatsApp." with title "WhatsApp Copilota"'],timeout=5,capture_output=True)

def worker_loop(factory,send,stop):
 global LAST_TICK,LAST_ERROR,WATCH_MODE
 from service.changefeed import Watcher
 watcher=None
 while not stop.is_set():
  try:
   w=factory();
   if watcher is None:watcher=Watcher(w.messages);WATCH_MODE=watcher.mode
   started=time.perf_counter();sync=w.sync();LAST_TICK=time.time();__import__('observability').event(w.root,'worker','sync',started);notices=w.tick();notify_desktop(w,notices)
   if not sync.get('has_more'):
    policies=w.records('policy',limit=200)
    if any(p.get('mode')!='on_request' and not p.get('paused') for p in policies) and runtime(w)['local_model_ready']:
     from service.async_operations import schedule_policies
     schedule_policies(w,policies)
   LAST_ERROR=None
  except Exception as e:
   LAST_ERROR=type(e).__name__
   __import__('observability').event(w.root,'worker','sync',status='error')
  if not locals().get('sync',{}).get('has_more'):
   if watcher:watcher.wait(stop,15)
   else:stop.wait(2)
 if watcher:watcher.close()

def start_transcription(w,jid,mid,language,download):
 if os.environ.get('TRANSCRIPTION_WORKER')=='external':
  from service.transcription import enqueue
  return enqueue(w,jid,mid,language)
 if language and not __import__('re').fullmatch(r'[a-z]{2}',language):raise ValueError('Use a two-letter language code')
 source=w.source(jid,mid)
 if source['media_type'] not in ('audio','ptt','voice'):raise ValueError('Select an audio message')
 key=hashlib.sha256((w.canon(jid)+mid).encode()).hexdigest()[:24];folder=w.root/'jobs';folder.mkdir(mode=0o700,exist_ok=True);file=folder/(key+'.json')
 with LOCK:
  if file.exists():
   previous=json.loads(file.read_text())
   if previous.get('state')!='failed':return previous
  initial={'job_id':key,'state':'queued','chat_jid':w.canon(jid),'message_id':mid};file.write_text(json.dumps(initial))
 def run():
  try:
   initial['state']='running';file.write_text(json.dumps(initial));path=download(jid,mid)
   from faster_whisper import WhisperModel
   model=WhisperModel('base',device='cpu',compute_type='int8',download_root=str(w.root/'whisper-models'),cpu_threads=2)
   segments,info=model.transcribe(str(path),language=language or None,beam_size=3,vad_filter=True)
   parts=[];text=[]
   for segment in segments:
    parts.append({'start':segment.start,'end':segment.end,'text':segment.text,'avg_logprob':segment.avg_logprob,'no_speech_prob':segment.no_speech_prob});text.append(segment.text)
   transcript={'text':' '.join(text),'language':info.language,'segments':parts};initial.update(state='completed',text=transcript.get('text','')[:60000],language=transcript.get('language'),segments=transcript.get('segments',[])[:300],warning='Automatic transcript: verify unclear words before acting.')
  except Exception as e:initial.update(state='failed',error=type(e).__name__+'; audio or model unavailable')
  file.write_text(json.dumps(initial,ensure_ascii=False))
 threading.Thread(target=run,daemon=True).start();return initial

def job_status(w,id):
 if os.environ.get("TRANSCRIPTION_WORKER")=="external":
  from service.transcription import status
  return status(w.root,id)
 if not __import__('re').fullmatch(r'[a-f0-9]{24}',id):raise ValueError('Invalid job ID')
 p=w.root/'jobs'/(id+'.json')
 if not p.exists():raise ValueError('Job not found')
 return json.loads(p.read_text())
