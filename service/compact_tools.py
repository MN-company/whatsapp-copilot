"""Bounded declarative programmatic reads. No eval, shell, network or write dispatch.
Keep full direct MCP contracts for sensitive operations and legacy clients.
"""
import asyncio,json,re,time
from jsonschema import validate

READS=frozenset({
 "resolve_contact","reply_context","conversation_context","assistant_inbox",
 "extended_list_chats","extended_get_chat","extended_list_messages",
 "extended_get_message_context","extended_get_direct_chat_by_contact",
 "extended_get_contact_context","get_contact_chats","get_last_interaction",
 "extended_list_all_contacts","extended_get_group_info","extended_get_blocklist",
 "copilot_records","memory_retrieve","memory_history","knowledge_neighbors","project_context",
 "conversation_settings","connection_status","receive_status","copilot_runtime","system_diagnostics","reply_event_log",
 "call_status","call_result","list_calls","voice_settings","voice_diagnostics","backup_status","outbound_status","icloud_calendar_status","google_calendar_status",
 "poll_results","whatsapp_privacy","sync_status","operation_status","list_pending_actions","action_history",
 "search_documents","media_search"
})
MAX_STEPS=12
MAX_BYTES=32000
IDENT=re.compile(r"^[A-Za-z][A-Za-z0-9_]{0,31}$")
# Always preserve ambiguity and freshness evidence when projecting responses.
GUARDS={"needs_disambiguation","ambiguous","candidates","suggestions","history_complete",
        "live_connection","sync","index_sync","warning","status","state","has_more","page",
        "chat_jid","context_fingerprint","suggested_reply_to","sent","executed","requires_owner_authorization"}
def _bytes(v):return len(json.dumps(v,ensure_ascii=False,separators=(",",":"),default=str).encode("utf-8"))
def catalog(app):
    s={"type":"string"}
    return [
      app.tool("tool_search","Discover actual MCP tool schemas by name, category or purpose. Use before unfamiliar operations. Search returns only matching schemas; does not execute tools.",
        {"query":{"type":"string","maxLength":160},"limit":{"type":"integer","minimum":1,"maximum":8}},["query"]),
      app.tool("read_plan","Run up to 12 bounded READ-ONLY WhatsApp/voice/memory lookups in one call. Discover tool schemas with tool_search. Each step has id, tool, arguments and optional fields projection. Reference prior unambiguous results using a single object with from_step and path (array of keys or integer indices). No writes, AI inference, downloads, arbitrary code or external URLs. Results explicitly report truncation and errors.",
        {"steps":{"type":"array","minItems":1,"maxItems":MAX_STEPS,"items":{"type":"object","properties":{
           "id":s,"tool":s,"arguments":{"type":"object"},"fields":{"type":"array","maxItems":20,"items":s}},
           "required":["id","tool","arguments"],"additionalProperties":False}},
         "max_output_bytes":{"type":"integer","minimum":2000,"maximum":MAX_BYTES}},["steps"])
    ]
def search(entries,query,limit=5):
    if not isinstance(query,str) or not query.strip() or len(query)>160 or type(limit) is not int or not 1<=limit<=8:
        raise ValueError("Invalid tool search")
    terms=set(re.findall(r"[^\W_]+",query.casefold()))
    scored=[]
    for t in entries:
        name=t["name"];hay=(name.replace("_"," ")+" "+t.get("description","")).casefold()
        score=sum(4 if term in name.casefold() else 1 for term in terms if term in hay)
        if query.casefold()==name.casefold():score+=100
        if score:
            scored.append((score,name,{"name":name,"description":t.get("description",""),
             "inputSchema":t["inputSchema"],"annotations":t.get("annotations",{}),
             "read_plan_supported":name in READS}))
    selected=[x[2] for x in sorted(scored,key=lambda x:(-x[0],x[1]))[:limit]]
    return {"tools":selected,"matches":len(scored),"has_more":len(scored)>limit}
def compact_catalog(entries):
    # Direct writes keep separate annotations and consent. Read-only tools
    # supported by read_plan can be discovered on demand. No capabilities lost.
    core={"tool_search","read_plan","reply_context","resolve_contact","connection_status",
          "download_media","interpret_media","call_result","operation_status","assistant_inbox"}
    return [t for t in entries if t["name"] in core or t["name"] not in READS]
