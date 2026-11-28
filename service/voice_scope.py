"""Explicit bounded read snapshot for the voice worker; no owner credentials."""
from datetime import datetime,timezone,timedelta
from service import google_calendar_read as google
SCHEMA={"type":"object","properties":{
    "facts":{"type":"array","maxItems":12,"items":{"type":"object","properties":{"label":{"type":"string"},"text":{"type":"string"},"source":{"type":"string"},"expires_at":{"type":"string"}},"required":["label","text","source","expires_at"],"additionalProperties":False}},
    "shared_memory":{"type":"boolean"},
    "calendar":{"type":"object","properties":{"provider":{"enum":["google","icloud"]},"calendar_ids":{"type":"array","minItems":1,"maxItems":5,"items":{"type":"string"}},"start":{"type":"string"},"end":{"type":"string"}},"required":["calendar_ids","start","end"],"additionalProperties":False}},
    "additionalProperties":False}
KINDS={"calendar_create","email_send","whatsapp_send","task_create","memory_candidate","other"}
def validate(scope):
    if scope is None:return {}
    if not isinstance(scope,dict) or set(scope)-{"facts","shared_memory","calendar"}:raise ValueError("Invalid read context")
    now=datetime.now(timezone.utc)
    result={}
    if "shared_memory" in scope:
        if type(scope["shared_memory"]) is not bool:raise ValueError("Invalid memory scope")
        if scope["shared_memory"]:result["shared_memory"]=True
    if "facts" in scope:
        facts=scope["facts"]
        if not isinstance(facts,list) or len(facts)>12:raise ValueError("Too many read facts")
        safe=[]
        for fact in facts:
            if not isinstance(fact,dict) or set(fact)!={"label","text","source","expires_at"}:raise ValueError("Invalid read fact")
            if any(not isinstance(fact[k],str) or not fact[k].strip() or len(fact[k])>n for k,n in (("label",80),("text",800),("source",180))):raise ValueError("Invalid fact text")
            expiry=google.stamp(fact["expires_at"])
            if not now<expiry<=now+timedelta(days=7):raise ValueError("Fact requires a short future expiry")
            safe.append(dict(fact,expires_at=expiry.isoformat()))
        if safe:result["facts"]=safe
    if "calendar" in scope:
        c=scope["calendar"]
        if not isinstance(c,dict) or not {"calendar_ids","start","end"}<=set(c) or set(c)-{"calendar_ids","start","end","provider"}:raise ValueError("Invalid calendar scope")
        provider=c.get("provider","google")
        if provider not in ("google","icloud"):raise ValueError("Invalid calendar provider")
        ids=c["calendar_ids"]
        if not isinstance(ids,list) or not 1<=len(ids)<=5 or any(not isinstance(i,str) or not 1<=len(i)<=254 or any(ch.isspace() for ch in i) for i in ids):raise ValueError("Exact calendar IDs required")
        a,b=google.window(c["start"],c["end"])
        if b<=now or a<now-timedelta(hours=2) or b>now+timedelta(days=30):raise ValueError("Calendar scope outside permitted time horizon")
        if provider=="icloud":
            # Round outward so a fractional timestamp never disables availability
            # or excludes an overlapping occupied interval.
            a=a.replace(microsecond=0)
            if b.microsecond:b=b.replace(microsecond=0)+timedelta(seconds=1)
        result["calendar"]={"calendar_ids":list(dict.fromkeys(ids)),"start":a.isoformat(),"end":b.isoformat()}
        if provider=="icloud":result["calendar"]["provider"]="icloud"
    return result
def prepare(state,w,jid,scope):
    now=datetime.now(timezone.utc)
    snapshot={}
    if scope.get("facts"):snapshot["facts"]=[f for f in scope["facts"] if google.stamp(f["expires_at"])>now]
    if scope.get("shared_memory"):
        from service import shared_memory
        snapshot["memory"]=shared_memory.records(w,jid,"",limit=8,share_only=True)
    if scope.get("calendar"):
        snapshot["calendar"]=calendar_snapshot(state,scope["calendar"])
    return snapshot
def calendar_snapshot(state,scope):
    try:
        if scope.get("provider")=="icloud":
            from service import icloud_calendar_read
            return icloud_calendar_read.available_intervals(state,scope)
        return google.available_intervals(state,scope)
    except Exception:
        return {"status":"unavailable","must_recheck_before_booking":True}
def proposal(value):
    if not isinstance(value,dict) or set(value)-{"kind","title","details","start","end","participants"}:raise ValueError("Invalid proposal")
    if value.get("kind") not in KINDS:raise ValueError("Invalid proposal kind")
    out={"kind":value["kind"],"status":"proposed","executed":False,"requires_owner_authorization":True}
    for key,n in (("title",160),("details",800)):
        val=value.get(key,"")
        if not isinstance(val,str) or len(val)>n or (key=="title" and not val.strip()):raise ValueError("Invalid proposal text")
        out[key]=val
    if value.get("start") or value.get("end"):
        a,b=google.window(value.get("start"),value.get("end"));out.update(start=a.isoformat(),end=b.isoformat())
    if value["kind"]=="calendar_create" and "start" not in out:raise ValueError("Calendar proposal requires date and time")
    people=value.get("participants",[])
    if not isinstance(people,list) or len(people)>10 or any(not isinstance(x,str) or not x.strip() or len(x)>160 for x in people):raise ValueError("Invalid participants")
    out["participants"]=people
    return out
