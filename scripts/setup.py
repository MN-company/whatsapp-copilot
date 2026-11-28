#!/usr/bin/env python3
"""Local setup CLI. No secret output, cloud purchases or automatic sends."""
import argparse,json,os,secrets,shutil,subprocess,sys,urllib.request
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
ENV=ROOT/".env"
BASE="http://127.0.0.1:8090"
KEYS=("COPILOT_MCP_TOKEN","COPILOT_BRIDGE_TOKEN")
COMPOSE=["docker","compose","-f",str(ROOT/"compose.selfhost.yaml"),"--env-file",str(ENV)]
def load():
    if ENV.is_symlink():raise ValueError("Refusing symlinked .env")
    values={}
    if ENV.exists():
        if ENV.stat().st_mode & 0o077:raise ValueError(".env must be private: chmod 600 .env")
        for line in ENV.read_text().splitlines():
            if not line.strip() or line.lstrip().startswith("#"):continue
            k,sep,v=line.partition("=")
            if sep:values[k.strip()]=v.strip()
    return values
def init():
    if ENV.exists() or ENV.is_symlink():
        values=load()
        if any(len(values.get(k,""))<32 for k in KEYS) or values[KEYS[0]]==values[KEYS[1]]:
            raise ValueError("Existing .env must contain distinct tokens of at least 32 characters; never overwrite it")
        return False
    fd=os.open(ENV,os.O_WRONLY|os.O_CREAT|os.O_EXCL,0o600)
    with os.fdopen(fd,"w") as out:
        for k in KEYS:out.write(k+"="+secrets.token_urlsafe(48)+"\n")
        out.write("GEMINI_API_KEY=\nICLOUD_CALENDAR_USER=\nICLOUD_CALENDAR_APP_PASSWORD=\nICLOUD_CALENDAR_AUTO_DISCOVER=0\n")
    return True
def run(args,quiet=False):
    if not shutil.which("docker"):raise ValueError("Install Docker with Compose v2 first")
    return subprocess.run(COMPOSE+args,cwd=ROOT,check=True,stdout=subprocess.DEVNULL if quiet else None)
def rpc(token,method,params=None):
    data={"jsonrpc":"2.0","id":1,"method":method,"params":params or {}}
    req=urllib.request.Request(BASE+"/mcp",data=json.dumps(data).encode(),headers={"Content-Type":"application/json","Accept":"application/json, text/event-stream","Authorization":"Bearer "+token})
    opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
    with opener.open(req,timeout=12) as res:payload=json.load(res)
    if "error" in payload or payload.get("result",{}).get("isError"):raise ValueError("MCP request rejected")
    return payload["result"]
def doctor():
    values=load()
    result={"service":"not_ready","mcp_authenticated":False,"catalog_count":None,"whatsapp_connected":False,"writes_performed":False}
    try:
        opener=urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with opener.open(BASE+"/healthz",timeout=3) as res:result["service"]=json.load(res).get("status","unknown")
        token=values[KEYS[0]]
        rpc(token,"initialize",{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"copilot-setup","version":"11.0.0"}})
        catalog=rpc(token,"tools/list").get("tools",[])
        result.update(mcp_authenticated=True,catalog_count=len(catalog))
        reply=rpc(token,"tools/call",{"name":"connection_status","arguments":{}})
        value=json.loads(reply["content"][0]["text"])
        result["whatsapp_connected"]=bool(value.get("live_connection"))
        result["voice_ready"]=value.get("voice_pairing",{}).get("stage")=="voip_ready"
    except (OSError,ValueError,KeyError,TypeError):pass
    return result
def main():
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command",choices=["init","install","pair","doctor","stop"])
    args=parser.parse_args()
    try:
        if args.command=="init":
            print(json.dumps({"created":init(),"secrets_printed":False}))
        elif args.command=="install":
            init();run(["config","--quiet"],quiet=True)
            run(["up","-d","--build"])
            print(json.dumps({"status":"started","next":"python3 scripts/setup.py pair (only for a new session), then doctor","writes_performed":False}))
        elif args.command=="pair":
            if not sys.stdout.isatty() or not sys.stdin.isatty():raise ValueError("Owner must pair using an interactive terminal; do not capture or upload QR codes")
            run(["exec","copilot","/app/railway/pair"])
        elif args.command=="doctor":
            r=doctor();print(json.dumps(r))
            return 0 if r["mcp_authenticated"] and r["whatsapp_connected"] else 2
        else:run(["stop"]);print(json.dumps({"status":"stopped","volume_deleted":False}))
        return 0
    except (ValueError,OSError,subprocess.CalledProcessError) as e:
        print(json.dumps({"status":"error","reason":str(e) if isinstance(e,ValueError) else type(e).__name__}),file=sys.stderr)
        return 1
if __name__=="__main__":sys.exit(main())
