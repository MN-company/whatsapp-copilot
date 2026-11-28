"""Repeatable, no-dial Railway benchmarks; store only aggregate numeric evidence.

Voice trials use the actual saved linked-device session and a synthetic Gemini
prompt. They never call a phone number. Read trials discard message data.
The cgroup sampler measures the whole container, not the sum of worker RSS
(which would double-count shared WASM memory).
"""
import contextlib
import json
import os
from pathlib import Path
import re
import signal
import sqlite3
import statistics
import subprocess
import threading
import time

SCHEMA=1
TRIALS=3
READ_TRIALS=7
SAMPLE_SECONDS=.025
LABELS={"baseline-v1","optimized-v1","optimized-v2","optimized-v3","realtime-v4","realtime-v5"}
STAGES={"loading_baileys","authenticated","signaling","relay","wasm_initialize",
        "wasm_compile_begin","wasm_compile_end","wasm_instantiate_begin",
        "wasm_instantiate_end","wasm_reused","wasm_pool_begin","wasm_pool_end","voip_stack",
        "native_init_ack","native_probe_ok","voip_ready","gemini_open",
        "gemini_setup","gemini_first_audio"}
CG=Path("/sys/fs/cgroup")

def current():
    try:return int((CG/"memory.current").read_text())
    except (OSError,ValueError):return None

def counter(file,key):
    try:return int(dict(line.split() for line in (CG/file).read_text().splitlines())[key])
    except (OSError,ValueError,KeyError):return None

def mib(value):return round(value/1048576,2) if value is not None else None
def ms(start):return round((time.perf_counter()-start)*1000,2)

def diff(a,b):
    return b-a if a is not None and b is not None else None

class Sampler:
    def __init__(self):
        self.stop=threading.Event()
        self.start_bytes=current()
        self.peak=self.start_bytes
        self.cpu=counter("cpu.stat","usage_usec")
        self.oom=counter("memory.events","oom_kill")
        self.samples=0
        self.start=time.perf_counter()
        self.thread=threading.Thread(target=self.loop,daemon=True)
        self.thread.start()
    def sample(self):
        value=current()
        if value is not None:
            self.peak=max(value,self.peak or 0)
            self.samples+=1
    def loop(self):
        while not self.stop.wait(SAMPLE_SECONDS):self.sample()
    def finish(self):
        self.stop.set();self.thread.join(timeout=1);self.sample()
        cpu=diff(self.cpu,counter("cpu.stat","usage_usec"))
        return {"elapsed_ms":ms(self.start),"start_mib":mib(self.start_bytes),
                "peak_mib":mib(self.peak),"end_mib":mib(current()),
                "delta_peak_mib":mib(diff(self.start_bytes,self.peak)),
                "cpu_ms":round(cpu/1000,2) if cpu is not None else None,
                "oom_kills":diff(self.oom,counter("memory.events","oom_kill")),
                "memory_samples":self.samples}

def trial(command,env,mode,timeout):
    stages={};safe={};start=time.perf_counter();sampler=Sampler()
    p=None;reader=None;status="failed"
    def read():
        for raw in p.stdout:
            line=raw.strip()
            prefix="[copilot-voice-stage] "
            if line.startswith(prefix):
                stage=line[len(prefix):]
                if stage in STAGES and stage not in stages:
                    stages[stage]={"ms":ms(start),"memory_mib":mib(current())}
                continue
            if len(line)>2048 or not line.startswith("{"):continue
            try:event=json.loads(line)
            except ValueError:continue
            if not isinstance(event,dict):continue
            k=event.get("voice_event")
            if k=="pair_ready":safe["native_ready"]=True
            elif k=="gemini_probe":
                safe["setup"]=event.get("setup") is True
                safe["audio_samples"]=max(0,min(1000000,int(event.get("audio_samples",0))))
                safe["ready"]=event.get("ok") is True and safe["setup"] and safe["audio_samples"]>=2400
    try:
        p=subprocess.Popen(command,env=env,stdin=subprocess.DEVNULL,stdout=subprocess.PIPE,
                           stderr=subprocess.DEVNULL,text=True,errors="replace",start_new_session=True)
        reader=threading.Thread(target=read,daemon=True);reader.start()
        p.wait(timeout=timeout)
        reader.join(timeout=2)
        status="ok" if p.returncode==0 and safe.get("ready") and safe.get("native_ready") and "native_probe_ok" in stages else "failed"
    except subprocess.TimeoutExpired:status="timeout"
    except (OSError,ValueError):status="failed"
    finally:
        if p is not None:
            if p.poll() is None:
                with contextlib.suppress(ProcessLookupError):os.killpg(p.pid,signal.SIGKILL)
                with contextlib.suppress(subprocess.TimeoutExpired):p.wait(timeout=3)
            if reader is not None:reader.join(timeout=2)
            if p.stdout:p.stdout.close()
        result=sampler.finish()
    result.update(mode=mode,status=status,exit_code=p.returncode if p is not None else None,
                  stages=stages,**safe)
    for key,a,b in (("wasm_compile_ms","wasm_compile_begin","wasm_compile_end"),("wasm_init_ms","wasm_initialize","voip_stack"),("gemini_setup_ms","gemini_open","gemini_setup"),("gemini_audio_ms","gemini_setup","gemini_first_audio")):
        if a in stages and b in stages:result[key]=round(stages[b]["ms"]-stages[a]["ms"],2)
    return result