def _resolve(value,completed,depth=0):
    if depth>12:raise ValueError("Reference nesting too deep")
    if isinstance(value,dict):
        if "from_step" in value or "path" in value:
            if set(value)!={"from_step","path"} or not isinstance(value["from_step"],str) or not isinstance(value["path"],list) or len(value["path"])>6:
                raise ValueError("Invalid step reference")
            prior=completed.get(value["from_step"])
            if prior is None:raise ValueError("Reference must point to a successful earlier step")
            if isinstance(prior,dict) and (prior.get("ambiguous") or prior.get("needs_disambiguation")):
                raise ValueError("Ambiguous result requires owner clarification")
            for key in value["path"]:
                if isinstance(prior,list) and type(key) is int and 0<=key<len(prior):prior=prior[key]
                elif isinstance(prior,dict) and isinstance(key,str) and key in prior:prior=prior[key]
                else:raise ValueError("Invalid reference path")
            if not isinstance(prior,(str,int,float,bool,type(None))):raise ValueError("Reference must select one scalar")
            return prior
        return {k:_resolve(v,completed,depth+1) for k,v in value.items()}
    if isinstance(value,list):return [_resolve(v,completed,depth+1) for v in value]
    return value
def _project(value,fields):
    if not fields:return value
    allowed=set(fields)|GUARDS
    if isinstance(value,dict):
        return {k:v for k,v in value.items() if k in allowed}
    if isinstance(value,list):
        return [{k:v for k,v in item.items() if k in allowed} if isinstance(item,dict) else item for item in value]
    return value
def _decode(result):
    if result.get("isError"):raise ValueError("Read operation failed")
    items=result.get("content",[])
    if len(items)!=1 or items[0].get("type")!="text":raise ValueError("Non-text result requires direct tool")
    return json.loads(items[0]["text"])
async def execute(app,steps,max_output_bytes=MAX_BYTES):
    if not isinstance(steps,list) or not 1<=len(steps)<=MAX_STEPS or type(max_output_bytes) is not int or not 2000<=max_output_bytes<=MAX_BYTES or _bytes(steps)>24000:
        raise ValueError("Invalid read plan")
    entries={t["name"]:t for t in await app.tools()}
    seen=set()
    # Preflight entire plan before executing any operation.
    for step in steps:
        if not isinstance(step,dict) or set(step)-{"id","tool","arguments","fields"}:raise ValueError("Invalid read step")
        ident=step.get("id");name=step.get("tool");args=step.get("arguments");fields=step.get("fields",[])
        if not isinstance(ident,str) or not IDENT.fullmatch(ident) or ident in seen:raise ValueError("Invalid step ID")
        seen.add(ident)
        if not isinstance(name,str) or name not in READS or name not in entries or not entries[name].get("annotations",{}).get("readOnlyHint"):raise ValueError("Tool not permitted in read plan")
        if not isinstance(args,dict) or not isinstance(fields,list) or len(fields)>20 or any(not isinstance(x,str) or len(x)>80 for x in fields):raise ValueError("Invalid read step fields")
    completed={};results=[];truncated=False;deadline=time.monotonic()+35
    for step in steps:
        ident=step["id"];name=step["tool"]
        if time.monotonic()>=deadline:
            truncated=True;break
        try:
            args=_resolve(step["arguments"],completed)
            validate(args,entries[name]["inputSchema"])
            async with asyncio.timeout(max(.1,min(12,deadline-time.monotonic()))):
                response=await app.dispatch({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})
            value=_decode(response["result"])
            # Bound memory before keeping a full dependency result.
            if _bytes(value)>256000:raise ValueError("Result too large; request a smaller page")
            row={"id":ident,"tool":name,"ok":True,"data":_project(value,step.get("fields",[]))}
        except Exception as e:
            row={"id":ident,"tool":name,"ok":False,"error":"READ_FAILED_OR_INVALID_REFERENCE","detail":type(e).__name__}
        if _bytes(results+[row])>max_output_bytes-500:
            row={"id":ident,"tool":name,"ok":False,"error":"OUTPUT_BUDGET_EXCEEDED","hint":"Request smaller limits or more selective fields."}
            truncated=True
        if row.get('ok'):completed[ident]=value
        results.append(row)
        if _bytes(results)>max_output_bytes-250:
            results.pop();truncated=True;break
    return {"results":results,"requested_steps":len(steps),"returned_steps":len(results),"truncated":truncated,
            "writes_performed":False,"snapshot_atomic":False}
