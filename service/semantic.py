"""Local multilingual ONNX recall. Vectors are derived, source-scoped and disposable."""
import contextlib, hashlib, json, os, sqlite3, threading, time
from pathlib import Path
MODEL_NAME='Xenova/paraphrase-multilingual-MiniLM-L12-v2'
_LOCK=threading.Lock();_MODELS={}
_STATUS={'state':'starting','last_error':None,'last_progress_at':None}

def model_dir(root):return Path(root)/'semantic-model'
def revision(root):
    p=model_dir(root)/'manifest.json'
    if not p.is_file():raise RuntimeError('Semantic model not installed')
    return json.loads(p.read_text())['revision']

def encode(root,texts):
    import numpy as np
    import onnxruntime as ort
    from tokenizers import Tokenizer
    folder=model_dir(root);rev=revision(root)
    with _LOCK:
        key=str(folder.resolve())+rev
        if key not in _MODELS:
            ort.disable_telemetry_events();options=ort.SessionOptions();options.intra_op_num_threads=2;options.inter_op_num_threads=1;options.log_severity_level=3
            session=ort.InferenceSession(str(folder/'model_quantized.onnx'),options,providers=['CPUExecutionProvider'])
            tokenizer=Tokenizer.from_file(str(folder/'tokenizer.json'));tokenizer.enable_truncation(max_length=128);tokenizer.enable_padding()
            _MODELS[key]=(session,tokenizer)
        session,tokenizer=_MODELS[key];encodings=tokenizer.encode_batch(texts)
        values={'input_ids':np.array([e.ids for e in encodings],dtype=np.int64),'attention_mask':np.array([e.attention_mask for e in encodings],dtype=np.int64),'token_type_ids':np.array([e.type_ids for e in encodings],dtype=np.int64)}
        output=session.run(None,{i.name:values[i.name] for i in session.get_inputs()})[0]
        if output.ndim==3:
            mask=values['attention_mask'][...,None];output=(output*mask).sum(axis=1)/np.maximum(mask.sum(axis=1),1)
        output=output/np.maximum(np.linalg.norm(output,axis=1,keepdims=True),1e-12)
        return output.astype('float32')

def schema(c):
    c.executescript('''CREATE TABLE IF NOT EXISTS semantic_documents(jid TEXT,mid TEXT,event_hash TEXT,transcript_text TEXT,revision TEXT,truncated INTEGER,PRIMARY KEY(jid,mid));
      CREATE TABLE IF NOT EXISTS semantic_vectors(jid TEXT,mid TEXT,part INTEGER,text TEXT,vector BLOB,PRIMARY KEY(jid,mid,part));
      CREATE INDEX IF NOT EXISTS semantic_chat ON semantic_vectors(jid);''')

def attach(c,root):
    p=Path(root)/'transcription.db'
    if p.is_file():
        c.execute('ATTACH DATABASE ? AS audio',(p.resolve().as_uri()+'?mode=ro',))
        if c.execute("SELECT 1 FROM audio.sqlite_master WHERE name='transcripts'").fetchone():return 'audio.transcripts'
    c.execute('CREATE TEMP TABLE IF NOT EXISTS no_transcripts(jid TEXT,message_id TEXT,text TEXT)')
    return 'no_transcripts'

def chunks(text):
    text=text.strip();return [text[i:i+500] for i in range(0,min(len(text),4000),400)]

@contextlib.contextmanager
def index_db(w):
    folder=Path(os.environ.get('SEMANTIC_INDEX_DIR',str(w.root/'semantic-index')));folder.mkdir(parents=True,exist_ok=True)
    c=sqlite3.connect(folder/'semantic.db',timeout=15,uri=True);c.row_factory=sqlite3.Row
    try:
        c.execute('PRAGMA journal_mode=WAL');schema(c)
        with c:yield c
    finally:c.close()

def attach_index(c,w):
    with index_db(w):pass
    path=Path(os.environ.get('SEMANTIC_INDEX_DIR',str(w.root/'semantic-index')))/'semantic.db'
    c.execute('ATTACH DATABASE ? AS sem',(path.resolve().as_uri()+'?mode=ro',))

