//! Isolated v12 qualification daemon. No automatic messages or call answering.
mod store;
mod gemini;
mod operator;
mod dashboard;
mod push;
mod semantic;
mod stickers;
mod transcript;
mod mcp;
mod tool_router;
mod reads;
mod native_ops;
mod import;
mod media;
mod assistant;
mod workspace;
mod calendar;
mod documents;
mod protocol;
mod voice_state;
mod backup;
mod external_backup;
mod autopilot;
mod learning;
mod agent;
mod insights;
mod organizer;
mod history;
mod client_api;
mod policy_window;
use anyhow::{Context,Result};
use axum::{Router,Json,body::Bytes,extract::{State,Path,Query,Request},http::{StatusCode,header},middleware::{self,Next},response::{IntoResponse,Response},routing::{get,post}};
use fs2::FileExt;
use serde::Deserialize;
use serde_json::{json,Value};
use std::{collections::HashMap,fs::{self,OpenOptions},os::unix::fs::{OpenOptionsExt,PermissionsExt},path::PathBuf,sync::{Arc,Mutex,atomic::{AtomicBool,AtomicU64,Ordering}},time::{Duration,Instant}};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex as AsyncMutex;
use whatsapp_rust::{prelude::*,async_channel,voip::CallHandle,wacore::types::call::{IncomingCall,CallAction}};
use store::{Store,Message};

