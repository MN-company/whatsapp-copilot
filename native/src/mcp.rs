//! Native MCP candidate; capability ledger prevents falsely claiming v11 parity.
use super::{App,Send,Dial};
use axum::{Json,extract::{State,Path,OriginalUri},http::StatusCode,response::{IntoResponse,Response}};
use serde_json::{Value,json};
use std::{sync::{Arc,atomic::Ordering},collections::{HashMap,HashSet}};
use anyhow::{Result,ensure,Context};
fn catalog()->&'static Vec<Value>{static C:std::sync::OnceLock<Vec<Value>>=std::sync::OnceLock::new();C.get_or_init(||serde_json::from_str(include_str!("../mcp-catalog.json")).expect("embedded schema"))}
fn result(id:Value,v:Value)->Response{Json(json!({"jsonrpc":"2.0","id":id,"result":v})).into_response()}
fn err(id:Value,code:i64,msg:&str)->Response{Json(json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":msg}})).into_response()}
fn text_result(id:Value,v:Value,is_error:bool)->Response{result(id,json!({"content":[{"type":"text","text":v.to_string()}],"isError":is_error}))}
fn val<'a>(a:&'a Value,k:&str)->Result<&'a str>{a.get(k).and_then(Value::as_str).filter(|s|!s.is_empty()&&s.len()<=1024).context("missing or invalid string")}
fn optional<'a>(a:&'a Value,k:&str)->Result<Option<&'a str>>{match a.get(k){None|Some(Value::Null)=>Ok(None),Some(v)=>Ok(Some(v.as_str().context("invalid string")?))}}
fn int(a:&Value,k:&str,default:i32,min:i32,max:i32)->Result<i32>{let n=match a.get(k){None=>default as i64,Some(v)=>v.as_i64().context("invalid integer")?};ensure!((min as i64..=max as i64).contains(&n),"invalid range");Ok(n as i32)}
fn boolean(a:&Value,k:&str,default:bool)->Result<bool>{match a.get(k){None=>Ok(default),Some(v)=>v.as_bool().context("invalid boolean")}}
// Enforce the actual published schema, including nested fields and nullability.
fn schema_type(v:&Value,t:&str)->bool{match t{"object"=>v.is_object(),"array"=>v.is_array(),"string"=>v.is_string(),"integer"=>v.as_i64().is_some()||v.as_u64().is_some(),"boolean"=>v.is_boolean(),"null"=>v.is_null(),_=>false}}
fn schema_value(s:&Value,v:&Value,depth:usize)->Result<()>{
    ensure!(depth<=24,"schema nesting limit");
    if let Some(alts)=s["anyOf"].as_array(){ensure!(alts.iter().any(|a|schema_value(a,v,depth+1).is_ok()),"invalid union");}
    if let Some(t)=s["type"].as_str(){ensure!(schema_type(v,t),"invalid argument type");}
    if let Some(ts)=s["type"].as_array(){ensure!(ts.iter().any(|t|t.as_str().is_some_and(|t|schema_type(v,t))),"invalid argument type");}
    if let Some(e)=s["enum"].as_array(){ensure!(e.contains(v),"invalid enum");}
    if let Some(t)=v.as_str(){
        let n=t.chars().count() as u64;
        ensure!(s["minLength"].as_u64().is_none_or(|m|n>=m)&&s["maxLength"].as_u64().is_none_or(|m|n<=m),"string length");
        if s["format"]=="uuid"{ensure!(t.len()==36&&t.bytes().enumerate().all(|(i,b)|if [8,13,18,23].contains(&i){b==b'-'}else{b.is_ascii_hexdigit()}),"invalid UUID");}
        if let Some(p)=s["pattern"].as_str(){
            // The baseline has exactly one authored pattern. Fail closed if a new pattern is added.
            ensure!(p==r"^[0-9]+(?:[-:][0-9]+)?@(s\.whatsapp\.net|lid|g\.us)$","unsupported pattern");
            let (user,server)=t.split_once('@').context("invalid JID")?;
            let mut pieces=user.split(['-',':']);
            let digits=|p:&str|!p.is_empty()&&p.bytes().all(|b|b.is_ascii_digit());
            ensure!(matches!(server,"s.whatsapp.net"|"lid"|"g.us")&&pieces.next().is_some_and(digits)&&pieces.next().is_none_or(digits)&&pieces.next().is_none(),"invalid JID");
        }
    }
    if let Some(n)=v.as_f64(){ensure!(s["minimum"].as_f64().is_none_or(|m|n>=m)&&s["maximum"].as_f64().is_none_or(|m|n<=m),"number range");}
    if let Some(a)=v.as_array(){
        let n=a.len() as u64;ensure!(s["minItems"].as_u64().is_none_or(|m|n>=m)&&s["maxItems"].as_u64().is_none_or(|m|n<=m),"array length");
        if s["items"].is_object(){for item in a{schema_value(&s["items"],item,depth+1)?;}}
    }
    if let Some(o)=v.as_object(){
        if let Some(req)=s["required"].as_array(){for k in req{ensure!(o.contains_key(k.as_str().context("invalid schema")?),"missing required argument");}}
        for(k,val)in o{
            if let Some(p)=s["properties"].get(k){schema_value(p,val,depth+1)?;}
            else if s["additionalProperties"]==false{anyhow::bail!("unknown argument");}
        }
    }
    Ok(())
}
fn validate(name:&str,args:&Value)->Result<()>{
    let t=catalog().iter().find(|t|t["name"]==name).context("tool unavailable")?;
    ensure!(args.is_object(),"arguments must be object");
    schema_value(&t["inputSchema"],args,0)
}
fn status_error(s:StatusCode)->anyhow::Error{anyhow::anyhow!("operation rejected ({})",s.as_u16())}
async fn read(s:Arc<App>,name:&str,args:Value)->Result<Value>{
    validate(name,&args)?;
    if super::voice_state::plan_read(name){return super::voice_state::invoke(s,name,args).await;}
    if super::protocol::plan_read(name){return super::protocol::invoke(s,name,args).await;}
    if super::calendar::plan_read(name){return super::calendar::invoke(s,name,args).await;}
    if super::workspace::plan_read(name){return super::workspace::invoke(s,name,args).await;}
    if name=="media_search"{return super::media::invoke(s,name,args).await;}
    if super::assistant::plan_read(name){return super::assistant::invoke(s,name,args).await;}
    if super::native_ops::plan_read(name){return super::native_ops::invoke(s,name,args).await;}
    let connected=s.connected.load(Ordering::Acquire);
    match name{
        "tool_search"=>search_tools(&args,false),
        "sync_status"=>{let st=s.store.clone();let (messages,chats)=tokio::task::spawn_blocking(move||st.counts()).await??;Ok(json!({"message_count":messages,"chat_count":chats,"live_connection":connected,"history_complete":false,"history_ingest":s.store.history_status()?,"history_coverage":s.store.history_coverage()?,"group_directory":s.store.group_directory_status()?,"ingest_errors":s.ingest_errors.load(Ordering::Relaxed)}))}
        "connection_status"=>Ok(json!({"configured":true,"bridge":"native_rust","connected":connected,"qualification_only":true})),
        "copilot_runtime"=>Ok(json!({"backend_release":concat!("v",env!("CARGO_PKG_VERSION"),"-native"),"guardian":s.guardian.status(),"provider_circuits":super::provider_circuit::status(),"learning":super::learning::status(&s.store).unwrap_or_else(|_|json!({"state":"unavailable"})),"operational_logs":super::ops_log::snapshot(),"operational_history":super::ops_log::history(&s.store,8).unwrap_or(json!({"state":"unavailable"})),"efficiency":s.store.efficiency_status().unwrap_or(json!({"state":"unavailable"})),"guardian_journal":super::guardian::journal_status(&s.store).unwrap_or_else(|_|json!({"state":"unavailable"})),"system1":json!({"state":"retired","local_models_enabled":false,"routing_authority":false}),"adaptive_feedback":super::adaptive_feedback::status(),"decision_benchmark":super::adaptive_feedback::owner_outcome_report(&s.store).unwrap_or_else(|_|json!({"state":"unavailable","independent_benchmark_passed":false})),"intelligence_policy":json!({"semantic_provider":"gemini","local_learned_models_enabled":false,"deterministic_safety":"rust"}),"personal_decision":json!({"state":"retired","local_models_enabled":false,"routing_authority":false}),"decision_registry":json!({"state":"retired","local_models_enabled":false,"routing_authority":false}),"memory_consolidation":super::memory_consolidation::status(),"memory_backfill":super::memory_backfill::status(),"decision_owner_labels":super::adaptive_feedback::label_counts(&s.store).unwrap_or_else(|_|json!({"state":"unavailable"})),"system1_comparison":json!({"state":"retired","local_models_enabled":false,"routing_authority":false}),"catalog_count":catalog().len(),"catalog_expected":95,"dispatch_covered":catalog().iter().filter(|t|t["name"].as_str().is_some_and(|n|dispatch_count(n)==1)).count(),"mcp_parity":false,"live_connection":connected,"history_complete":false,"production_ready":false,"autopilot":super::autopilot::status(),"historical_style":super::style_training::status(&s.store)?,"autopilot_health":s.store.autopilot_health()?,"gemini_models":super::provider_http::model_status(&s.store),"openrouter_readiness":super::free_provider::readiness(&s.store).unwrap_or_else(|_|json!({"state":"unavailable","secrets_returned":false})),"live_queue":s.store.queue_status()?,"intent_contract_version":14,"sqlite_read_pool":s.store.read_pool_size(),"people":s.store.people_status()?,"latency":super::telemetry::status(),"push":super::push::status(&s.store),"bark":super::bark::status(&s.store),"icloud_contacts":super::contacts_icloud::status(&s.store),"global_mode":super::global_mode::status(&s.store)?,"organizer":super::organizer::status(&s.store),"legacy_workspace":s.store.legacy_workspace_report()?})),
        "voice_settings"=>{let mut v=s.store.voice_config()?;v["enabled"]=json!(v["enabled"]==true&&s.writes&&std::env::var("V12_ENABLE_GEMINI").as_deref()==Ok("1"));v["paired"]=json!(connected);v["single_session"]=json!(true);v["live_call_verified"]=json!(s.store.calls(None,100)?.iter().any(|c|c.media_connected!=0));v["incoming_auto_answer"]=super::auto_answer_status(&s);Ok(v)},
        "outbound_status"=>Ok(json!({"paused":s.store.pause()?||!s.writes,"persisted_pause":s.store.pause()?,"writes_enabled":s.writes})),
        "extended_list_messages"=>{let a=serde_json::from_value(args)?;let st=s.store.clone();Ok(tokio::task::spawn_blocking(move||st.query_messages(a)).await??)}
        "extended_list_chats"=>{if connected{super::reads::refresh_groups(&s.client,&s.store).await;}let a=serde_json::from_value(args)?;let st=s.store.clone();Ok(tokio::task::spawn_blocking(move||st.chats(a,None)).await??)}
        "extended_get_chat"=>{let jid=val(&args,"chat_jid")?.to_owned();let a=serde_json::from_value(json!({"limit":1,"include_last_message":boolean(&args,"include_last_message",true)?}))?;let st=s.store.clone();let rows=tokio::task::spawn_blocking(move||st.chats(a,Some(&jid))).await??;Ok(rows.get(0).cloned().unwrap_or(Value::Null))}
        "extended_get_message_context"=>{let id=val(&args,"message_id")?.to_owned();let chat=optional(&args,"chat_jid")?.map(str::to_owned);let b=int(&args,"before",5,0,100)?;let a=int(&args,"after",5,0,100)?;let st=s.store.clone();Ok(tokio::task::spawn_blocking(move||st.context(&id,chat.as_deref(),b,a)).await??)}
        "get_last_interaction"=>{let a=serde_json::from_value(json!({"chat_jid":val(&args,"jid")?,"limit":1}))?;let st=s.store.clone();let rows=tokio::task::spawn_blocking(move||st.query_messages(a)).await??;Ok(rows.get(0).cloned().unwrap_or(Value::Null))}
        "operation_status"=>{let id=val(&args,"id")?;if args["kind"]=="draft"{return s.store.draft_status(id,false)}let key=match val(&args,"kind")?{"extended"|"native"|"send"=>id.to_owned(),"call"=>format!("call:{id}"),"calendar"=>format!("calendar:{id}"),_=>anyhow::bail!("operation kind not migrated")};Ok(json!({"operation":s.store.dispatch(&key)?,"retry_unknown":false}))}
        "list_calls"=>Ok(json!({"calls":s.store.calls(None,int(&args,"limit",20,1,100)?)?})),
        "call_status"=>{let id=val(&args,"call_id")?;let rows=s.store.calls(Some(id),1)?;let signaling=if rows.is_empty(){Value::Null}else{s.store.dash_setting(&format!("voice_signaling:{id}"))?};Ok(json!({"call":rows.first(),"media_verified":rows.first().is_some_and(|c|c.media_connected!=0),"signaling_diagnostics":signaling}))}
        _=>anyhow::bail!("not a native read")
    }
}
fn is_plan_read(n:&str)->bool{super::voice_state::plan_read(n)||super::protocol::plan_read(n)||super::calendar::plan_read(n)||super::workspace::plan_read(n)||super::assistant::plan_read(n)||super::native_ops::plan_read(n)||matches!(n,"media_search"|"sync_status"|"connection_status"|"copilot_runtime"|"voice_settings"|"outbound_status"|"extended_list_messages"|"extended_list_chats"|"extended_get_chat"|"extended_get_message_context"|"get_last_interaction"|"operation_status"|"list_calls"|"call_status")}
fn resolve(v:Value,completed:&HashMap<String,Value>,depth:u32)->Result<Value>{
    ensure!(depth<=12,"reference nesting");
    match v{
        Value::Object(o) if o.contains_key("from_step")||o.contains_key("path")=>{
            ensure!(o.len()==2,"invalid reference");
            let id=o.get("from_step").and_then(Value::as_str).context("invalid step")?;
            let mut value=completed.get(id).context("reference not completed")?;
            ensure!(value["ambiguous"]!=true&&value["needs_disambiguation"]!=true,"ambiguous reference");
            let path=o.get("path").and_then(Value::as_array).context("invalid path")?;ensure!(path.len()<=6,"path too deep");
            for k in path{value=if let Some(key)=k.as_str(){value.get(key)}else if let Some(i)=k.as_u64(){value.get(i as usize)}else{None}.context("path unavailable")?;}
            ensure!(!value.is_object()&&!value.is_array()&&!value.is_null(),"reference must be nonnull scalar");Ok(value.clone())
        }
        Value::Object(o)=>Ok(Value::Object(o.into_iter().map(|(k,v)|Ok((k,resolve(v,completed,depth+1)?))).collect::<Result<_>>()?)),
        Value::Array(a)=>Ok(Value::Array(a.into_iter().map(|v|resolve(v,completed,depth+1)).collect::<Result<_>>()?)),
        _=>Ok(v)
    }
}
fn project(v:Value,fields:&[Value])->Value{
    if fields.is_empty(){return v}
    let guards=["ambiguous","needs_disambiguation","history_complete","live_connection","warning","status","state","has_more","page","chat_jid","media_verified","production_ready"];
    let select=|mut o:serde_json::Map<String,Value>|{o.retain(|k,_|guards.contains(&k.as_str())||fields.iter().any(|f|f.as_str()==Some(k)));Value::Object(o)};
    match v{Value::Object(o)=>select(o),Value::Array(a)=>Value::Array(a.into_iter().map(|x|match x{Value::Object(o)=>select(o),v=>v}).collect()),v=>v}
}
fn reference_ids(v:&Value,out:&mut HashSet<String>,depth:u32)->Result<()>{
    ensure!(depth<=12,"reference nesting");
    match v{
        Value::Object(o) if o.contains_key("from_step")||o.contains_key("path")=>{
            ensure!(o.len()==2&&o.get("path").is_some_and(|p|p.as_array().is_some_and(|p|p.len()<=6)),"invalid reference");
            out.insert(o.get("from_step").and_then(Value::as_str).context("invalid step")?.to_owned());
        }
        Value::Object(o)=>{for v in o.values(){reference_ids(v,out,depth+1)?;}}
        Value::Array(a)=>{for v in a{reference_ids(v,out,depth+1)?;}}
        _=>{}
    }Ok(())
}
fn plan_waves(steps:&[Value])->Result<Vec<Vec<usize>>>{
    let mut levels:HashMap<String,usize>=HashMap::new();let mut waves:Vec<Vec<usize>>=Vec::new();
    for(i,step)in steps.iter().enumerate(){
        let id=val(step,"id")?;let mut deps=HashSet::new();reference_ids(&step["arguments"],&mut deps,0)?;
        let mut level=0;for d in deps{level=level.max(levels.get(&d).context("reference must point to a prior step")?+1);}
        ensure!(levels.insert(id.to_owned(),level).is_none(),"duplicate step");
        while waves.len()<=level{waves.push(Vec::new());}waves[level].push(i);
    }
    Ok(waves)
}
async fn plan(s:Arc<App>,args:Value)->Result<Value>{
    validate("read_plan",&args)?;
    let steps=args["steps"].as_array().context("steps missing")?;
    let budget=int(&args,"max_output_bytes",32000,2000,32000)? as usize;
    ensure!((1..=12).contains(&steps.len())&&args.to_string().len()<=24000,"invalid plan");
    let mut ids=HashSet::new();
    for step in steps{
        let o=step.as_object().context("invalid step")?;ensure!(o.keys().all(|k|["id","tool","arguments","fields"].contains(&k.as_str())),"unknown step key");
        let id=val(step,"id")?;ensure!(id.len()<=32&&id.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_')&&ids.insert(id),"invalid step id");
        ensure!(is_plan_read(val(step,"tool")?)&&step["arguments"].is_object(),"non-read tool");
        if let Some(f)=step.get("fields"){let f=f.as_array().context("invalid fields")?;ensure!(f.len()<=20&&f.iter().all(|v|v.as_str().is_some_and(|s|s.len()<=80)),"invalid fields");}
    }
    let waves=plan_waves(steps)?;
    let deadline=tokio::time::Instant::now()+std::time::Duration::from_secs(35);
    let mut completed:HashMap<String,Value>=HashMap::new();let mut rows=vec![None;steps.len()];
    let mut used=256usize;let mut truncated=false;
    'execution:for wave in waves{
        for batch in wave.chunks(4){
            if tokio::time::Instant::now()>=deadline{truncated=true;break 'execution}
            let prior=&completed;
            let results=futures_util::future::join_all(batch.iter().map(|&i|{
                let s=s.clone();let step=&steps[i];
                async move{
                    let r=async{let a=resolve(step["arguments"].clone(),prior,0)?;let v=read(s,val(step,"tool")?,a).await?;ensure!(v.to_string().len()<=256000,"result too large");Ok::<Value,anyhow::Error>(v)};
                    (i,tokio::time::timeout_at(deadline,r).await)
                }
            })).await;
            for(i,result)in results{
                let step=&steps[i];let id=val(step,"id")?;let tool=val(step,"tool")?;
                let(mut row,mut saved)=match result{
                    Ok(Ok(v))=>{let p=project(v.clone(),step["fields"].as_array().map(Vec::as_slice).unwrap_or(&[]));(json!({"id":id,"tool":tool,"ok":true,"data":p}),Some(v))},
                    _=>(json!({"id":id,"tool":tool,"ok":false,"error":"READ_FAILED_OR_INVALID_REFERENCE"}),None)
                };
                if used+row.to_string().len()+1>budget-250{row=json!({"id":id,"tool":tool,"ok":false,"error":"OUTPUT_BUDGET_EXCEEDED"});saved=None;truncated=true;}
                let size=row.to_string().len()+1;
                if used+size>budget-250{truncated=true;break 'execution}
                used+=size;if let Some(v)=saved{completed.insert(id.to_owned(),v);}rows[i]=Some(row);
            }
        }
    }
    let rows=rows.into_iter().flatten().collect::<Vec<_>>();
    Ok(json!({"requested_steps":steps.len(),"returned_steps":rows.len(),"results":rows,"truncated":truncated,"writes_performed":false,"snapshot_atomic":false,"parallelism_limit":4}))
}
#[cfg(test)]mod v13_plan_tests{use super::*;
#[test]fn dependency_waves_and_forward_reference_rejection(){
 let steps=json!([{"id":"a","arguments":{}},{"id":"b","arguments":{"jid":{"from_step":"a","path":["id"]}}},{"id":"c","arguments":{}},{"id":"d","arguments":{"nested":[{"from_step":"b","path":[0]}]}}]);
 assert_eq!(plan_waves(steps.as_array().unwrap()).unwrap(),vec![vec![0,2],vec![1],vec![3]]);
 let bad=json!([{"id":"a","arguments":{"jid":{"from_step":"b","path":["id"]}}},{"id":"b","arguments":{}}]);assert!(plan_waves(bad.as_array().unwrap()).is_err());
}
}