def index_once(w,limit=32,jid='',embed=None):
    import fcntl
    folder=Path(os.environ.get('SEMANTIC_INDEX_DIR',str(w.root/'semantic-index')));folder.mkdir(parents=True,exist_ok=True)
    # One writer, including maintenance/CLI calls. The hot derived index lives
    # on a Docker-native volume in production, outside the user's memory DB.
    with (folder/'writer.lock').open('a') as lock:
        fcntl.flock(lock,fcntl.LOCK_EX)
        return _index_locked(w,limit,jid,embed)

def _index_locked(w,limit,jid,embed):
    rev=revision(w.root);jid=w.canon(jid) if jid else '';embed=embed or (lambda texts:encode(w.root,texts))
    with w.db() as c:
        attach_index(c,w);audio=attach(c,w.root)
        stale=c.execute('SELECT d.jid,d.mid FROM sem.semantic_documents d WHERE NOT EXISTS(SELECT 1 FROM events e WHERE e.jid=d.jid AND e.message_id=d.mid)').fetchall()
        rows=c.execute(f'''SELECT e.*,COALESCE(t.text,'') audio_text FROM events e LEFT JOIN {audio} t ON t.jid=e.jid AND t.message_id=e.message_id
           LEFT JOIN sem.semantic_documents d ON d.jid=e.jid AND d.mid=e.message_id
           WHERE (d.event_hash IS NOT e.hash OR d.transcript_text IS NOT COALESCE(t.text,'') OR d.revision IS NOT ?)
           '''+('AND e.jid=? ' if jid else '')+'ORDER BY e.seq DESC LIMIT ?',((rev,jid,limit) if jid else (rev,limit))).fetchall()
    prepared=[];all_parts=[]
    for row in rows:
        body='\n'.join(x for x in (row['content'] or '',row['audio_text']) if x);parts=chunks(body)
        prepared.append((row,body,parts,len(all_parts)));all_parts.extend(parts)
    vectors=[]
    for start in range(0,len(all_parts),16):vectors.extend(embed(all_parts[start:start+16]))
    with w.db() as c:
        valid={(r['jid'],r['message_id']):r['hash'] for r in c.execute('SELECT jid,message_id,hash FROM events')}
    with index_db(w) as c:
        c.execute('BEGIN IMMEDIATE')
        for old in stale:
            c.execute('DELETE FROM semantic_vectors WHERE jid=? AND mid=?',tuple(old));c.execute('DELETE FROM semantic_documents WHERE jid=? AND mid=?',tuple(old))
        for row,body,parts,offset in prepared:
            if valid.get((row['jid'],row['message_id']))!=row['hash']:continue
            c.execute('DELETE FROM semantic_vectors WHERE jid=? AND mid=?',(row['jid'],row['message_id']))
            for i,part in enumerate(parts):c.execute('INSERT INTO semantic_vectors VALUES(?,?,?,?,?)',(row['jid'],row['message_id'],i,part,vectors[offset+i].tobytes()))
            c.execute('INSERT OR REPLACE INTO semantic_documents VALUES(?,?,?,?,?,?)',(row['jid'],row['message_id'],row['hash'],row['audio_text'],rev,int(len(body)>4000)))
    return {'indexed':len(rows),'model_revision':rev}