type ApiResult<T> = std::result::Result<T,StatusCode>;
type Qr = Arc<Mutex<Option<(String,Instant)>>>;
type Offers = Arc<Mutex<HashMap<String,(IncomingCall,Instant)>>>;
struct Call {
    id:String, handle:Arc<CallHandle>, ai:bool,
    input:async_channel::Sender<Vec<i16>>,
    output:async_channel::Receiver<Vec<i16>>,
}
struct App {
    root:PathBuf,
    calendar:calendar::Calendar,
    token:String, mcp_token:String, client:Arc<Client>, connected:Arc<AtomicBool>, qr:Qr,
    store:Arc<Store>, offers:Offers, call:AsyncMutex<Option<Call>>,
    writes:bool, ingest_errors:Arc<AtomicU64>, client_running:AtomicBool,
}
struct Observer { connected:Arc<AtomicBool>, qr:Qr, offers:Offers, store:Arc<Store>, live_ready:AtomicBool, jobs:tokio::sync::mpsc::Sender<autopilot::Job>, self_jobs:tokio::sync::mpsc::Sender<organizer::SelfJob>, history_jobs:tokio::sync::mpsc::Sender<history::Job>, client:Arc<Client>, errors:Arc<AtomicU64> }
impl EventHandler for Observer {
    fn handle_event(&self,event:Arc<Event>) {
        match &*event {
            Event::Connected(_) => { println!("v13: WhatsApp connected"); autopilot::transition_ready(&self.live_ready,autopilot::ReadinessEvent::Connected); self.connected.store(true,Ordering::Release); if let Ok(mut q)=self.qr.lock(){*q=None;} }
            Event::Disconnected(_) | Event::LoggedOut(_) => {
                println!("v13: WhatsApp disconnected"); autopilot::transition_ready(&self.live_ready,autopilot::ReadinessEvent::Interrupted);self.connected.store(false,Ordering::Release);
                if let Ok(mut q)=self.qr.lock(){*q=None;}
                if let Ok(mut o)=self.offers.lock(){o.clear();}
            }
            Event::HistorySync(_)=>{
                let job=history::Job{event:event.clone(),own_pn:self.client.pn().map(|j|j.to_string()),own_lid:self.client.lid().map(|j|j.to_string())};
                if self.history_jobs.try_send(job).is_err(){self.errors.fetch_add(1,Ordering::Relaxed);}
            }
            Event::OfflineSyncCompleted(_)=>{autopilot::transition_ready(&self.live_ready,autopilot::ReadinessEvent::OfflineComplete);println!("v13: offline sync completed; live event gate open");
                let client=self.client.clone();let store=self.store.clone();
                tokio::spawn(async move{
                    let last=store.dash_setting("contacts_snapshot_at").ok().and_then(|v|v.as_i64()).unwrap_or(0);
                    if chrono::Utc::now().timestamp()-last>86400{
                        if let Ok(result)=client.resync_app_state([whatsapp_rust::WAPatchName::CriticalUnblockLow],whatsapp_rust::AppStateResyncMode::Snapshot).await{
                            if result.fatal.is_empty()&&result.retryable.is_empty(){let _=store.dash_save("contacts_snapshot_at",&json!(chrono::Utc::now().timestamp()));}
                        }
                    }
                });
            }
            Event::OfflineSyncInterrupted(_)=>{autopilot::transition_ready(&self.live_ready,autopilot::ReadinessEvent::Interrupted);println!("v13: offline sync interrupted; live event gate closed");}
            Event::Messages(batch) if autopilot::enabled()||learning::enabled()||organizer::self_enabled()=>{
                for m in batch.iter(){
                    if !autopilot::allow_live_event(self.live_ready.load(Ordering::Acquire)&&self.connected.load(Ordering::Acquire),matches!(batch.origin,BatchOrigin::Live),m.info.is_offline){continue}
                    if m.ephemeral_expiration.unwrap_or(0)>0||m.message.is_view_once()||m.message.is_ephemeral(){continue}
                    let chat=m.info.source.chat.to_string();
                    if m.info.source.is_from_me{
                        if organizer::self_enabled()&&organizer::owner_chat(&self.client,&chat){
                            if let Some(text)=m.message.text_content().filter(|t|t.starts_with("/wa ")&&t.len()<=2000){
                                let _=self.self_jobs.try_send(organizer::SelfJob{chat,id:m.info.id.to_string(),text:text.to_string(),timestamp_ms:m.info.timestamp.as_millis() as i64});
                            }
                        }
                        continue
                    }
                    if !autopilot::private_chat(&chat){continue}
                    let base=m.message.get_base_message();
                    if m.message.text_content().is_none()&&!base.image_message.is_set()&&!base.audio_message.is_set(){continue}
                    if self.jobs.try_send(autopilot::Job{chat,id:m.info.id.to_string(),timestamp_ms:m.info.timestamp.as_millis() as i64}).is_err(){autopilot::note_drop();}
                }
            }
            Event::Receipt(v)=>{
                let stage=match v.r#type.as_wire_str(){"delivery"=>2,"read"=>3,"played"=>4,_=>0};
                if stage>0&&!v.source.is_from_me{
                    let st=self.store.clone();let chat=v.source.chat.to_string();let actor=v.source.sender.to_string();let ts=v.timestamp.as_millis() as i64;
                    let ids=v.message_ids.iter().take(1000).map(ToString::to_string).collect::<Vec<_>>();
                    tokio::task::spawn_blocking(move||{for id in ids{let _=st.record_receipt(&chat,&id,&actor,stage,ts);}});
                }
            }
            Event::ContactUpdate(v)=>{
                let name=v.action.full_name.as_deref().or(v.action.first_name.as_deref()).unwrap_or("").trim().to_owned();
                if !name.is_empty(){let st=self.store.clone();let j=v.jid.to_string();let pn=v.action.pn_jid.clone();let lid=v.action.lid_jid.clone();tokio::task::spawn_blocking(move||{let _=st.record_contact(&j,&name);for alias in [pn,lid].into_iter().flatten(){let _=st.record_contact(&alias,&name);}});}
            }
            Event::ContactRemoved(v)=>{let st=self.store.clone();let j=v.jid.to_string();tokio::task::spawn_blocking(move||{let _=st.remove_contact_book(&j);});}
            Event::MarkChatAsReadUpdate(v)=>{if let (Some(read),Some(ts))=(v.action.read,v.action_timestamp){
                let store=self.store.clone();let j=v.jid.to_string();
                let (id,range)=v.action.message_range.as_option().map(|r|{
                    let bound=r.last_message_timestamp.unwrap_or(0).checked_mul(1000).unwrap_or(0);
                    let ids=r.messages.iter().filter(|m|m.timestamp.and_then(|t|t.checked_mul(1000))==Some(bound)).filter_map(|m|m.key.as_option()).filter(|k|k.remote_jid.as_deref().is_none_or(|x|x==j)).filter_map(|k|k.id.as_deref()).collect::<std::collections::HashSet<_>>();
                    (if ids.len()==1{ids.iter().next().unwrap().to_string()}else{String::new()},bound)
                }).unwrap_or_default();
                tokio::task::spawn_blocking(move||{let _=store.read_evidence(&j,read,ts.as_millis() as i64,&id,range);});
            }}
            Event::IncomingCall(call) => {
                if let Ok(mut o)=self.offers.lock(){
                    o.retain(|_,(_,t)|t.elapsed()<Duration::from_secs(30));
                    match &call.action {
                        CallAction::Offer{is_video:false,..} if call.group.is_none() && o.len()<8 => {
                            o.insert(call.action.call_id().to_string(),((**call).clone(),Instant::now()));
                        }
                        CallAction::Terminate{call_id,..} => {o.remove(call_id);}
                        _=>{}
                    }
                }
            }
            Event::CallEndedElsewhere(_) => {if let Ok(mut o)=self.offers.lock(){o.clear();}}
            _=>{}
        }
    }
}
async fn auth(State(s):State<Arc<App>>,req:Request,next:Next)->Response {
    let candidate=req.headers().get(header::AUTHORIZATION).and_then(|v|v.to_str().ok()).and_then(|v|v.strip_prefix("Bearer "));
    let expected=if matches!(req.uri().path(),"/mcp"|"/mcp/"|"/mcp/compact"|"/mcp/compact/"|"/mcp/adaptive"|"/mcp/adaptive/"|"/mcp/full"|"/mcp/full/"){&s.mcp_token}else{&s.token};
    let valid=candidate.is_some_and(|v| bool::from(v.as_bytes().ct_eq(expected.as_bytes())));
    if !valid {return StatusCode::UNAUTHORIZED.into_response();}
    let mut res=next.run(req).await;
    res.headers_mut().insert(header::CACHE_CONTROL,header::HeaderValue::from_static("no-store"));
    res
}
async fn health(State(s):State<Arc<App>>)->Json<Value> {
    Json(json!({"release":"v13-native-rc.1","session_count":1,"client_running":s.client_running.load(Ordering::Acquire),"connected":s.connected.load(Ordering::Acquire),"writes_enabled":s.writes,"ingest_errors":s.ingest_errors.load(Ordering::Relaxed),"production_ready":false,"mcp_parity":false,"gemini_voice_configured":std::env::var("V12_ENABLE_GEMINI").as_deref()==Ok("1")&&std::env::var_os("GEMINI_API_KEY").is_some(),"gemini_voice_verified":false}))
}
async fn pairing(State(s):State<Arc<App>>)->ApiResult<Json<Value>>{
    let q=s.qr.lock().map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    match q.as_ref() {
        Some((code,until)) if *until>Instant::now()=>Ok(Json(json!({"status":"pairing","qr":code,"expires_in":until.saturating_duration_since(Instant::now()).as_secs()}))),
        _=>Ok(Json(json!({"status":if s.connected.load(Ordering::Acquire){"connected"}else if s.client_running.load(Ordering::Acquire){"waiting"}else{"client_stopped"}})))
    }
}
#[derive(Deserialize)]struct Recent{chat:String,limit:Option<i32>}
async fn recent(State(s):State<Arc<App>>,Query(q):Query<Recent>)->ApiResult<Json<Value>>{
    let rows=tokio::task::spawn_blocking(move||s.store.recent(&q.chat,q.limit.unwrap_or(30))).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(Json(json!({"messages":rows,"history_complete":false})))
}
fn allow_write(s:&App)->ApiResult<()> {
    if !s.writes||s.store.pause().unwrap_or(true){return Err(StatusCode::FORBIDDEN)}
    if !s.connected.load(Ordering::Acquire){return Err(StatusCode::SERVICE_UNAVAILABLE)}
    Ok(())
}
fn normalize_recipient(value:&str)->ApiResult<String>{let s=if !value.is_empty()&&value.bytes().all(|b|b.is_ascii_digit()){format!("{value}@s.whatsapp.net")}else{value.to_owned()};if s.len()>128||!["@s.whatsapp.net","@g.us","@lid"].iter().any(|suffix|s.ends_with(suffix)){return Err(StatusCode::BAD_REQUEST)}Ok(s)}
fn valid_id(id:&str)->bool { (16..=128).contains(&id.len()) && id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_') }
#[derive(Deserialize)]struct Send{
    request_id:String,recipient:String,text:String,
    #[serde(default)]mentioned_jids:Option<Vec<String>>,
    #[serde(default)]quoted_message_id:Option<String>,
}
fn normalize_mentions(values:&[String])->ApiResult<Vec<String>>{
    if values.len()>100{return Err(StatusCode::BAD_REQUEST)}
    let mut result=Vec::new();
    for value in values{
        if value.len()>128||!value.contains('@'){return Err(StatusCode::BAD_REQUEST)}
        let jid:Jid=value.parse().map_err(|_|StatusCode::BAD_REQUEST)?;
        let canonical=jid.to_string();
        if !canonical.ends_with("@s.whatsapp.net")&&!canonical.ends_with("@lid"){return Err(StatusCode::BAD_REQUEST)}
        if !result.contains(&canonical){result.push(canonical);}
    }
    Ok(result)
}
fn outgoing_message(s:&App,jid:&Jid,text:&str,mentions:Vec<String>,quote:Option<&str>)->ApiResult<wa::Message>{
    if mentions.is_empty()&&quote.is_none(){return Ok(wa::Message::text(text))}
    let mut context=if let Some(id)=quote{
        if id.is_empty()||id.len()>256{return Err(StatusCode::BAD_REQUEST)}
        let row=s.store.context(id,Some(&jid.to_string()),0,0).map_err(|_|StatusCode::NOT_FOUND)?;
        let row=&row["message"];
        // Never reconstruct a media quote from a caption alone.
        if row["media_type"]!=""{return Err(StatusCode::UNPROCESSABLE_ENTITY)}
        let author:Jid=row["sender"].as_str().ok_or(StatusCode::UNPROCESSABLE_ENTITY)?.parse().map_err(|_|StatusCode::UNPROCESSABLE_ENTITY)?;
        let quoted=wa::Message::text(row["content"].as_str().ok_or(StatusCode::UNPROCESSABLE_ENTITY)?);
        whatsapp_rust::wacore::proto_helpers::build_quote_context_with_info(id,&author,jid,jid,&quoted)
    }else{wa::ContextInfo::default()};
    context.mentioned_jid=mentions;
    Ok(wa::Message::text_with_context(text,context))
}
async fn send(State(s):State<Arc<App>>,Json(q):Json<Send>)->ApiResult<Json<Value>> {
    allow_write(&s)?;
    if !valid_id(&q.request_id)||q.text.trim().is_empty()||q.text.len()>5000{return Err(StatusCode::BAD_REQUEST)}
    let jid:Jid=normalize_recipient(&q.recipient)?.parse().map_err(|_|StatusCode::BAD_REQUEST)?;
    let mentions=normalize_mentions(q.mentioned_jids.as_deref().unwrap_or(&[]))?;
    let mut operation_args=json!({"recipient":jid.to_string(),"text":q.text});
    if !mentions.is_empty(){operation_args["mentioned_jids"]=json!(mentions);}
    if let Some(id)=q.quoted_message_id.as_ref(){operation_args["quoted_message_id"]=json!(id);}
    let fp=store::fingerprint("send",&operation_args);
    // Preserve previous plain-text request fingerprints and never redispatch a claimed operation.
    if let Some(v)=s.store.replay(&q.request_id,&fp).map_err(|_|StatusCode::CONFLICT)?{return Ok(Json(v))}
    let payload=outgoing_message(&s,&jid,&q.text,mentions,q.quoted_message_id.as_deref())?;
    let store=s.store.clone();let id=q.request_id.clone();let fp2=fp.clone();
    let claimed=tokio::task::spawn_blocking(move||store.claim_bound(&id,&fp2)).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.map_err(|_|StatusCode::CONFLICT)?;
    if !claimed{return Ok(Json(s.store.replay(&q.request_id,&fp).map_err(|_|StatusCode::CONFLICT)?.ok_or(StatusCode::INTERNAL_SERVER_ERROR)?))}
    let chat=jid.to_string();
    let store=s.store.clone();let client=s.client.clone();
    let id=q.request_id;
    if let Err(e)=allow_write(&s){let _=store.finish(&id,"blocked_before_dispatch","");return Err(e)}
    // Detached task finishes the journal even if HTTP client disconnects.
    let task=tokio::spawn(async move {
        let (state,remote)=match tokio::time::timeout(Duration::from_secs(30),client.send_message(jid,payload)).await {
            Ok(Ok(sent))=>("accepted",sent.message_id.to_string()),_=>("unknown_no_retry",String::new())
        };
        store.finish(&id,state,&remote).map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
        if state=="accepted"{if let Some(own)=client.pn().or_else(||client.lid()){let _=store.ingest(store::Message{chat,id:remote.clone(),sender:own.to_string(),timestamp:chrono::Utc::now().timestamp_millis().to_string(),own:1,text:q.text});}}
        Ok::<_,StatusCode>(json!({"state":state,"message_id":remote,"delivery_verified":false,"retry_unknown":false}))
    });
    Ok(Json(task.await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)??))
}
async fn pending_offers(State(s):State<Arc<App>>)->ApiResult<Json<Value>>{
    let mut o=s.offers.lock().map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    o.retain(|_,(_,t)|t.elapsed()<Duration::from_secs(30));
    Ok(Json(json!({"offers":o.iter().map(|(id,(c,_))|json!({"id":id,"peer":c.from.to_string()})).collect::<Vec<_>>()})))
}
#[derive(Deserialize)]struct Dial{recipient:String,objective:Option<String>,request_id:String,max_duration_seconds:Option<u64>,#[serde(default)]read_context:Option<Value>}
fn shareable_call_context(store:&Store,recipient:&str,grant:&Value)->Result<Value>{
    use anyhow::ensure;
    if grant.is_null(){return Ok(json!([]))}
    let map=grant.as_object().context("invalid call context")?;
    ensure!(map.keys().all(|k|matches!(k.as_str(),"facts"|"shared_memory"|"calendar")),"invalid grant");

    let mut result=Vec::new();
    if let Some(facts)=grant.get("facts"){
        let facts=facts.as_array().context("invalid facts")?;ensure!(facts.len()<=12,"fact limit");
        for fact in facts{
            let label=fact["label"].as_str().context("label required")?;
            let text=fact["text"].as_str().context("text required")?;
            let source=fact["source"].as_str().context("source required")?;
            let expiry=chrono::DateTime::parse_from_rfc3339(fact["expires_at"].as_str().context("expiry required")?)?;
            ensure!(!label.trim().is_empty()&&label.len()<=120&&!text.trim().is_empty()&&text.len()<=500&&!source.trim().is_empty()&&source.len()<=200&&expiry.timestamp_millis()>chrono::Utc::now().timestamp_millis(),"invalid or expired fact");
            result.push(json!({"label":label,"text":text,"expires_at":expiry.to_rfc3339()}));
        }
    }
    if grant["shared_memory"]==true{
        for kind in ["memory","correction"]{
            for record in store.records(kind,None,Some(recipient),30)?{
                let d=&record["data"];
                if workspace::current(&record)&&d["shareable"]==true&&d["allowed_chat_jids"].as_array().is_some_and(|ids|ids.iter().any(|id|id.as_str()==Some(recipient))){
                    if let Some(text)=d["text"].as_str().filter(|t|t.len()<=500){result.push(json!({"label":"owner-approved memory","text":text,"expires_at":d["valid_until"]}));}
                }
            }
        }
    }
    ensure!(result.len()<=24,"context item limit");
    ensure!(serde_json::to_string(&result)?.len()<=10000,"context size");
    Ok(json!(result))
}
async fn dial(State(s):State<Arc<App>>,Json(q):Json<Dial>)->ApiResult<Json<Value>>{
    allow_write(&s)?;let duration=q.max_duration_seconds.unwrap_or(180);if !(15..=600).contains(&duration){return Err(StatusCode::BAD_REQUEST)}if !valid_id(&q.request_id){return Err(StatusCode::BAD_REQUEST)}let recipient=normalize_recipient(&q.recipient)?;let peer:Jid=recipient.parse().map_err(|_|StatusCode::BAD_REQUEST)?;
    if !recipient.ends_with("@s.whatsapp.net")||!recipient.split('@').next().is_some_and(|v|v.bytes().all(|b|b.is_ascii_digit())){return Err(StatusCode::BAD_REQUEST)}
    let request_id=format!("call:{}",q.request_id);
    let mut request_args=json!({"recipient":recipient,"objective":q.objective,"duration":duration});
    if let Some(grant)=q.read_context.as_ref(){request_args["read_context"]=grant.clone();}
    let fp=store::fingerprint("call",&request_args);
    if let Some(mut replay)=s.store.replay(&request_id,&fp).map_err(|_|StatusCode::CONFLICT)?{replay["call_id"]=replay["message_id"].clone();return Ok(Json(replay))}
    let mut slot=s.call.lock().await;if slot.is_some(){return Err(StatusCode::CONFLICT)}
    let (duration,ring,mut config)=if q.objective.is_some(){s.store.call_budget(duration).map_err(|_|StatusCode::FORBIDDEN)?}else{(duration.min(180),30,json!({}))};
    if let Some(grant)=q.read_context.as_ref(){if q.objective.is_none(){return Err(StatusCode::BAD_REQUEST)}let mut context=shareable_call_context(&s.store,&recipient,grant).map_err(|_|StatusCode::UNPROCESSABLE_ENTITY)?;
        if let Some(calendar)=grant.get("calendar").filter(|v|!v.is_null()){
            let info=tokio::time::timeout(Duration::from_secs(30),calendar::call_context(&s.calendar,calendar)).await.map_err(|_|StatusCode::GATEWAY_TIMEOUT)?.map_err(|_|StatusCode::BAD_GATEWAY)?;
            context.as_array_mut().ok_or(StatusCode::UNPROCESSABLE_ENTITY)?.push(info);
        }
        config["shareable_context"]=context;}
    if q.objective.is_some(){s.store.provider_reserve("live_session",1).map_err(|_|StatusCode::TOO_MANY_REQUESTS)?;}
    let session=match q.objective.as_deref(){Some(o)=>Some(gemini::connect(o,&config).await.map_err(|_|StatusCode::BAD_GATEWAY)?),None=>None};
    allow_write(&s)?;
    if !s.store.claim_bound(&request_id,&fp).map_err(|_|StatusCode::CONFLICT)?{let mut v=s.store.replay(&request_id,&fp).map_err(|_|StatusCode::CONFLICT)?.ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;v["call_id"]=v["message_id"].clone();return Ok(Json(v))}
    let (tx,rx)=async_channel::bounded::<Vec<i16>>(3);let (out_tx,out_rx)=async_channel::bounded::<Vec<i16>>(8);
    let flush=rx.clone();
    let voip=s.client.voip();
    let handle=match voip.call(&peer).audio(rx,out_tx).start().await{Ok(h)=>h,Err(_)=>{let _=s.store.finish(&request_id,"unknown_no_retry","");return Err(StatusCode::BAD_GATEWAY)}};
    let ai=session.is_some();
    let id=register_call(s.clone(),&mut slot,handle,tx.clone(),out_rx.clone(),ai,&recipient,"outbound",duration).await?;
    if s.store.finish(&request_id,"offer_sent",&id).is_err(){if let Some(c)=slot.as_ref(){let _=c.handle.terminate().await;}return Err(StatusCode::INTERNAL_SERVER_ERROR)}
    if let Some(session)=session{let h=slot.as_ref().unwrap().handle.clone();start_ai(h,session,out_rx,tx,flush,s.store.clone(),id.clone(),ring);}
    Ok(Json(json!({"call_id":id,"state":"offer_sent","media_verified":false})))
}
#[derive(Deserialize)]struct Answer{objective:Option<String>}
async fn answer(State(s):State<Arc<App>>,Path(id):Path<String>,Json(q):Json<Answer>)->ApiResult<Json<Value>>{
    answer_impl(s,id,q.objective).await
}
async fn answer_impl(s:Arc<App>,id:String,objective:Option<String>)->ApiResult<Json<Value>>{
    allow_write(&s)?;let mut slot=s.call.lock().await;if slot.is_some(){return Err(StatusCode::CONFLICT)}
    // Take the offer exactly once. Never retry an uncertain accept.
    let (call,offered_at)={let mut o=s.offers.lock().map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
        o.remove(&id).filter(|(_,t)|t.elapsed()<Duration::from_secs(30)).ok_or(StatusCode::NOT_FOUND)?};
    let (duration,ring,config)=if objective.is_some(){s.store.call_budget(600).map_err(|_|StatusCode::FORBIDDEN)?}else{(180,30,json!({}))};
    if objective.is_some(){s.store.provider_reserve("live_session",1).map_err(|_|StatusCode::TOO_MANY_REQUESTS)?;}
    let session=match objective.as_deref(){Some(o)=>Some(gemini::connect(o,&config).await.map_err(|_|StatusCode::BAD_GATEWAY)?),None=>None};
    if offered_at.elapsed()>=Duration::from_secs(30){return Err(StatusCode::GONE)}
    allow_write(&s)?;
    let (tx,rx)=async_channel::bounded::<Vec<i16>>(3);let (out_tx,out_rx)=async_channel::bounded::<Vec<i16>>(8);
    let flush=rx.clone();
    let voip=s.client.voip();
    let handle=voip.accept(&call).audio(rx,out_tx).start().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
    let ai=session.is_some();
    let id=register_call(s.clone(),&mut slot,handle,tx.clone(),out_rx.clone(),ai,&call.from.to_string(),"inbound",duration).await?;
    if let Some(session)=session{let h=slot.as_ref().unwrap().handle.clone();start_ai(h,session,out_rx,tx,flush,s.store.clone(),id.clone(),ring);}
    Ok(Json(json!({"call_id":id,"state":"accepted","media_verified":false})))
}
fn start_ai(handle:Arc<CallHandle>,session:gemini::Socket,source:async_channel::Receiver<Vec<i16>>,sink:async_channel::Sender<Vec<i16>>,flush:async_channel::Receiver<Vec<i16>>,store:Arc<Store>,call_id:String,ring:u64){
    tokio::spawn(async move{
        // An outgoing offer is not an answered call. Do not speak into a dormant media plane.
        let ready=tokio::select!{
            _=handle.wait_ended()=>false,
            r=tokio::time::timeout(Duration::from_secs(ring),async{
                while !handle.media_connected(){tokio::time::sleep(Duration::from_millis(100)).await;}
            })=>r.is_ok()
        };
        if !ready{let _=handle.terminate().await;return}
        tokio::select!{_=handle.wait_ended()=>{},_=gemini::bridge(session,source,sink,flush,store.clone(),call_id.clone())=>{let _=handle.terminate().await;}}
        let _=transcript::summarize(&store,&call_id).await;
    });
}
static AUTO_ANSWER_RUNNING:AtomicBool=AtomicBool::new(false);
struct AutoAnswerGuard;
impl Drop for AutoAnswerGuard{fn drop(&mut self){AUTO_ANSWER_RUNNING.store(false,Ordering::Release);}}
fn auto_answer_peer(mode:&str,allowed:&std::collections::HashSet<String>,peer:&str)->bool{
    // All mode still only accepts direct WhatsApp calls, not group/newsletter identities.
    let direct=peer.parse::<Jid>().is_ok()&&peer.rsplit_once('@').is_some_and(|(id,domain)|!id.is_empty()&&matches!(domain,"s.whatsapp.net"|"lid"));
    direct&&match mode{"all"=>true,"allowlist"=>allowed.contains(peer),_=>false}
}
fn auto_answer_config()->(String,std::collections::HashSet<String>,String){
    let mode=std::env::var("V12_AUTO_ANSWER_MODE").unwrap_or_else(|_|"allowlist".into());
    let list=std::env::var("V12_AUTO_ANSWER_ALLOWLIST").unwrap_or_default();
    let allowed=list.split(',').map(str::trim).filter(|x|!x.is_empty()&&x.parse::<Jid>().is_ok()).map(str::to_owned).collect();
    let objective=std::env::var("V12_AUTO_ANSWER_OBJECTIVE").unwrap_or_default();
    (mode,allowed,objective)
}
fn auto_answer_configured(s:&App,mode:&str,allowed:&std::collections::HashSet<String>,objective:&str)->bool{
    std::env::var("V12_AUTO_ANSWER").as_deref()==Ok("1")&&std::env::var("V12_ENABLE_GEMINI").as_deref()==Ok("1")&&s.writes
    &&(mode=="all"||(mode=="allowlist"&&!allowed.is_empty()))&&!objective.trim().is_empty()&&objective.len()<=1500
}
fn auto_answer_status(s:&App)->Value{
    let (mode,allowed,objective)=auto_answer_config();
    json!({"configured":auto_answer_configured(s,&mode,&allowed,&objective),"mode":mode,"worker_running":AUTO_ANSWER_RUNNING.load(Ordering::Acquire),"allowlist_count":allowed.len(),"direct_calls_only":true,"one_call_at_a_time":true})
}
async fn auto_answer(s:Arc<App>){
    let (mode,allowed,objective)=auto_answer_config();
    if !auto_answer_configured(&s,&mode,&allowed,&objective){return}
    AUTO_ANSWER_RUNNING.store(true,Ordering::Release);let _guard=AutoAnswerGuard;
    let mut tick=tokio::time::interval(Duration::from_millis(300));
    loop{
        tick.tick().await;
        if allow_write(&s).is_err()||s.call.lock().await.is_some(){continue}
        if s.store.voice_config().map_or(true,|v|v["enabled"]!=true){continue}
        let id=s.offers.lock().ok().and_then(|o|o.iter().filter(|(_, (c,t))|t.elapsed()<Duration::from_secs(10)&&auto_answer_peer(&mode,&allowed,&c.from.to_string())).min_by_key(|(_,(_,t))|*t).map(|(id,_)|id.clone()));
        if let Some(id)=id{let _=answer_impl(s.clone(),id,Some(objective.clone())).await;}
    }
}
#[cfg(test)]mod auto_answer_tests{
    use super::*;
    #[test]fn explicit_mode_and_direct_identity_only(){
        let allowed=std::collections::HashSet::from(["123@s.whatsapp.net".into()]);
        assert!(auto_answer_peer("allowlist",&allowed,"123@s.whatsapp.net"));
        assert!(!auto_answer_peer("allowlist",&allowed,"456@lid"));
        assert!(auto_answer_peer("all",&allowed,"456@lid"));
        assert!(auto_answer_peer("all",&allowed,"456@s.whatsapp.net"));
        assert!(!auto_answer_peer("all",&allowed,"123@g.us"));
        assert!(!auto_answer_peer("all",&allowed,"123@newsletter"));
        assert!(!auto_answer_peer("unknown",&allowed,"123@s.whatsapp.net"));
        assert!(!auto_answer_peer("all",&allowed,"invalid"));
    }
}
async fn register_call(s:Arc<App>,slot:&mut Option<Call>,handle:CallHandle,input:async_channel::Sender<Vec<i16>>,output:async_channel::Receiver<Vec<i16>>,ai:bool,peer:&str,direction:&str,duration:u64)->ApiResult<String>{
    let id=handle.call_id().to_string();let handle=Arc::new(handle);
    if s.store.new_call(&id,peer,direction,ai).is_err(){let _=handle.terminate().await;return Err(StatusCode::INTERNAL_SERVER_ERROR)}
    *slot=Some(Call{id:id.clone(),handle:handle.clone(),input,output,ai});
    if let Some(mut events)=handle.take_events(){tokio::spawn(async move{while events.recv().await.is_ok(){}});}
    let key=id.clone();
    tokio::spawn(async move {
        let deadline=tokio::time::Instant::now()+Duration::from_secs(duration);let mut media=false;
        let outcome=loop{tokio::select!{_=handle.wait_ended()=>break "ended",_=tokio::time::sleep_until(deadline)=>{let _=handle.terminate().await;break "duration_limit"},_=tokio::time::sleep(Duration::from_millis(250))=>{if !media&&handle.media_connected(){media=true;let _=s.store.call_media(&key);}}}};
        let _=s.store.finish_call(&key,media||handle.media_connected(),outcome);
        let mut slot=s.call.lock().await;if slot.as_ref().is_some_and(|c|c.id==key){*slot=None;}
    });
    Ok(id)
}
async fn end(State(s):State<Arc<App>>,Path(id):Path<String>)->ApiResult<Json<Value>>{
    let handle={let slot=s.call.lock().await;slot.as_ref().filter(|c|c.id==id).map(|c|c.handle.clone()).ok_or(StatusCode::NOT_FOUND)?};
    let _=handle.terminate().await;Ok(Json(json!({"state":"termination_requested"})))
}
async fn audio_in(State(s):State<Arc<App>>,Path(id):Path<String>,body:Bytes)->ApiResult<StatusCode>{
    if body.len()!=1920{return Err(StatusCode::BAD_REQUEST)}
    let frame=body.chunks_exact(2).map(|p|i16::from_le_bytes([p[0],p[1]])).collect::<Vec<_>>();
    let slot=s.call.lock().await;let c=slot.as_ref().filter(|c|c.id==id).ok_or(StatusCode::NOT_FOUND)?;
    if c.ai{return Err(StatusCode::CONFLICT)}
    c.input.try_send(frame).map_err(|_|StatusCode::TOO_MANY_REQUESTS)?;Ok(StatusCode::ACCEPTED)
}
async fn audio_out(State(s):State<Arc<App>>,Path(id):Path<String>)->ApiResult<Response>{
    let rx={let slot=s.call.lock().await;slot.as_ref().filter(|c|c.id==id&&!c.ai).map(|c|c.output.clone()).ok_or(StatusCode::NOT_FOUND)?};
    match tokio::time::timeout(Duration::from_millis(100),rx.recv()).await {
        Ok(Ok(frame))=>Ok(([(header::CONTENT_TYPE,"application/octet-stream")],frame.into_iter().flat_map(i16::to_le_bytes).collect::<Vec<_>>()).into_response()),
        _=>Ok(StatusCode::NO_CONTENT.into_response())
    }
}
// Recreate the runtime and client after a terminal pairing/transport verdict.
// A completed BotHandle is single-use; do not spawn another on the old client.
fn main()->Result<()> {
    if std::env::args().nth(1).as_deref()==Some("extract-pdf-worker"){return documents::pdf_worker()}
    loop {
        let runtime=tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build()?;
        let restart=runtime.block_on(run_once())?;
        // Drop all old tasks and resources before reopening the same state directory.
        drop(runtime);
        if !restart{return Ok(())}
    }
}
async fn operator_shutdown_signal(){
    #[cfg(unix)]
    {
        if let Ok(mut term)=tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()){
            tokio::select!{_=tokio::signal::ctrl_c()=>{},_=term.recv()=>{}}
            return;
        }
    }
    let _=tokio::signal::ctrl_c().await;
}
async fn run_once()->Result<bool> {
    if std::env::args().nth(1).as_deref()==Some("restore-external"){
        let dest=PathBuf::from(std::env::args().nth(2).context("provide a new restore directory")?);
        println!("{}",external_backup::restore_latest(dest).await?);return Ok(false)
    }
    if std::env::args().nth(1).as_deref()==Some("backup-local"){
        let root=PathBuf::from(std::env::var("V12_STATE_DIR").context("V12_STATE_DIR required")?).canonicalize()?;
        anyhow::ensure!(root!=PathBuf::from("/data")&&!root.starts_with("/data/store")&&!root.starts_with("/data/state")&&!root.starts_with("/data/voice-auth"),"use isolated v12 state");
        let lock=OpenOptions::new().create(true).truncate(false).read(true).write(true).mode(0o600).open(root.join("owner.lock"))?;lock.try_lock_exclusive()?;let result=backup::create(&root)?;println!("{}",result);drop(lock);return Ok(false)
    }
    if matches!(std::env::args().nth(1).as_deref(),Some("import-history"|"import-workspace")){
        let source=PathBuf::from(std::env::args().nth(2).context("provide a consistent legacy snapshot")?);
        let root=PathBuf::from(std::env::var("V12_STATE_DIR").context("V12_STATE_DIR required")?);fs::create_dir_all(&root)?;let root=root.canonicalize()?;
        anyhow::ensure!(root!=PathBuf::from("/data")&&!root.starts_with("/data/store")&&!root.starts_with("/data/state")&&!root.starts_with("/data/voice-auth"),"use isolated v12 state");
        anyhow::ensure!(!source.canonicalize()?.starts_with(&root),"source must be outside v12 state");
        fs::set_permissions(&root,fs::Permissions::from_mode(0o700))?;
        let lock=OpenOptions::new().create(true).truncate(false).read(true).write(true).mode(0o600).open(root.join("owner.lock"))?;lock.try_lock_exclusive()?;
        let s=Store::open(&root.join("copilot-rust.db"))?;let result=if std::env::args().nth(1).as_deref()==Some("import-workspace"){import::import_workspace(&s,&source)?}else{import::import(&s,&source)?};println!("{}",result);drop(lock);return Ok(false)
    }
    println!("v13: starting native runtime");
    let token=std::env::var("V12_OPERATOR_TOKEN").context("V12_OPERATOR_TOKEN required")?;
    anyhow::ensure!(token.len()>=32,"operator token too short");
    let mcp_token=std::env::var("COPILOT_MCP_TOKEN").context("MCP token required")?;
    anyhow::ensure!(mcp_token.len()>=32,"MCP token too short");
    println!("v13: credential configuration validated");
    // Railway's PORT is authoritative, with V12_PORT as local fallback.
    let port=std::env::var("PORT").or_else(|_|std::env::var("V12_PORT")).unwrap_or_else(|_|"8092".into()).parse::<u16>().context("invalid HTTP port")?;
    let bind=if std::env::var("V12_REMOTE_INGRESS").as_deref()==Ok("1"){"0.0.0.0"}else{"127.0.0.1"};
    let listener=tokio::net::TcpListener::bind((bind,port)).await.context("HTTP bind failed")?;
    println!("v13: listener bound to {bind}:{port}");
    let root=PathBuf::from(std::env::var("V12_STATE_DIR").unwrap_or_else(|_|"./state-v12".into()));
    fs::create_dir_all(&root)?;
    let root=root.canonicalize()?;
    anyhow::ensure!(root!=PathBuf::from("/data") && !root.starts_with("/data/store") && !root.starts_with("/data/state") && !root.starts_with("/data/voice-auth"),"use isolated v12 state");
    fs::set_permissions(&root,fs::Permissions::from_mode(0o700))?;
    let lock=OpenOptions::new().create(true).truncate(false).read(true).write(true).mode(0o600).open(root.join("owner.lock"))?;
    lock.try_lock_exclusive().context("session already owned")?;
    println!("v13: state directory locked");
    let sqlite=SqliteStore::open(root.join("whatsapp-rust.db").to_str().context("path")?).await.map_err(|_|anyhow::anyhow!("WhatsApp store open failed"))?;
    println!("v13: WhatsApp database opened");
    let store=Arc::new(Store::open(&root.join("copilot-rust.db"))?);
    println!("v13: Copilot database opened");
    let connected=Arc::new(AtomicBool::new(false));let qr:Qr=Arc::new(Mutex::new(None));let offers:Offers=Arc::new(Mutex::new(HashMap::new()));let ingest_errors=Arc::new(AtomicU64::new(0));
    let qr2=qr.clone();let st=store.clone();let errs=ingest_errors.clone();
    let bot=Bot::builder().with_backend(sqlite)
        .on_qr_code(move |code,ttl|{let qr=qr2.clone();async move{if let Ok(mut q)=qr.lock(){*q=Some((code,Instant::now()+ttl));println!("v13: pairing QR available");}}})
        .on_message(move|ctx|{let st=st.clone();let errs=errs.clone();async move{
            if ctx.ephemeral_expiration.unwrap_or(0)>0||ctx.message.is_view_once()||ctx.message.is_ephemeral(){return;}
            let base=ctx.message.get_base_message();
            let (media,filename)=if base.image_message.is_set(){("image",String::new())}else if base.video_message.is_set(){("video",String::new())}else if base.audio_message.is_set(){("audio",String::new())}else if let Some(d)=base.document_message.as_option(){("document",d.file_name.clone().unwrap_or_default())}else if base.sticker_message.is_set(){("sticker",String::new())}else{("",String::new())};
            let name=ctx.info.push_name.to_string();
            let m=Message{chat:ctx.info.source.chat.to_string(),sender:ctx.info.source.sender.to_string(),id:ctx.info.id.to_string(),timestamp:ctx.info.timestamp.as_millis().to_string(),own:i32::from(ctx.info.source.is_from_me),text:ctx.message.text_content().or_else(||ctx.message.get_caption()).unwrap_or_default().to_string()};
            let descriptor=crate::media::descriptor(&ctx.message);let poll_msg=ctx.message.clone();
            if !matches!(tokio::task::spawn_blocking(move||{let chat=m.chat.clone();let id=m.id.clone();let sender=m.sender.clone();let ts=m.timestamp.parse::<i64>().unwrap_or(0);st.ingest_meta(m,&name,media,&filename)?;st.capture_poll(&poll_msg,&chat,&id,&sender,ts)?;if let Some(d)=descriptor{st.save_descriptor(&chat,&id,&d)?;}Ok::<_,anyhow::Error>(())}).await,Ok(Ok(()))){errs.fetch_add(1,Ordering::Relaxed);}
        }})
        .build().await.map_err(|_|anyhow::anyhow!("WhatsApp client build failed"))?;
    println!("v13: WhatsApp client constructed");
    let client=bot.client();
    let (jobs,job_rx)=tokio::sync::mpsc::channel(64);
    let (self_jobs,self_rx)=tokio::sync::mpsc::channel(16);
    let (history_jobs,history_rx)=tokio::sync::mpsc::channel(4);
    let _history=tokio::spawn(history::run(store.clone(),ingest_errors.clone(),history_rx));
    let _subscription=client.subscribe_handler(Arc::new(Observer{connected:connected.clone(),qr:qr.clone(),offers:offers.clone(),store:store.clone(),live_ready:AtomicBool::new(false),jobs,self_jobs,history_jobs,client:client.clone(),errors:ingest_errors.clone()}));
    let state=Arc::new(App{root:root.clone(),calendar:calendar::Calendar::new(root.clone())?,token,mcp_token,client,connected,qr,store,offers,call:AsyncMutex::new(None),writes:std::env::var("V12_ENABLE_WRITES").as_deref()==Ok("1"),ingest_errors,client_running:AtomicBool::new(true)});
    let _backup=tokio::spawn(backup::scheduled(root.clone()));
    let _push=tokio::spawn(push::run(state.clone()));
    let monitor_state=state.clone();
    let _monitor=tokio::spawn(async move{let mut tick=tokio::time::interval(Duration::from_secs(300));loop{tick.tick().await;let st=monitor_state.store.clone();let connected=monitor_state.connected.load(Ordering::Acquire);let errors=monitor_state.ingest_errors.load(Ordering::Relaxed);let usage=st.provider_usage().unwrap_or(Value::Null);let rss=std::fs::read_to_string("/proc/self/status").ok().and_then(|v|v.lines().find(|l|l.starts_with("VmRSS:")).and_then(|l|l.split_whitespace().nth(1)).and_then(|v|v.parse::<u64>().ok()));println!("v13_monitor connected={connected} ingest_errors={errors} rss_kb={rss:?} provider_requests={} vectors={}",usage["reserved_provider_requests"],usage["cached_memory_vectors"]);}});
    let _auto=tokio::spawn(auto_answer(state.clone()));
    let _autopilot=tokio::spawn(autopilot::run(state.clone(),job_rx));
    let _organizer=tokio::spawn(organizer::run(state.clone()));
    let _selfchat=tokio::spawn(organizer::run_self(state.clone(),self_rx));
    struct AbortWorkers(Vec<tokio::task::AbortHandle>);impl Drop for AbortWorkers{fn drop(&mut self){for h in &self.0{h.abort();}}}
    let _workers=AbortWorkers(vec![_history.abort_handle(),_backup.abort_handle(),_push.abort_handle(),_monitor.abort_handle(),_auto.abort_handle(),_autopilot.abort_handle(),_organizer.abort_handle(),_selfchat.abort_handle()]);
    let app=Router::new().route("/mcp",post(mcp::handle)).route("/mcp/",post(mcp::handle)).route("/mcp/compact",post(mcp::handle)).route("/mcp/compact/",post(mcp::handle)).route("/mcp/adaptive",post(mcp::handle)).route("/mcp/adaptive/",post(mcp::handle)).route("/mcp/full",post(mcp::handle)).route("/mcp/full/",post(mcp::handle)).route("/v12/pair.svg",get(operator::qr_svg)).route("/v12/health",get(health)).route("/v12/pair",get(pairing)).route("/v12/messages",get(recent)).route("/v12/send",post(send)).route("/v12/offers",get(pending_offers)).route("/v12/calls",post(dial)).route("/v12/calls/{id}/accept",post(answer)).route("/v12/calls/{id}/end",post(end)).route("/v12/calls/{id}/audio",post(audio_in).get(audio_out)).layer(axum::extract::DefaultBodyLimit::max(7_000_000)).layer(middleware::from_fn_with_state(state.clone(),auth)).with_state(state.clone()).merge(operator::public_routes()).merge(dashboard::routes(state.clone())).merge(calendar::routes(state.clone())).merge(client_api::routes(state.clone())).merge(Router::new().route("/readyz",get(|State(s):State<Arc<App>>|async move{if s.connected.load(Ordering::Acquire){StatusCode::OK}else{StatusCode::SERVICE_UNAVAILABLE}})).with_state(state.clone()));
    let mut handle=bot.spawn();
    println!("v13: HTTP serving on {bind}:{port}");
    let server=axum::serve(listener,app).into_future();
    tokio::pin!(server);
    // A terminal WhatsApp verdict must never remove the operator UI or be polled twice.
    let bot_finished=tokio::select!{
        _=&mut handle=>true,
        r=&mut server=>{r.context("HTTP server stopped")?;false},
        _=operator_shutdown_signal()=>false
    };
    if bot_finished{
        state.client_running.store(false,Ordering::Release);
        state.connected.store(false,Ordering::Release);
        if let Ok(mut q)=state.qr.lock(){*q=None;}
        println!("v13: WhatsApp run ended; preparing fresh client");
        // Do not call BotHandle::shutdown after consuming its one-shot completion.
        let _=tokio::time::timeout(Duration::from_secs(5),state.client.shutdown()).await;
        let restart=tokio::select!{
            r=&mut server=>{r.context("HTTP server stopped")?;false},
            _=operator_shutdown_signal()=>false,
            _=tokio::time::sleep(Duration::from_secs(10))=>true
        };
        if restart{println!("v13: restarting native runtime with persistent session");}
        return Ok(restart);
    }else{
        let _=handle.shutdown().await;
    }
    Ok(false)
}