def stats(values):
    values=sorted(v for v in values if isinstance(v,(int,float)) and not isinstance(v,bool))
    if not values:return {"n":0}
    return {"n":len(values),"median":round(statistics.median(values),2),
            "min":round(values[0],2),"max":round(values[-1],2)}

def summarize(rows):
    good=[r for r in rows if r.get("status")=="ok"]
    out={"attempts":len(rows),"passed":len(good)}
    for k in ("elapsed_ms","start_mib","peak_mib","end_mib","delta_peak_mib","cpu_ms","wasm_compile_ms","wasm_init_ms","gemini_setup_ms","gemini_audio_ms"):
        out[k]=stats([r.get(k) for r in good])
    for name in sorted({k for r in good for k in r.get("stages",{})}):
        out[name+"_ms"]=stats([r.get("stages",{}).get(name,{}).get("ms") for r in good])
    return out

def read_benchmark(messages):
    from service.read_store import ReadStore
    store=ReadStore(messages);timings={};counts={}
    # Stable read shapes. No message bodies, names or identifiers are returned.
    def measure(name,fn):
        t=time.perf_counter();value=fn()
        timings.setdefault(name,[]).append(ms(t))
        return value
    sampler=Sampler()
    status="ok"
    try:
        for i in range(READ_TRIALS):
            chats=measure("chats20",lambda:store.chats(limit=20))
            recent=measure("global_messages20",lambda:store.messages(limit=20))
            if recent:
                jid=recent[0]["chat_jid"];mid=recent[0]["id"]
                measure("chat_messages40",lambda:store.messages(chat_jid=jid,limit=40))
                measure("message_context",lambda:store.message_context(mid,5,5,jid=jid))
            counts={"chats_returned":len(chats),"messages_returned":len(recent)}
    except Exception:status="failed"
    finally:resources=sampler.finish()
    return {"status":status,"samples_per_operation":READ_TRIALS,"counts":counts,
            "timings_ms":{k:stats(v) for k,v in timings.items()},
            "cold_ms":{k:v[0] for k,v in timings.items()},"resources":resources}

def gateway_benchmark():
    # Real authenticated MCP round trips over loopback HTTP; no external
    # network timing mixed in with backend latency. No token or response data logged.
    import urllib.request
    token=os.environ.get("BRIDGE_TOKEN","")
    if len(token)<32:return {"status":"unavailable"}
    url="http://127.0.0.1:"+str(int(os.getenv("PORT","8090")))+"/mcp"
    headers={"Authorization":"Bearer "+token,"Content-Type":"application/json",
             "Accept":"application/json, text/event-stream","MCP-Protocol-Version":"2025-11-25"}
    timing={};errors={}
    for i in range(READ_TRIALS):
        for name,method,params in (("discovery","tools/list",{}),("health","tools/call",{"name":"connection_status","arguments":{}}),("chats20","tools/call",{"name":"list_chats","arguments":{"limit":20}})):
            t=time.perf_counter()
            try:
                payload=json.dumps({"jsonrpc":"2.0","id":i+1,"method":method,"params":params}).encode()
                req=urllib.request.Request(url,data=payload,headers=headers)
                with urllib.request.urlopen(req,timeout=8) as response:
                    data=json.loads(response.read(4_000_000))
                if "error" in data or data.get("result",{}).get("isError"):raise ValueError("tool failed")
                timing.setdefault(name,[]).append(ms(t))
            except Exception:errors[name]=errors.get(name,0)+1
    return {"status":"ok" if not errors else "partial","timings_ms":{k:stats(v) for k,v in timing.items()},"errors":errors}

