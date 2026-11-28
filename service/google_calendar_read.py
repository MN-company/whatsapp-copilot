"""Owner-authorized Google Calendar free/busy ONLY. No event or mail writes."""
import base64,hashlib,hmac,json,os,secrets,threading,time
from pathlib import Path
from urllib.parse import urlencode,urlparse
from datetime import datetime,timezone,timedelta

SCOPE="https://www.googleapis.com/auth/calendar.events.freebusy"
AUTH="https://accounts.google.com/o/oauth2/v2/auth"
TOKEN="https://oauth2.googleapis.com/token"
FREEBUSY="https://www.googleapis.com/calendar/v3/freeBusy"
REDIRECT_DEFAULT=""
LOCK=threading.RLock()
PENDING={}
ACCESS={}
GENERATION=0
def cfg():
    return (os.getenv("GOOGLE_OAUTH_CLIENT_ID",""),os.getenv("GOOGLE_OAUTH_CLIENT_SECRET",""),os.getenv("GOOGLE_OAUTH_REDIRECT_URI",REDIRECT_DEFAULT))
def tokenfile(state):return Path(state)/"google-calendar-oauth.json"
def status(state):
    client,secret,redirect=cfg()
    connected=False
    try:
        saved=json.loads(tokenfile(state).read_text())
        connected=bool(client and secret and saved.get("scope")==SCOPE and saved.get("client_id")==client and saved.get("refresh_token"))
    except (OSError,ValueError,TypeError):pass
    return {"configured":bool(client and secret and redirect),"connected":connected,"scope":SCOPE,"redirect_uri":redirect,"writes":False}
def begin(state):
    global GENERATION
    client,secret,redirect=cfg()
    if not client or not secret or not redirect:return dict(status(state),status="configuration_required")
    if urlparse(redirect).scheme!="https":raise ValueError("OAuth requires HTTPS redirect")
    nonce=secrets.token_urlsafe(32)
    verifier=secrets.token_urlsafe(64)
    challenge=base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).decode().rstrip("=")
    key=hashlib.sha256(nonce.encode()).hexdigest()
    with LOCK:
        GENERATION+=1
        PENDING.clear()
        PENDING[key]=(time.time()+600,verifier,str(Path(state).resolve()),redirect,GENERATION)
    return {"status":"consent_required","authorization_url":AUTH+"?"+urlencode({"client_id":client,"redirect_uri":redirect,"response_type":"code","scope":SCOPE,"access_type":"offline","prompt":"consent","state":nonce,"code_challenge":challenge,"code_challenge_method":"S256"}),"expires_in":600,"scope":SCOPE}
def _post(url,data=None,payload=None,headers=None):
    import requests
    with requests.Session() as session:
        response=session.post(url,data=data,json=payload,headers=headers,timeout=(3,5),allow_redirects=False)
        if response.status_code!=200:raise ValueError("Google read authorization or provider unavailable")
        return response.json()
def finish(state,nonce,code):
    if not isinstance(nonce,str) or not isinstance(code,str) or not 1<=len(code)<=4096:raise ValueError("Invalid OAuth callback")
    key=hashlib.sha256(nonce.encode()).hexdigest()
    with LOCK:pending=PENDING.pop(key,None)
    if not pending or pending[0]<=time.time() or pending[2]!=str(Path(state).resolve()):raise ValueError("OAuth state invalid or expired")
    _,verifier,_,redirect,generation=pending
    client,secret,_=cfg()
    result=_post(TOKEN,data={"code":code,"client_id":client,"client_secret":secret,"redirect_uri":redirect,"grant_type":"authorization_code","code_verifier":verifier})
    if set(str(result.get("scope","")).split())!={SCOPE} or not result.get("refresh_token"):raise ValueError("Google free/busy-only consent required")
    root=Path(state);root.mkdir(mode=0o700,parents=True,exist_ok=True)
    path=tokenfile(root);tmp=root/(".google-oauth-"+secrets.token_hex(8))
    with LOCK:
        if generation!=GENERATION:raise ValueError('OAuth authorization cancelled')
        fd=os.open(tmp,os.O_CREAT|os.O_EXCL|os.O_WRONLY,0o600)
        try:
            with os.fdopen(fd,"w") as file:json.dump({"refresh_token":result["refresh_token"],"scope":SCOPE,"client_id":client},file)
            os.replace(tmp,path)
        finally:tmp.unlink(missing_ok=True)
        ACCESS.clear()
    return {"connected":True,"scope":SCOPE}
def disconnect(state):
    global GENERATION
    with LOCK:
        GENERATION+=1
        tokenfile(state).unlink(missing_ok=True)
        PENDING.clear();ACCESS.clear()
    return {"connected":False,"note":"Local credential deleted. Revoke access in Google Account if desired."}
def access(state):
    client,secret,_=cfg()
    key=str(Path(state).resolve())
    with LOCK:
        if not client or not secret or not tokenfile(state).is_file():raise ValueError("Google Calendar not connected")
        saved=json.loads(tokenfile(state).read_text())
        if saved.get("scope")!=SCOPE or saved.get("client_id")!=client:raise ValueError("Google consent must be renewed")
        prior=ACCESS.get(key)
        if prior and prior[0]>time.time()+60:return prior[1]
        result=_post(TOKEN,data={"client_id":client,"client_secret":secret,"refresh_token":saved["refresh_token"],"grant_type":"refresh_token"})
        if result.get("scope") and set(result["scope"].split())!={SCOPE}:raise ValueError("Unexpected Google scope")
        token=result.get("access_token")
        if not isinstance(token,str) or not token:raise ValueError("Google token unavailable")
        ACCESS[key]=(time.time()+min(3600,int(result.get("expires_in",300))),token)
        return token
def stamp(value):
    if not isinstance(value,str) or len(value)>40:raise ValueError("ISO timestamp with timezone required")
    dt=datetime.fromisoformat(value.replace("Z","+00:00"))
    if dt.tzinfo is None:raise ValueError("ISO timestamp with timezone required")
    return dt.astimezone(timezone.utc)
def window(start,end):
    a,b=stamp(start),stamp(end)
    if not a<b or b-a>timedelta(days=7):raise ValueError("Calendar window must be at most seven days")
    return a,b
def available_intervals(state,scope):
    a,b=window(scope["start"],scope["end"])
    ids=scope["calendar_ids"]
    token=access(state)
    result=_post(FREEBUSY,payload={"timeMin":a.isoformat(),"timeMax":b.isoformat(),"items":[{"id":i} for i in ids]},headers={"Authorization":"Bearer "+token})
    calendars=result.get("calendars",{})
    busy=[]
    for i in ids:
        row=calendars.get(i)
        if not isinstance(row,dict) or row.get("errors") or not isinstance(row.get("busy"),list):raise ValueError("A requested calendar is inaccessible")
        for interval in row["busy"]:
            start,end=stamp(interval["start"]),stamp(interval["end"])
            if end<start:raise ValueError("Invalid calendar response")
            if start<b and end>a:busy.append((max(a,start),min(b,end)))
    free=[];cursor=a
    for start,end in sorted(busy):
        if start>cursor:free.append({"start":cursor.isoformat(),"end":start.isoformat()})
        cursor=max(cursor,end)
    if cursor<b:free.append({"start":cursor.isoformat(),"end":b.isoformat()})
    return {"status":"verified_snapshot","checked_at":datetime.now(timezone.utc).isoformat(),"start":a.isoformat(),"end":b.isoformat(),"common_free":free[:96],"truncated":len(free)>96,"calendar_count":len(ids),"must_recheck_before_booking":True}
