"""Expose existing bridge operations with bounded input and a durable write journal."""
import contextlib,hashlib,json,re,sqlite3,time,uuid
from pathlib import Path
from service import bridge_client
from jsonschema import validate
S={"type":"string","minLength":1,"maxLength":256}
J={"type":"string","pattern":"^[0-9]+(?:[-:][0-9]+)?@(s\\.whatsapp\\.net|lid|g\\.us)$","maxLength":100}
B={"type":"boolean"}
UUID={"type":"string","minLength":36,"maxLength":36}
def spec(name,description,props,required,write=False):
    return {"name":name,"description":description,"inputSchema":{"type":"object","properties":props,"required":required,"additionalProperties":False},
            "annotations":{"readOnlyHint":not write,"destructiveHint":write,"idempotentHint":write,"openWorldHint":write}}
TOOLS=[
 spec("poll_results","Read locally synchronized votes for an exact WhatsApp poll. Not proof of full participation or live completeness.",{"chat_jid":J,"message_id":S},["chat_jid","message_id"]),
 spec("whatsapp_privacy","Read current WhatsApp privacy settings. Does not change them.",{},[]),
 spec("sync_status","Read synchronized message/chat counts and current bridge connection; history completeness remains unknown.",{},[]),
 spec("chat_settings_update","Only on explicit owner request: change one WhatsApp chat setting (pin/unpin, archive/unarchive, mute/unmute or disappearing timer). Stable request_id; never retry uncertain delivery.",
      {"chat_jid":J,"action":{"enum":["pin","archive","mute","disappearing"]},"enabled":B,"duration":{"enum":["forever","15m","1h","8h","1w","off","24h","7d","90d"]},"request_id":UUID},["chat_jid","action","request_id"],True),
 spec("profile_about_update","Only on explicit owner request: set WhatsApp profile About text. Stable request_id.",{"text":{"type":"string","maxLength":139},"request_id":UUID},["text","request_id"],True),
 spec("typing_indicator","Only on explicit owner request: change typing/paused indicator for exact chat; do not use as a diagnostic.",{"chat_jid":J,"state":{"enum":["typing","paused"]},"request_id":UUID},["chat_jid","state","request_id"],True),
 spec("operation_status","Read exact operation status by kind and ID. Never retry unknown outcomes. Includes Extended/native journal and calls/drafts.",{"kind":{"enum":["extended","native","send","call","draft"]},"id":S},["kind","id"]),
]
NAMES={t["name"] for t in TOOLS}
def journal(state):
    c=sqlite3.connect(Path(state)/"native-operations.db",timeout=10)
    c.execute("CREATE TABLE IF NOT EXISTS operations(id TEXT PRIMARY KEY,hash TEXT,state TEXT,result TEXT)")
    return c
def lookup(state,kind,key):
    if kind not in {"native","extended"}:raise ValueError("Invalid operation kind")
    key=str(uuid.UUID(key))
    path=Path(state)/(kind+"-operations.db")
    if not path.is_file():return {"status":"not_found","id":key,"warning":"Not proof the operation did not happen"}
    with contextlib.closing(sqlite3.connect(path.resolve().as_uri()+"?mode=ro",uri=True,timeout=3)) as c:
        row=c.execute("SELECT state,result FROM operations WHERE id=?",(key,)).fetchone()
    if not row:return {"status":"not_found","id":key,"warning":"Not proof the operation did not happen"}
    if row[0]!="completed":return {"status":"unknown_no_retry","id":key,"retry_safe":False}
    result=json.loads(row[1])
    return {"status":"recorded_error" if result.get("isError") else "recorded_result","id":key,"result":result,"retry_safe":False}
def _write(state,name,a,endpoint,payload):
    from service import outbound_control
    outbound_control.ensure(state)
    key=str(uuid.UUID(a["request_id"]))
    digest=hashlib.sha256(json.dumps([name,a],sort_keys=True).encode()).hexdigest()
    with contextlib.closing(journal(state)) as c,c:
        c.execute("BEGIN IMMEDIATE")
        row=c.execute("SELECT hash,state,result FROM operations WHERE id=?",(key,)).fetchone()
        if row:
            if row[0]!=digest:raise ValueError("request_id used for different operation")
            return json.loads(row[2]) if row[1]=="completed" else {"status":"unknown_no_retry","retry_safe":False,"request_id":key}
        c.execute("INSERT INTO operations VALUES(?,?,?,NULL)",(key,digest,"dispatching"))
    try:
        result=bridge_client.post(endpoint,payload,timeout=(3,15),request_id=key)
    except Exception:
        return {"status":"unknown_no_retry","retry_safe":False,"request_id":key}
    result=dict(result,request_id=key,status="accepted_by_bridge",retry_safe=False)
    with contextlib.closing(journal(state)) as c,c:
        c.execute("UPDATE operations SET state='completed',result=? WHERE id=?",(json.dumps(result),key))
    return result
def call(app,name,a):
    validate(a,next(t["inputSchema"] for t in TOOLS if t["name"]==name))
    if name=="operation_status":
        kind,key=a["kind"],a["id"]
        if kind in {"native","extended"}:return lookup(app.STATE,kind,key)
        if kind=="send":return app.send_status(key)
        if kind=="draft":return app.assistant.draft_status(app.db,key)
        return app.voice_manager.dispatch(app.STATE,app.copilot(),"call_result",{"call_id":key})
    if name=="sync_status":
        # Upstream reports 100% as a constant, not actual complete history.
        r=bridge_client.get("/sync-status")
        return {"message_count":r.get("message_count"),"conversation_count":r.get("conversation_count"),
                "last_sync":r.get("last_sync"),"live_connection":app.bridge_connected(),"history_complete":False}
    if name=="whatsapp_privacy":return bridge_client.get("/privacy")
    if name=="poll_results":
        import aliasdb
        w=app.copilot();jid=w.canon(a["chat_jid"])
        physical=aliasdb.message_location(jid,a["message_id"],w.messages)
        result=bridge_client.get("/poll/results",{"chat_jid":physical,"message_id":a["message_id"]})
        return dict(result,chat_jid=jid,history_complete=False)
    if name=="profile_about_update":return _write(app.STATE,name,a,"/set-about",{"text":a["text"]})
    jid=app.copilot().canon(a["chat_jid"])
    if name=="typing_indicator":return _write(app.STATE,name,a,"/typing",{"chat_jid":jid,"state":a["state"]})
    action=a["action"];payload={"chat_jid":jid}
    if action=="disappearing":
        if "enabled" in a or a.get("duration") not in {"off","24h","7d","90d"}:raise ValueError("Explicit disappearing duration required")
        payload["duration"]=a["duration"]
    else:
        if type(a.get("enabled")) is not bool:raise ValueError("Explicit enabled boolean required")
        payload[action]=a["enabled"]
        if action=="mute" and a["enabled"]:
            if a.get("duration") not in {"forever","15m","1h","8h","1w"}:raise ValueError("Explicit mute duration required")
            payload["duration"]=a["duration"]
        elif "duration" in a:raise ValueError("Unexpected duration")
    return _write(app.STATE,name,a,"/"+action,payload)