def location(state,label):
    if label not in LABELS:raise ValueError("invalid benchmark label")
    return Path(state)/("benchmark-"+label+".json")

def report(state):
    out={}
    for label in sorted(LABELS):
        path=location(state,label)
        try:
            if path.stat().st_size>100000:continue
            value=json.loads(path.read_text())
            if value.get("schema")==SCHEMA and value.get("label")==label:
                out[label]={"summary":value["summary"],"timestamp":value["timestamp"]}
        except (OSError,ValueError,KeyError,AttributeError):pass
    return out

def log(label,kind,data):
    print("COPILOT_BENCH "+json.dumps({"label":label,"kind":kind,**data},separators=(",",":")),flush=True)

def dialogue_benchmark(manager,env):
    # Independent provider test: actual realtime input, not a text-only setup
    # probe, and no outbound call. Retain only fixed status and numeric evidence.
    sampler=Sampler()
    result={"ok":False,"reason":"probe_failed","turns":[]}
    try:
        p=subprocess.run(manager.VOICE_NODE+["--dialogue-probe"],env=env,stdin=subprocess.DEVNULL,
                         stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True,timeout=42)
        for line in p.stdout.splitlines():
            if len(line)>2048 or not line.startswith("{"):continue
            try:e=json.loads(line)
            except ValueError:continue
            if not isinstance(e,dict) or e.get("voice_event")!="dialogue_probe":continue
            if e.get("reason") not in {"setup_failed","audio_turn_timeout","probe_error","two_audio_turns_verified"}:continue
            rows=[]
            for row in e.get("turns",[])[:2]:
                if not isinstance(row,dict):continue
                safe={k:row[k] for k in ("turn","first_audio_ms","samples") if type(row.get(k)) is int and 0<=row[k]<=1000000}
                safe.update({k:row.get(k) is True for k in ("ok","transcription_seen","turn_complete","fallback","early_audio")})
                if row.get("mode") in {"stream","explicit"}:safe["mode"]=row["mode"]
                rows.append(safe)
            result={"ok":e.get("ok") is True and p.returncode==0 and len(rows)==2 and all(r["ok"] for r in rows),
                    "reason":e["reason"],"setup":e.get("setup") is True,"turns":rows}
    except (OSError,ValueError,TypeError,subprocess.TimeoutExpired):pass
    finally:result["resources"]=sampler.finish()
    return result

def execute(state,messages,manager):
    label=os.getenv("COPILOT_BENCH_RELEASE","")
    if label not in LABELS:return None
    target=location(state,label)
    # Once per labelled release, unless a developer explicitly reruns it.
    if label in report(state):return None
    if not manager.stored_auth():return None
    cfg=manager.config(state)
    env={k:v for k,v in os.environ.items() if k in {"PATH","HOME","VOICE_AUTH_DIR","GEMINI_API_KEY","LANG","TZ","COPILOT_WASM_REUSE"}}
    env["GEMINI_LIVE_MODEL"]=cfg["model"]
    combined=[]
    # Give the Go bridge time to connect; sample idle with no synthetic load.
    time.sleep(2)
    idle=Sampler();time.sleep(1);idle_report=idle.finish()
    log(label,"idle",idle_report)
    reads=read_benchmark(messages);log(label,"reads",reads)
    gateway=gateway_benchmark();log(label,"gateway",gateway)
    for i in range(TRIALS):
        time.sleep(1)
        row=trial(manager.VOICE_NODE+["--benchmark-combined"],env,"combined",100)
        combined.append(row);log(label,"combined",{"trial":i+1,**row})
        # No repeated connection attempts on a failed native session.
        if row["status"]!="ok":break
    time.sleep(1)
    dialogue=dialogue_benchmark(manager,env) if label in {"realtime-v4","realtime-v5"} and all(r["status"]=="ok" for r in combined) else None
    if dialogue is not None:log(label,"dialogue",dialogue)
    summary={"idle":idle_report,"reads":reads,"gateway":gateway,"combined":summarize(combined),"dialogue":dialogue,
             "after_mib":mib(current()),"no_phone_call":True}
    value={"schema":SCHEMA,"label":label,"timestamp":int(time.time()),"summary":summary,
           "combined_trials":combined}
    temp=target.with_suffix(".tmp")
    fd=os.open(temp,os.O_CREAT|os.O_TRUNC|os.O_WRONLY,0o600)
    with os.fdopen(fd,"w") as f:json.dump(value,f,separators=(",",":"))
    os.replace(temp,target)
    log(label,"summary",{"combined":summary["combined"],"after_mib":summary["after_mib"]})
    return value