#[cfg(test)]mod tests{use super::*;#[test]fn ids(){assert!(!valid_id("short"));assert!(valid_id("fixture-request-0001"));assert!(!valid_id("fixture/request/0001"));}}

#[cfg(test)]
mod contextual_send_tests {
    use super::*;
    #[test] fn mention_validation(){
        let values=vec!["123456@s.whatsapp.net".into(),"123456@s.whatsapp.net".into(),"789@lid".into()];
        assert_eq!(normalize_mentions(&values).unwrap().len(),2);
        assert!(normalize_mentions(&["123@g.us".into()]).is_err());
        assert!(normalize_mentions(&["123".into()]).is_err());
        assert!(normalize_mentions(&vec!["123@s.whatsapp.net".into();101]).is_err());
    }
}

#[cfg(test)]mod call_context_tests{use super::*;#[test]fn expired_fact_rejected(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let expired=json!({"facts":[{"label":"x","text":"x","source":"owner","expires_at":"2000-01-01T00:00:00Z"}]});assert!(shareable_call_context(&st,"1@s.whatsapp.net",&expired).is_err());let valid=json!({"facts":[{"label":"x","text":"x","source":"owner","expires_at":"2099-01-01T00:00:00Z"}]});assert_eq!(shareable_call_context(&st,"1@s.whatsapp.net",&valid).unwrap().as_array().unwrap().len(),1);}}