fn dispatch_count(name:&str)->usize{
    [
        super::voice_state::handles(name),super::protocol::handles(name),super::documents::handles(name),
        super::calendar::handles(name),super::workspace::handles(name),super::assistant::handles(name),
        super::native_ops::handles(name),super::media::handles(name),
        matches!(name,"simulate_bea"|"read_plan"|"set_outbound_pause"|"extended_send_message"|"start_call"|"end_call"|"tool_search"|"sync_status"|"connection_status"|"copilot_runtime"|"voice_settings"|"outbound_status"|"extended_list_messages"|"extended_list_chats"|"extended_get_chat"|"extended_get_message_context"|"get_last_interaction"|"operation_status"|"list_calls"|"call_status")
    ].into_iter().filter(|v|*v).count()
}
pub(crate) async fn invoke(s:Arc<App>,name:&str,args:Value)->Result<Value>{
    validate(name,&args)?;
    if super::voice_state::handles(name){return super::voice_state::invoke(s,name,args).await;}
    if super::protocol::handles(name){return super::protocol::invoke(s,name,args).await;}
    if super::documents::handles(name){return super::documents::invoke(s,name,args).await;}
    if super::calendar::handles(name){return super::calendar::invoke(s,name,args).await;}
    if super::workspace::handles(name){return super::workspace::invoke(s,name,args).await;}
    if super::assistant::handles(name){return super::assistant::invoke(s,name,args).await;}
    if super::native_ops::handles(name){return super::native_ops::invoke(s,name,args).await;}
    if super::media::handles(name){return super::media::invoke(s,name,args).await;}
    match name{
        "simulate_bea"=>super::autopilot::simulate(&s,&args).await,
        "read_plan"=>plan(s,args).await,
        "set_outbound_pause"=>{let paused=boolean(&args,"paused",true)?;s.store.set_pause(paused)?;Ok(json!({"paused":paused||!s.writes,"persisted_pause":paused,"writes_enabled":s.writes}))}
        "extended_send_message"=>{
            let mentioned_jids:Option<Vec<String>>=serde_json::from_value(args["mentioned_jids"].clone())?;
            let quoted_message_id=optional(&args,"quoted_message_id")?.map(str::to_owned);
            let resolved=super::assistant::resolve(&s,val(&args,"recipient")?).await?;
            if resolved["ambiguous"]==true{return Ok(json!({"status":"recipient_unresolved","candidates":resolved["candidates"],"recommended_contact":resolved["recommended_contact"],"requires_owner_selection":true,"messages_sent":0}));}
            let q=Send{recipient:resolved["chat_jid"].as_str().context("missing recipient")?.into(),text:val(&args,"message")?.into(),request_id:val(&args,"request_id")?.into(),mentioned_jids,quoted_message_id};
            let Json(v)=super::send(State(s),Json(q)).await.map_err(status_error)?;Ok(v)
        }
        "start_call"=>{
            let duration=int(&args,"max_duration_seconds",180,15,600)?;
            let raw=val(&args,"recipient")?.trim();
            let recipient=if let Some(phone)=super::normalize_recipient(raw).ok().filter(|j|j.ends_with("@s.whatsapp.net")&&j.split('@').next().is_some_and(|p|!p.is_empty()&&p.bytes().all(|b|b.is_ascii_digit()))){phone}else{
                ensure!(!raw.contains('@')&&raw.len()<=128,"invalid call recipient");
                let r=super::native_ops::invoke(s.clone(),"resolve_contact",json!({"query":raw,"limit":20})).await?;
                let mut candidates=Vec::new();
                for row in r["contacts"].as_array().into_iter().flatten(){
                    if let Some(phone)=row["preferred_call_jid"].as_str(){let mut candidate=row.clone();candidate["chat_jid"]=json!(phone);candidates.push(candidate);}
                }
                if r["ambiguous"]==false&&r["identity_verified"]==true&&candidates.len()==1{
                    candidates[0]["chat_jid"].as_str().context("missing verified phone")?.to_owned()
                }else{return Ok(json!({"status":"recipient_unresolved","candidates":candidates,"ambiguous":r["ambiguous"],"calls_started":false,"requires_owner_selection":true,"recommended_contact":r["recommended_contact"],"has_more":r["has_more"]}))}
            };
            let q=Dial{recipient,objective:Some(val(&args,"objective")?.into()),request_id:val(&args,"request_id")?.into(),max_duration_seconds:Some(duration as u64),read_context:args.get("read_context").cloned().filter(|v|!v.is_null())};
            let Json(v)=super::dial(State(s),Json(q)).await.map_err(status_error)?;Ok(v)
        }
        "end_call"=>{let Json(v)=super::end(State(s),Path(val(&args,"call_id")?.into())).await.map_err(status_error)?;Ok(v)}
        _=>read(s,name,args).await
    }
}
pub async fn handle(State(s):State<Arc<App>>,OriginalUri(uri):OriginalUri,Json(q):Json<Value>)->Response{
    let _measure=super::telemetry::Measure::new(&super::telemetry::MCP);
    let adaptive=matches!(uri.path(),"/mcp/adaptive"|"/mcp/adaptive/")||(std::env::var("V13_ADAPTIVE_DEFAULT").as_deref()==Ok("1")&&matches!(uri.path(),"/mcp"|"/mcp/"));
    let id=q.get("id").cloned().unwrap_or(Value::Null);
    if q.get("jsonrpc").and_then(Value::as_str)!=Some("2.0"){return err(id,-32600,"Invalid request")}
    let Some(method)=q.get("method").and_then(Value::as_str)else{return err(id,-32600,"Invalid request")};
    if q.get("id").is_none(){return StatusCode::ACCEPTED.into_response()}
    let p=q.get("params").cloned().unwrap_or_else(||json!({}));
    match method{
        "initialize"=>{let requested=p["protocolVersion"].as_str().unwrap_or("");let version=if ["2025-03-26","2025-06-18","2025-11-25"].contains(&requested){requested}else{"2025-11-25"};result(id,json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"wacopilot-native","version":env!("CARGO_PKG_VERSION")}}))}
        "ping"=>result(id,json!({})),
        "tools/list"=>if adaptive{result(id,json!({"tools":adaptive_catalog()}))}else{result(id,json!({"tools":catalog()}))},
        "tools/call"=>{let requested=p["name"].as_str().unwrap_or("");let mut args=p.get("arguments").cloned().unwrap_or_else(||json!({}));
            let indirect;
            let name=if requested=="call_tool"{
                if !adaptive||!args.is_object()||args.as_object().is_some_and(|o|o.len()!=2)||!args["arguments"].is_object(){return err(id,-32602,"Invalid adaptive invocation")}
                indirect=args["name"].as_str().unwrap_or("").to_owned();args=args["arguments"].clone();indirect.as_str()
            }else{requested};
            if adaptive&&peripheral(name){return err(id,-32602,"Outside adaptive product scope; legacy full endpoint only")}
            if adaptive&&name=="read_plan"&&args["steps"].as_array().is_some_and(|steps|steps.iter().any(|step|step["tool"].as_str().is_some_and(peripheral))){return err(id,-32602,"Outside adaptive product scope")}
            if adaptive&&name=="tool_search"{if validate(name,&args).is_err(){return err(id,-32602,"Invalid arguments")}return match search_tools(&args,true){Ok(v)=>text_result(id,v,false),Err(_)=>err(id,-32602,"Invalid search")};}
            if name=="download_media"{return match validate(name,&args){Ok(())=>match super::media::download(&s,&args).await{Ok(v)=>result(id,v),Err(_)=>text_result(id,json!({"error":"MEDIA_UNAVAILABLE"}),true)},Err(_)=>err(id,-32602,"Invalid arguments")}};
            if validate(name,&args).is_err(){return err(id,-32602,"Invalid arguments")}
            match invoke(s.clone(),name,args).await{Ok(v)=>text_result(id,v,false),Err(e)=>{if name=="start_call"{let status=e.to_string();let code=match status.as_str(){"operation rejected (400)"=>"CALL_INVALID_ARGUMENT","operation rejected (403)"=>"CALL_NOT_ALLOWED","operation rejected (409)"=>"CALL_CONFLICT","operation rejected (429)"=>"CALL_PROVIDER_LIMIT","operation rejected (502)"=>"CALL_UPSTREAM_FAILURE","operation rejected (503)"=>"CALL_WHATSAPP_UNAVAILABLE","operation rejected (504)"=>"CALL_UPSTREAM_TIMEOUT",_=>"CALL_FAILED"};return text_result(id,json!({"error":code,"retry_unknown":false,"qualification_only":true}),true)}text_result(id,json!({"error":"OPERATION_FAILED_OR_UNSUPPORTED","retry_unknown":false,"qualification_only":true}),true)}}}
        _=>err(id,-32601,"Method not found")
    }
}