def recall(w,query,jid,limit=10,after='',before='',embed=None):
    import numpy as np
    from workspace import parse_date
    if not isinstance(query,str) or not query.strip() or len(query)>2000:raise ValueError('Query required, maximum 2000 characters')
    if type(limit) is not int or not 1<=limit<=30:raise ValueError('Recall limit must be 1-30')
    jid=w.canon(jid);rev=revision(w.root);embed=embed or (lambda texts:encode(w.root,texts))
    clauses=['e.jid=?','d.revision=?','e.hash=d.event_hash',"d.transcript_text=COALESCE(t.text,'')"];args=[jid,rev]
    for op,value in [('>=',after),('<=',before)]:
        if value:clauses.append('julianday(e.at)'+op+'julianday(?)');args.append(parse_date(value).isoformat())
    with w.db() as c:
        attach_index(c,w);audio=attach(c,w.root)
        rows=c.execute(f'''SELECT v.*,e.at,e.is_from_me,d.truncated,d.transcript_text FROM sem.semantic_vectors v
          JOIN sem.semantic_documents d ON d.jid=v.jid AND d.mid=v.mid JOIN events e ON e.jid=v.jid AND e.message_id=v.mid
          LEFT JOIN {audio} t ON t.jid=e.jid AND t.message_id=e.message_id WHERE '''+' AND '.join(clauses),args).fetchall()
        total=c.execute('SELECT count(*) FROM events WHERE jid=?',(jid,)).fetchone()[0]
        covered=c.execute(f'''SELECT count(*) FROM sem.semantic_documents d JOIN events e ON e.jid=d.jid AND e.message_id=d.mid
          LEFT JOIN {audio} t ON t.jid=e.jid AND t.message_id=e.message_id WHERE e.jid=? AND d.revision=? AND d.event_hash=e.hash AND d.transcript_text=COALESCE(t.text,'')''',(jid,rev)).fetchone()[0]
    if not rows:return {'items':[],'indexed_messages':covered,'source_messages':total,'index_complete':covered==total,'model':MODEL_NAME,'model_revision':rev,'scope':'exact canonical chat; synchronized local history only'}
    q=embed([query])[0];matrix=np.stack([np.frombuffer(r['vector'],dtype=np.float32) for r in rows]);scores=matrix@q
    # Return top passage per message. Similarity is a ranking score, not truth probability.
    ranked=sorted(zip(scores,rows),key=lambda pair:float(pair[0]),reverse=True);seen=set();items=[]
    for score,r in ranked:
        if r['mid'] in seen:continue
        seen.add(r['mid']);items.append({'chat_jid':jid,'message_id':r['mid'],'text':r['text'],'timestamp':r['at'],'is_from_me':bool(r['is_from_me']),'similarity':round(float(score),4),'source':'message and/or automatic audio transcript','truncated':bool(r['truncated'])})
        if len(items)>=limit:break
    return {'items':items,'indexed_messages':covered,'source_messages':total,'index_complete':covered==total,'model':MODEL_NAME,'model_revision':rev,'scope':'exact canonical chat; synchronized local history only','warning':'Semantic ranking is not verified fact; read the cited messages before replying.'}

def runtime(w):
    try:
        rev=revision(w.root)
        if not all((model_dir(w.root)/name).is_file() and (model_dir(w.root)/name).stat().st_size>0 for name in ('model_quantized.onnx','tokenizer.json')):raise RuntimeError('Semantic model files unavailable')
        with index_db(w) as c:count=c.execute('SELECT count(*) FROM semantic_documents WHERE revision=?',(rev,)).fetchone()[0]
        with w.db() as c:total=c.execute('SELECT count(*) FROM events').fetchone()[0]
        return {'model_installed':True,'model':MODEL_NAME,'model_revision':rev,'indexed_documents':count,'source_messages':total,'indexer':dict(_STATUS),'coverage':'derived index; use recall.index_complete for current scoped coverage'}
    except (OSError,ValueError,RuntimeError):return {'model_installed':False,'indexed_documents':0,'indexer':dict(_STATUS)}

def worker(factory,stop):
    while not stop.is_set():
        try:
            _STATUS.update(state='indexing')
            w=factory();result=index_once(w,32)
            _STATUS.update(state='indexing' if result['indexed'] else 'idle',last_error=None)
            if result['indexed']:
                _STATUS['last_progress_at']=time.time();stop.wait(.2);continue
        except Exception as exc:
            # Report aggregated errors without message text or recipient data.
            _STATUS.update(state='error',last_error=type(exc).__name__)
        stop.wait(5)