fn search_tools(args:&Value,adaptive:bool)->Result<Value>{
            let query=val(&args,"query")?.trim();ensure!(query.len()<=160,"query too long");let limit=int(&args,"limit",5,1,8)? as usize;
            if matches!(query.to_lowercase().as_str(),"*"|"all"|"catalog"|"tutti"|"catalogo"){let visible=catalog().iter().filter(|t|!adaptive||!t["name"].as_str().is_some_and(peripheral)).cloned().collect::<Vec<_>>();return Ok(json!({"tools":super::tool_router::browse(&visible),"matches":visible.len(),"browse":true,"hint":"Use exact tool name to retrieve full input schema."}))}
            let mut rows=super::tool_router::search(catalog(),query,catalog().len());if adaptive{rows.retain(|t|!t["name"].as_str().is_some_and(peripheral));}let matches=rows.len();rows.truncate(limit);
            for t in &mut rows{let supported=t["name"].as_str().is_some_and(is_plan_read);t["read_plan_supported"]=json!(supported);}
            Ok(json!({"tools":rows,"matches":matches,"has_more":matches>limit,"hint":"If none fit, use query '*' to browse the full catalog, then search the exact name."}))

}
fn peripheral(n:&str)->bool{matches!(n,"profile_about_update"|"typing_indicator"|"extended_set_presence"|"extended_subscribe_presence"|"extended_manage_newsletter"|"google_calendar_status"|"google_calendar_connect"|"google_calendar_disconnect")}
fn adaptive_catalog()->Vec<Value>{
    let core=["simulate_bea","tool_search","read_plan","copilot_runtime","assistant_guide","assistant_inbox","reply_context","extended_list_messages","extended_list_chats","resolve_contact","extended_send_message","send_reply","prepare_reply","send_draft","start_call","call_status","copilot_records","copilot_save","memory_retrieve","conversation_settings","update_conversation_settings","extended_send_file","set_outbound_pause"];
    let mut list=catalog().iter().filter(|t|t["name"].as_str().is_some_and(|n|core.contains(&n))).cloned().collect::<Vec<_>>();
    list.push(json!({"name":"call_tool","description":"Execute an exact native tool discovered via tool_search. Use its original arguments, permissions, idempotency and confirmation requirements; never retry uncertain writes. Does not grant new permissions.","inputSchema":{"type":"object","properties":{"name":{"type":"string","maxLength":80},"arguments":{"type":"object"}},"required":["name","arguments"],"additionalProperties":false},"annotations":{"readOnlyHint":false,"destructiveHint":true,"idempotentHint":false,"openWorldHint":true}}));
    list
}
#[cfg(test)]mod adaptive_tests{use super::*;
#[test]fn adaptive_preserves_full_library(){let a=adaptive_catalog();assert!(a.len()<30);assert_eq!(catalog().len(),95);assert!(a.iter().any(|t|t["name"]=="call_tool"));assert!(a.iter().any(|t|t["name"]=="set_outbound_pause"));assert!(validate("call_tool",&json!({})).is_err());assert!(serde_json::to_string(&a).unwrap().len()<serde_json::to_string(catalog()).unwrap().len()/2);}
#[test]fn italian_and_english_routing(){
 let cases=[("trova messaggi vocali di ieri","media_search"),("chi è questa persona","resolve_contact"),("leggi le ultime conversazioni","extended_list_chats"),("prepara una risposta senza inviarla","prepare_reply"),("annulla la bozza","cancel_draft"),("riaggancia","end_call"),("resoconto della telefonata","call_result"),("sospendi le risposte automatiche a tutti","set_outbound_pause"),("memorizza questo fatto","copilot_save"),("cerca uno sticker sarcastico","copilot_records"),("controlla il backup","backup_status"),("leggi questo PDF","document_extract"),("metti un cuore al messaggio","extended_send_reaction"),("leggi i risultati del sondaggio","poll_results"),("Search voice notes","media_search"),("Check backup status","backup_status"),("Retrieve stored memories","memory_retrieve")];
 let hits=cases.iter().filter(|(q,n)|super::super::tool_router::search(catalog(),q,8).iter().any(|v|v["name"]==*n)).count();
 eprintln!("v13_router_curated_recall_at_8={}/{}",hits,cases.len());assert!(hits>=15,"retrieval regression");
 for t in catalog(){let n=t["name"].as_str().unwrap();assert_eq!(super::super::tool_router::search(catalog(),n,1)[0]["name"],n);}
}
}

#[cfg(test)]mod tests{use super::*;
#[test]fn honest_catalog(){let c=catalog();assert_eq!(c.len(),95);for t in c{let n=t["name"].as_str().unwrap();if is_plan_read(n){assert_eq!(t["annotations"]["readOnlyHint"],true)}}}
#[test]fn nested_contracts(){
    assert!(validate("update_voice_settings",&json!({"changes":{"enabled":"true"}})).is_err());
    assert!(validate("update_voice_settings",&json!({"changes":{"max_seconds":601}})).is_err());
    assert!(validate("update_voice_settings",&json!({"changes":{"unrecognized":true}})).is_err());
    assert!(validate("update_voice_settings",&json!({"changes":{"enabled":false,"max_seconds":60}})).is_ok());
    assert!(validate("assistant_inbox",&json!({"filter":"anything"})).is_err());
    assert!(validate("poll_results",&json!({"chat_jid":"a@g.us","message_id":"x"})).is_err());
    assert!(validate("poll_results",&json!({"chat_jid":"123-456@g.us","message_id":"x"})).is_ok());
    assert!(validate("extended_send_message",&json!({"recipient":"1","message":"hi","request_id":"bad"})).is_err());
    assert!(validate("extended_send_message",&json!({"recipient":"1","message":"hi","request_id":"12345678-1234-1234-1234-123456789abc","mentioned_jids":null})).is_ok());
    assert!(validate("copilot_save",&json!({"kind":"memory","data":{"text":"a","custom":true}})).is_ok());
    assert!(validate("read_plan",&json!({"steps":[{"id":"a","tool":"connection_status","arguments":{}}]})).is_ok());
}
#[test]fn reference_guards(){let c=HashMap::from([("a".into(),json!({"id":"x","history_complete":false})),("b".into(),json!({"ambiguous":true,"id":"y"}))]);assert_eq!(resolve(json!({"from_step":"a","path":["id"]}),&c,0).unwrap(),"x");assert!(resolve(json!({"from_step":"b","path":["id"]}),&c,0).is_err());assert!(resolve(json!({"from_step":"a","path":[]}),&c,0).is_err());assert!(!is_plan_read("extended_send_message"));assert!(!is_plan_read("set_outbound_pause"));}
}

#[cfg(test)]mod full_contract_tests{
    use super::*;
    #[test]fn exact_public_catalog(){
        let expected:std::collections::BTreeSet<String>=serde_json::from_str::<Vec<String>>(include_str!("../compat-catalog-names.json")).unwrap().into_iter().collect();
        let actual:std::collections::BTreeSet<String>=catalog().iter().map(|t|t["name"].as_str().unwrap().to_owned()).collect();
        assert_eq!(actual,expected);assert_eq!(actual.len(),95);
        for t in catalog(){let schema=&t["inputSchema"];assert_eq!(schema["type"],"object");if let Some(required)=schema["required"].as_array(){for k in required{assert!(schema["properties"].get(k.as_str().unwrap()).is_some(),"invalid required property");}}}
    }
    #[test]fn bounded_read_fixture_benchmark(){
        use crate::store::{Store,Message};
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        for i in 0..10_000{st.ingest(Message{chat:format!("{}@s.whatsapp.net",1000+i%100),id:format!("m{i}"),sender:format!("{}@s.whatsapp.net",1000+i%100),timestamp:(1796076000000i64+i*1000).to_string(),own:0,text:"synthetic fixture message".into()}).unwrap();}
        assert_eq!(st.counts().unwrap(),(10_000,100));
        let mut times=Vec::new();
        for i in 0..1000{let start=std::time::Instant::now();let jid=format!("{}@s.whatsapp.net",1000+i%100);let rows=st.query_messages(serde_json::from_value(json!({"chat_jid":jid,"limit":20})).unwrap()).unwrap();assert_eq!(rows.as_array().unwrap().len(),20);times.push(start.elapsed().as_micros());}
        times.sort_unstable();eprintln!("v12_benchmark fixture_messages=10000 chats=100 iterations=1000 p50_us={} p95_us={} max_us={}",times[499],times[949],times[999]);
    }
}

#[cfg(test)]mod every_schema_fixture{
    use super::*;
    fn sample(schema:&Value)->Value{
        if let Some(e)=schema["enum"].as_array(){return e.first().cloned().unwrap_or(Value::Null)}
        if let Some(e)=schema["anyOf"].as_array(){if let Some(s)=e.iter().find(|s|s["type"]!="null"){return sample(s)}}
        let typ=schema["type"].as_str().or_else(||schema["type"].as_array().and_then(|a|a.iter().find_map(|x|x.as_str().filter(|t|*t!="null"))));
        match typ{
            Some("object")|None if schema["properties"].is_object()||typ==Some("object")=>{
                let mut out=serde_json::Map::new();for k in schema["required"].as_array().into_iter().flatten(){let k=k.as_str().unwrap();out.insert(k.into(),sample(&schema["properties"][k]));}Value::Object(out)
            }
            Some("array")=>{let n=schema["minItems"].as_u64().unwrap_or(1).min(100);json!((0..n).map(|_|sample(&schema["items"])).collect::<Vec<_>>())}
            Some("integer")=>json!(schema["minimum"].as_i64().unwrap_or(1)),
            Some("number")=>json!(schema["minimum"].as_f64().unwrap_or(1.0)),
            Some("boolean")=>json!(false),
            Some("null")=>Value::Null,
            Some("string")=>{if schema["format"]=="uuid"{json!("12345678-1234-1234-1234-123456789abc")}else if schema["pattern"].is_string(){json!("123@s.whatsapp.net")}else{let n=schema["minLength"].as_u64().unwrap_or(1).max(1).min(1000)as usize;json!("x".repeat(n))}}
            _=>json!({})
        }
    }
    #[test]fn positive_and_negative_contract_for_every_tool(){
        let tools=catalog();assert_eq!(tools.len(),95);
        for t in tools{
            let name=t["name"].as_str().unwrap();let s=&t["inputSchema"];let good=sample(s);
            assert!(validate(name,&good).is_ok(),"valid schema fixture failed: {name} {good}");
            assert!(validate(name,&Value::Null).is_err(),"nonobject accepted: {name}");
            for key in s["required"].as_array().into_iter().flatten(){
                let key=key.as_str().unwrap();let mut bad=good.clone();bad.as_object_mut().unwrap().remove(key);
                assert!(validate(name,&bad).is_err(),"required argument accepted absent: {name}/{key}");
            }
            eprintln!("qualification_schema {name} ok");
        }
    }
}

#[cfg(test)]mod dispatch_coverage_tests{use super::*;
#[test]fn every_catalog_tool_has_one_native_dispatch_route(){
    for t in catalog(){let n=t["name"].as_str().unwrap();assert_eq!(dispatch_count(n),1,"missing or duplicate dispatch route: {n}");}
}}

#[cfg(test)]mod scope_tests{use super::*;
#[test]fn adaptive_discovery_excludes_legacy_only(){
 let r=search_tools(&json!({"query":"*"}),true).unwrap();
 let tools=r["tools"].as_array().unwrap();assert_eq!(tools.len(),87);assert!(tools.iter().all(|t|!t["name"].as_str().is_some_and(peripheral)));
 assert_eq!(search_tools(&json!({"query":"*"}),false).unwrap()["matches"],95);
}}

#[cfg(test)]mod attachment_annotations{use super::*;#[test]fn exact_account_scoped_media_read(){let t=catalog().iter().find(|t|t["name"]=="download_media").unwrap();assert_eq!(t["annotations"],json!({"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true,"openWorldHint":false}));assert!(validate("download_media",&json!({"chat_jid":"123@s.whatsapp.net","message_id":"x"})).is_ok());assert!(validate("download_media",&json!({"chat_jid":"123@s.whatsapp.net","message_id":"x","url":"https://example.test"})).is_err());}}

#[cfg(test)]mod simulator_contract_tests{use super::*;#[test]fn simulator_is_isolated_from_read_plans(){assert_eq!(dispatch_count("simulate_bea"),1);assert!(!is_plan_read("simulate_bea"));assert!(validate("simulate_bea",&json!({"turns":[{"role":"contact","text":"Ciao"}]})).is_ok());assert!(validate("simulate_bea",&json!({"turns":[{"role":"contact","text":"Ciao","jid":"123@lid"}]})).is_err());assert!(validate("simulate_bea",&json!({"turns":[]})).is_err());}}
