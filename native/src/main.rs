//! Isolated v12 qualification daemon. No automatic messages or call answering.
mod store;
mod gemini;
mod operator;
mod dashboard;
mod push;
mod bark;
mod contacts_icloud;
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
mod document_sandbox;
mod media_sandbox;
mod protocol;
mod voice_state;
mod call_routing;
mod incoming_calls;
use incoming_calls::{routing_settings,save_routing,dashboard_pending_offers,decide_offer,auto_answer_status,auto_answer};
mod backup;
mod external_backup;
mod autopilot;
mod learning;
mod agent;
mod insights;
mod organizer;
mod history;
mod client_api;
mod rest_api;
mod stop_signals;
mod jpeg_privacy;
mod integrators;
mod profiling;
mod webhook;
mod catalog_cache;
mod policy_window;
mod global_mode;
mod contact_rank;
mod live_queue;
mod intent;
mod telemetry;
mod ops_log;
mod people;
mod context_engine;
mod reply_quality;
mod style_training;
mod history_scan;
mod events;
mod provider_http;
mod provider_budget;
mod gemini_decisions;
mod triage;
mod guardian;
mod provider_circuit;
mod adaptive_feedback;
mod memory_consolidation;
mod memory_backfill;
mod permission_engine;
mod coordination;
mod goals;
mod proactive;
mod cost_router;
mod cost_ledger;
mod command_engine;
mod contact_profile;
mod free_provider;
mod model_benchmark;
mod self_context;
mod credentials;
mod auth_headers;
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
    guardian:Arc<guardian::Guardian>,
    calendar:calendar::Calendar,
    token:String, mcp_token:String, client:Arc<Client>, connected:Arc<AtomicBool>, qr:Qr,
    store:Arc<Store>, offers:Offers, call:AsyncMutex<Option<Call>>,
    writes:bool, ingest_errors:Arc<AtomicU64>, client_running:AtomicBool,
}
struct Observer { connected:Arc<AtomicBool>, qr:Qr, offers:Offers, seen_offers:Mutex<HashMap<String,Instant>>, store:Arc<Store>, live_ready:AtomicBool, jobs:tokio::sync::mpsc::Sender<autopilot::Job>, self_jobs:tokio::sync::mpsc::Sender<organizer::SelfJob>, history_jobs:tokio::sync::mpsc::Sender<history::Job>, client:Arc<Client>, errors:Arc<AtomicU64> }
impl EventHandler for Observer {
    fn handle_event(&self,event:Arc<Event>) {
        match &*event {
            Event::Connected(_) => { ops_log::emit("whatsapp","connection","connected",1,0); autopilot::transition_ready(&self.live_ready,autopilot::ReadinessEvent::Connected); self.connected.store(true,Ordering::Release);events::publish("connection"); if let Ok(mut q)=self.qr.lock(){*q=None;} }
            Event::Disconnected(_) | Event::LoggedOut(_) => {
                ops_log::emit("whatsapp","connection","disconnected",1,0); autopilot::transition_ready(&self.live_ready,autopilot::ReadinessEvent::Interrupted);self.connected.store(false,Ordering::Release);events::publish("connection");
                if let Ok(mut q)=self.qr.lock(){*q=None;}
                if let Ok(mut o)=self.offers.lock(){o.clear();}
            }
            Event::HistorySync(_)=>{
                let job=history::Job{event:event.clone(),own_pn:self.client.pn().map(|j|j.to_string()),own_lid:self.client.lid().map(|j|j.to_string())};
                if self.history_jobs.try_send(job).is_err(){self.errors.fetch_add(1,Ordering::Relaxed);}
            }
            Event::OfflineSyncCompleted(_)=>{autopilot::transition_ready(&self.live_ready,autopilot::ReadinessEvent::OfflineComplete);ops_log::emit("whatsapp","sync","live_gate_open",1,0);
                let client=self.client.clone();let store=self.store.clone();
                tokio::spawn(async move{
                    crate::reads::refresh_groups(&client,&store).await;
                    let last=store.dash_setting("contacts_snapshot_at").ok().and_then(|v|v.as_i64()).unwrap_or(0);
                    if chrono::Utc::now().timestamp()-last>86400{
                        if let Ok(result)=client.resync_app_state([whatsapp_rust::WAPatchName::CriticalUnblockLow],whatsapp_rust::AppStateResyncMode::Snapshot).await{
                            if result.fatal.is_empty()&&result.retryable.is_empty(){let _=store.dash_save("contacts_snapshot_at",&json!(chrono::Utc::now().timestamp()));}
                        }
                    }
                });
            }
            Event::OfflineSyncInterrupted(_)=>{autopilot::transition_ready(&self.live_ready,autopilot::ReadinessEvent::Interrupted);ops_log::emit("whatsapp","sync","live_gate_closed",1,0);}
            Event::Messages(batch) if autopilot::enabled()||learning::enabled()||organizer::self_enabled()=>{
                for m in batch.iter(){
                    if !autopilot::allow_live_event(self.live_ready.load(Ordering::Acquire)&&self.connected.load(Ordering::Acquire),matches!(batch.origin,BatchOrigin::Live),m.info.is_offline){continue}
                    if m.ephemeral_expiration.unwrap_or(0)>0||m.message.is_view_once()||m.message.is_ephemeral(){continue}
                    let chat=m.info.source.chat.to_string();
                    if m.info.source.is_from_me{
                        let base=m.message.get_base_message();
                        if autopilot::enabled()&&(m.message.text_content().is_some()||base.image_message.is_set()||base.audio_message.is_set()||base.video_message.is_set()||base.document_message.is_set()||base.sticker_message.is_set()){
                            let _=self.store.observe_owner_activity(&chat,&m.info.id.to_string(),m.info.timestamp.as_millis() as i64);
                        }
                        if organizer::self_enabled()&&organizer::owner_chat(&self.client,&chat){
                            let focus=self.store.self_focus(&chat).is_ok_and(|v|v.is_some());
                            let media_kind=if base.audio_message.is_set(){"audio"}else if base.image_message.is_set(){"image"}else if base.document_message.is_set(){"document"}else if base.video_message.is_set()||base.sticker_message.is_set(){"unsupported"}else{""};
                            let text=m.message.text_content().unwrap_or("");
                            let marker=if !media_kind.is_empty()&&media_kind!="unsupported"&&focus{media::descriptor(&m.message).map(|d|d.self_marker())}else{None};
                            let accepted=if media_kind.is_empty(){command_engine::accepts(text)||command_engine::custom_candidate(text).is_some()||(focus&&command_engine::natural(text))}else{marker.is_some()&&(media_kind=="audio"||command_engine::natural(text))};
                            if accepted{
                                let _=self.self_jobs.try_send(organizer::SelfJob{chat,id:m.info.id.to_string(),text:text.to_string(),media_kind:media_kind.to_owned(),media_marker:marker,timestamp_ms:m.info.timestamp.as_millis() as i64});
                            }
                        }
                        continue
                    }
                    let group=autopilot::group_chat(&chat);
                    if group{
                        autopilot::group_ingress_note("observed");
                        if let Some(reason)=autopilot::group_ingress_gate(autopilot::enabled(),m.message.text_content().is_some()){autopilot::group_ingress_note(reason);continue}
                        let Ok(p)=self.store.policy(&chat)else{autopilot::group_ingress_note("policy_blocked");continue};
                        if !autopilot::group_policy(&p)||p["paused"]==true||!matches!(p["mode"].as_str(),Some("automatic"|"draft")){autopilot::group_ingress_note("policy_blocked");continue}
                        autopilot::group_ingress_note("seen");
                        let owners=self.client.pn().into_iter().chain(self.client.lid()).map(|j|j.to_string()).collect::<Vec<_>>();
                        let context=m.message.context_info();
                        let mentions=context.map(|ctx|ctx.mentioned_jid.as_slice()).unwrap_or_default();
                        // The stored owner quote proves the exact same-chat message.
                        // A participant identity, when present, must also agree.
                        let quoted_owner=context.is_some_and(|ctx|ctx.stanza_id.as_deref().is_some_and(|id|ctx.participant.as_deref().is_none_or(|sender|autopilot::owner_identity_matches(sender,&owners))&&self.store.group_quote_is_owner(&chat,id).unwrap_or(false)));
                        let addressing=autopilot::group_addressed(m.message.text_content().unwrap_or(""),mentions,quoted_owner,&owners);
                        autopilot::group_ingress_note(addressing);
                        if matches!(addressing,"not_addressed"|"no_identity"){continue}
                    }else if !autopilot::private_chat(&chat){continue}
                    let base=m.message.get_base_message();
                    if m.message.text_content().is_none()&&!base.image_message.is_set()&&!base.audio_message.is_set()&&!base.video_message.is_set()&&!base.document_message.is_set()&&!base.sticker_message.is_set(){continue}
                    let job=autopilot::Job{chat,id:m.info.id.to_string(),timestamp_ms:m.info.timestamp.as_millis() as i64};
                    if !group{let Ok(p)=self.store.policy(&job.chat)else{autopilot::private_ingress_skipped();continue};if !autopilot::private_ingress_eligible(&p,&job,autopilot::enabled(),learning::enabled()){autopilot::private_ingress_skipped();continue}}
                    let queued=if group{self.store.enqueue_group_live(&job)}else{self.store.enqueue_live(&job)};
                    match queued{Ok(true)=>{if group{autopilot::group_ingress_note("enqueued");}let _=self.jobs.try_send(job);},Ok(false)=>{if group{autopilot::group_ingress_note("enqueue_rejected");}},Err(_)=>{if group{autopilot::group_ingress_note("enqueue_rejected");}autopilot::note_drop();self.errors.fetch_add(1,Ordering::Relaxed);}}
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
                let live=self.live_ready.load(Ordering::Acquire)&&self.connected.load(Ordering::Acquire);
                tokio::task::spawn_blocking(move||{if live&&read&&autopilot::enabled(){let _=store.observe_owner_read(&j,ts.as_millis() as i64);}let _=store.read_evidence(&j,read,ts.as_millis() as i64,&id,range);});
            }}
            Event::IncomingCall(call) => {
                if let Ok(mut o)=self.offers.lock(){
                    o.retain(|_,(_,t)|t.elapsed()<Duration::from_secs(30));
                    match &call.action {
                        CallAction::Offer{is_video:false,..} if call.group.is_none() && o.len()<8 => {
                            let id=call.action.call_id().to_string();
                            if let Ok(mut seen)=self.seen_offers.lock(){
                                seen.retain(|_,at|at.elapsed()<Duration::from_secs(90));
                                if seen.len()<128&&!seen.contains_key(&id){
                                    seen.insert(id.clone(),Instant::now());o.insert(id,((**call).clone(),Instant::now()));events::publish("incoming");
                                }
                            }
                        }
                        CallAction::Terminate{call_id,..} => {o.remove(call_id);events::publish("incoming");}
                        _=>{}
                    }
                }
            }
            Event::CallEndedElsewhere(_) => {if let Ok(mut o)=self.offers.lock(){o.clear();}events::publish("incoming");}
            _=>{}
        }
    }
}
async fn auth(State(s):State<Arc<App>>,req:Request,next:Next)->Response {
    let candidate=crate::auth_headers::bearer(req.headers());
    let expected=if matches!(req.uri().path(),"/mcp"|"/mcp/"|"/mcp/compact"|"/mcp/compact/"|"/mcp/adaptive"|"/mcp/adaptive/"|"/mcp/full"|"/mcp/full/"){&s.mcp_token}else{&s.token};
    let valid=candidate.is_some_and(|v| bool::from(v.as_bytes().ct_eq(expected.as_bytes())));
    if !valid {return StatusCode::UNAUTHORIZED.into_response();}
    let mut res=next.run(req).await;
    res.headers_mut().insert(header::CACHE_CONTROL,header::HeaderValue::from_static("no-store"));
    res
}
async fn health(State(s):State<Arc<App>>)->Json<Value> {
    Json(json!({"release":concat!("v",env!("CARGO_PKG_VERSION"),"-native"),"guardian":s.guardian.status(),"session_count":1,"client_running":s.client_running.load(Ordering::Acquire),"connected":s.connected.load(Ordering::Acquire),"writes_enabled":s.writes,"ingest_errors":s.ingest_errors.load(Ordering::Relaxed),"production_ready":false,"mcp_parity":false,"gemini_voice_configured":std::env::var("V12_ENABLE_GEMINI").as_deref()==Ok("1")&&crate::credentials::var("GEMINI_API_KEY").ok().is_some(),"gemini_voice_verified":false}))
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
    // An agent-generated command must never trigger the self-chat interpreter.
    if organizer::owner_chat(&s.client,&jid.to_string()){
        if command_engine::accepts(text)||command_engine::custom_candidate(text).is_some(){return Err(StatusCode::FORBIDDEN)}
        s.store.mark_self_generated(text).map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    }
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
    // Reject forged goal request IDs before reserving their native journal slot.
    if q.request_id.starts_with("goal-"){
        if !mentions.is_empty()||q.quoted_message_id.is_some(){return Err(StatusCode::FORBIDDEN)}
        crate::goals::authorize_claimed_dispatch(&s.store,&q.request_id,&jid.to_string(),&q.text,chrono::Utc::now().timestamp_millis()).map_err(|_|StatusCode::FORBIDDEN)?;
    }
    let payload=outgoing_message(&s,&jid,&q.text,mentions,q.quoted_message_id.as_deref())?;
    let store=s.store.clone();let id=q.request_id.clone();let fp2=fp.clone();
    let claimed=tokio::task::spawn_blocking(move||store.claim_bound(&id,&fp2)).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.map_err(|_|StatusCode::CONFLICT)?;
    if !claimed{return Ok(Json(s.store.replay(&q.request_id,&fp).map_err(|_|StatusCode::CONFLICT)?.ok_or(StatusCode::INTERNAL_SERVER_ERROR)?))}
    let chat=jid.to_string();
    let store=s.store.clone();let client=s.client.clone();
    let id=q.request_id;
    if let Err(e)=allow_write(&s){let _=store.finish(&id,"blocked_before_dispatch","");return Err(e)}
    // Detached task finishes the journal even if HTTP client disconnects.
    let live_app=s.clone();
    let task=tokio::spawn(async move {
        // A detached request may have outlived the global pause or connection.
        if let Err(e)=allow_write(&live_app){store.finish(&id,"blocked_before_dispatch","").map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;return Err(e)}
        // Goal-originated sends must still have their exact persisted authorization.
        if crate::goals::authorize_claimed_dispatch(&store,&id,&chat,&q.text,chrono::Utc::now().timestamp_millis()).is_err(){
            store.finish(&id,"blocked_before_dispatch","").map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
            return Err(StatusCode::FORBIDDEN);
        }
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
fn incoming_shared_facts(store:&Store,identities:&[String])->Result<Vec<Value>>{
    let mut facts=Vec::new();
    for record in store.memory_candidates(None)?{
        let d=&record["data"];
        if d["shareable"]!=true||!workspace::current(&record)||!d["allowed_chat_jids"].as_array().is_some_and(|ids|ids.iter().any(|id|id.as_str().is_some_and(|id|identities.iter().any(|j|j==id)))){continue}
        if let Some(text)=d["text"].as_str().filter(|t|!t.is_empty()&&t.len()<=500){
            let label=d["label"].as_str().filter(|l|!l.is_empty()&&l.len()<=100).unwrap_or("owner-approved memory");
            facts.push(json!({"label":label,"text":text,"expires_at":d["valid_until"]}));
            if facts.len()>=12{break}
        }
    }
    Ok(facts)
}
async fn inbound_voice_context(s:&App,peer:&str)->Vec<Value>{
    let mut ids=vec![peer.to_owned()];
    if let Some((pn,lid))=native_ops::verified_identity(s,peer).await{
        if !ids.contains(&pn){ids.push(pn)}if !ids.contains(&lid){ids.push(lid)}
    }
    let mut facts=incoming_shared_facts(&s.store,&ids).unwrap_or_default();
    // Calendar sharing is OFF unless the owner explicitly configures exact recipient
    // IDs and selected calendar aliases. A caller cannot grant access by speaking.
    let allowed=std::env::var("V13_VOICE_CALENDAR_ALLOWLIST").unwrap_or_default();
    let authorized=allowed.split(',').map(str::trim).any(|a|!a.is_empty()&&ids.iter().any(|j|j==a));
    if authorized{
        let provider=std::env::var("V13_VOICE_CALENDAR_PROVIDER").unwrap_or_default();
        let aliases=std::env::var("V13_VOICE_CALENDAR_IDS").unwrap_or_default();
        let aliases=aliases.split(',').map(str::trim).filter(|a|!a.is_empty()).take(5).collect::<Vec<_>>();
        if matches!(provider.as_str(),"google"|"icloud")&&!aliases.is_empty(){
            let now=chrono::Utc::now();let grant=json!({"provider":provider,"calendar_ids":aliases,"start":now.to_rfc3339(),"end":(now+chrono::Duration::days(7)).to_rfc3339()});
            if let Ok(Ok(snapshot))=tokio::time::timeout(Duration::from_secs(4),calendar::call_context(&s.calendar,&grant)).await{facts.push(snapshot);}
        }
    }
    facts
}
fn dial_failure(s:&App,stage:&str,status:StatusCode)->StatusCode{
    // Only fixed stage labels and HTTP status; never log contacts, objectives or secrets.
    eprintln!("outbound call failed: stage={stage} status={}",status.as_u16());
    let _=s.store.dash_save("last_outbound_call_attempt",&json!({"stage":stage,"status":status.as_u16(),"at":chrono::Utc::now().timestamp(),"retry_unknown":false}));
    status
}
// Resolve the exact owner-authorized PN via WhatsApp's contact protocol, never by display name.
async fn verified_dial_peer(s:&App,peer:&Jid)->std::result::Result<Jid,&'static str>{
    async fn lookup(s:&App,peer:&Jid)->std::result::Result<Option<Jid>,&'static str>{
        let Some(entry)=s.client.get_lid_pn_entry(peer).await.map_err(|_|"lid_store_lookup_failed")? else{return Ok(None)};
        if &*entry.phone_number!=peer.user.as_str(){return Err("lid_mapping_conflict")}
        let lid:Jid=format!("{}@lid",entry.lid).parse().map_err(|_|"invalid_provider_lid")?;
        let Some(back)=s.client.get_lid_pn_entry(&lid).await.map_err(|_|"lid_store_lookup_failed")? else{return Ok(None)};
        if back.lid!=entry.lid||back.phone_number!=entry.phone_number{return Err("lid_mapping_conflict")}
        s.store.remember_verified_person(&peer.to_string(),&lid.to_string()).map_err(|_|"lid_mapping_conflict")?;
        Ok(Some(lid))
    }
    if let Some(lid)=lookup(s,peer).await?{return Ok(lid)}
    let contacts=s.client.contacts();
    let _=tokio::time::timeout(Duration::from_secs(8),contacts.is_on_whatsapp(std::slice::from_ref(peer))).await.map_err(|_|"contact_lookup_timeout")?.map_err(|_|"contact_lookup_failed")?;
    if let Some(lid)=lookup(s,peer).await?{return Ok(lid)}
    let signal=s.client.signal();
    let _=tokio::time::timeout(Duration::from_secs(8),signal.get_user_devices(std::slice::from_ref(peer))).await.map_err(|_|"device_lookup_timeout")?.map_err(|_|"device_lookup_failed")?;
    lookup(s,peer).await?.ok_or("provider_lid_unresolved")
}
fn voip_failure_stage(e:&whatsapp_rust::CallError)->&'static str{
    use whatsapp_rust::CallError::*;
    match e{
        MissingDeviceIdentity=>"voip_missing_device_identity",NoDevices=>"voip_no_devices",MissingAudio=>"voip_missing_audio",
        Setup(_)=>"voip_device_or_crypto_setup",Send(_)=>"voip_signaling_send",Connect(_)=>"voip_connection",
        Response(_)=>"voip_signaling_response",ResponseTimeout=>"voip_response_timeout",CallEndedDuringSetup=>"voip_ended_during_setup",
        Media("no known LID for the PN callee; cannot derive media keys")=>"voip_missing_peer_lid",
        Media("no own LID")=>"voip_missing_own_lid",Media(_)=>"voip_media_setup",_=>"voip_other"
    }
}
async fn dial(State(s):State<Arc<App>>,Json(q):Json<Dial>)->ApiResult<Json<Value>>{
    allow_write(&s).map_err(|e|dial_failure(&s,"write_gate",e))?;let duration=q.max_duration_seconds.unwrap_or(180);if !(15..=600).contains(&duration){return Err(StatusCode::BAD_REQUEST)}if !valid_id(&q.request_id){return Err(dial_failure(&s,"invalid_request_id",StatusCode::BAD_REQUEST))}let recipient=normalize_recipient(&q.recipient).map_err(|e|dial_failure(&s,"invalid_recipient",e))?;let peer:Jid=recipient.parse().map_err(|_|dial_failure(&s,"invalid_recipient",StatusCode::BAD_REQUEST))?;
    if !recipient.ends_with("@s.whatsapp.net")||!recipient.split('@').next().is_some_and(|v|v.bytes().all(|b|b.is_ascii_digit())){return Err(dial_failure(&s,"unsupported_recipient_type",StatusCode::BAD_REQUEST))}
    let request_id=format!("call:{}",q.request_id);
    let mut request_args=json!({"recipient":recipient,"objective":q.objective,"duration":duration});
    if let Some(grant)=q.read_context.as_ref(){request_args["read_context"]=grant.clone();}
    let fp=store::fingerprint("call",&request_args);
    if let Some(mut replay)=s.store.replay(&request_id,&fp).map_err(|_|StatusCode::CONFLICT)?{replay["call_id"]=replay["message_id"].clone();return Ok(Json(replay))}
    let mut slot=s.call.lock().await;if slot.is_some(){return Err(dial_failure(&s,"active_call",StatusCode::CONFLICT))}
    let peer=verified_dial_peer(&s,&peer).await.map_err(|stage|dial_failure(&s,stage,StatusCode::UNPROCESSABLE_ENTITY))?;
    let (duration,ring,mut config)=if q.objective.is_some(){s.store.call_budget(duration).map_err(|_|dial_failure(&s,"voice_budget_or_disabled",StatusCode::FORBIDDEN))?}else{(duration.min(180),30,json!({}))};
    if let Some(grant)=q.read_context.as_ref(){if q.objective.is_none(){return Err(StatusCode::BAD_REQUEST)}let mut context=shareable_call_context(&s.store,&recipient,grant).map_err(|_|StatusCode::UNPROCESSABLE_ENTITY)?;
        if let Some(calendar)=grant.get("calendar").filter(|v|!v.is_null()){
            let info=tokio::time::timeout(Duration::from_secs(30),calendar::call_context(&s.calendar,calendar)).await.map_err(|_|StatusCode::GATEWAY_TIMEOUT)?.map_err(|_|StatusCode::BAD_GATEWAY)?;
            context.as_array_mut().ok_or(StatusCode::UNPROCESSABLE_ENTITY)?.push(info);
        }
        config["shareable_context"]=context;}
    if q.objective.is_some(){config["live_model"]=json!(provider_http::selected_model(&s.store,"live").map_err(|_|StatusCode::BAD_GATEWAY)?);}
    let session=match q.objective.as_deref(){Some(o)=>Some(gemini::connect(&s.store,o,&config,duration).await.map_err(|e|if e.to_string().contains("budget")||e.to_string().contains("price"){dial_failure(&s,"provider_budget",StatusCode::TOO_MANY_REQUESTS)}else{dial_failure(&s,"gemini_setup",StatusCode::BAD_GATEWAY)})?),None=>None};
    allow_write(&s)?;
    if !s.store.claim_bound(&request_id,&fp).map_err(|_|StatusCode::CONFLICT)?{let mut v=s.store.replay(&request_id,&fp).map_err(|_|StatusCode::CONFLICT)?.ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;v["call_id"]=v["message_id"].clone();return Ok(Json(v))}
    let (tx,rx)=async_channel::bounded::<Vec<i16>>(3);let (out_tx,out_rx)=async_channel::bounded::<Vec<i16>>(8);
    let flush=rx.clone();
    let voip=s.client.voip();
    let handle=match tokio::time::timeout(Duration::from_secs(30),voip.call(&peer).audio(rx,out_tx).start()).await{Ok(Ok(h))=>h,Err(_)=>{let _=s.store.finish(&request_id,"unknown_no_retry","");return Err(dial_failure(&s,"voip_setup_timeout",StatusCode::GATEWAY_TIMEOUT))},Ok(Err(e))=>{let _=s.store.finish(&request_id,"unknown_no_retry","");return Err(dial_failure(&s,voip_failure_stage(&e),StatusCode::BAD_GATEWAY))}};
    let ai=session.is_some();
    let id=register_call(s.clone(),&mut slot,handle,tx.clone(),out_rx.clone(),ai,&recipient,"outbound",duration).await?;
    let h=slot.as_ref().ok_or(StatusCode::INTERNAL_SERVER_ERROR)?.handle.clone();
    if let Some(session)=session{start_ai(h.clone(),session,out_rx,tx,flush,s.store.clone(),id.clone(),ring);}
    drop(slot);
    // A dormant handle is not proof of relay setup. Catch immediate failure.
    let ended_early=tokio::time::timeout(Duration::from_millis(900),h.wait_ended()).await.is_ok();
    let state=if ended_early&&!h.media_connected(){"ended_before_media"}else{"offer_sent"};
    if s.store.finish(&request_id,state,&id).is_err(){let _=h.terminate().await;return Err(StatusCode::INTERNAL_SERVER_ERROR)}
    let _=s.store.dash_save("last_outbound_call_attempt",&json!({"stage":state,"at":chrono::Utc::now().timestamp(),"call_started":state=="offer_sent","offer_dispatched":true,"retry_unknown":false}));
    Ok(Json(json!({"call_id":id,"state":state,"media_verified":false,"offer_dispatched":true,"retry_unknown":false})))
}
#[derive(Deserialize)]struct Answer{objective:Option<String>}
async fn answer(State(s):State<Arc<App>>,Path(id):Path<String>,Json(q):Json<Answer>)->ApiResult<Json<Value>>{
    answer_impl(s,id,q.objective).await
}
async fn answer_impl(s:Arc<App>,id:String,objective:Option<String>)->ApiResult<Json<Value>>{
    allow_write(&s)?;let mut slot=s.call.lock().await;if slot.is_some(){return Err(StatusCode::CONFLICT)}
    // Take the offer exactly once. Never retry an uncertain accept.
    let (call,offered_at)={let o=s.offers.lock().map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
        o.get(&id).filter(|(_,t)|t.elapsed()<Duration::from_secs(30)).cloned().ok_or(StatusCode::NOT_FOUND)?};
    let (duration,ring,mut config)=if objective.is_some(){s.store.call_budget(600).map_err(|_|{if let Ok(mut offers)=s.offers.lock(){offers.remove(&id);}StatusCode::FORBIDDEN})?}else{(180,30,json!({}))};
    config["call_direction"]=json!("inbound");
    if objective.is_some(){config["shareable_context"]=json!(inbound_voice_context(&s,&call.from.to_string()).await); }
    if objective.is_some(){config["live_model"]=json!(provider_http::selected_model(&s.store,"live").map_err(|_|StatusCode::BAD_GATEWAY)?);}
    let session=match objective.as_deref(){Some(o)=>match tokio::time::timeout(Duration::from_secs(30).saturating_sub(offered_at.elapsed()),gemini::connect(&s.store,o,&config,duration)).await{Ok(Ok(session))=>Some(session),_=>{if let Ok(mut offers)=s.offers.lock(){offers.remove(&id);}return Err(StatusCode::BAD_GATEWAY)}},None=>None};
    // Recheck the live offer after provider setup; a phone answer or manual decision may have removed it.
    if s.offers.lock().map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.remove(&id).is_none()||offered_at.elapsed()>=Duration::from_secs(30){return Err(StatusCode::GONE)}
    allow_write(&s)?;
    let (tx,rx)=async_channel::bounded::<Vec<i16>>(3);let (out_tx,out_rx)=async_channel::bounded::<Vec<i16>>(8);
    let flush=rx.clone();
    let voip=s.client.voip();
    let handle=tokio::time::timeout(Duration::from_secs(30),voip.accept(&call).audio(rx,out_tx).start()).await.map_err(|_|StatusCode::GATEWAY_TIMEOUT)?.map_err(|_|StatusCode::BAD_GATEWAY)?;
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
            r=tokio::time::timeout_at(session.deadline().min(tokio::time::Instant::now()+Duration::from_secs(ring)),async{
                while !handle.media_connected(){tokio::time::sleep(Duration::from_millis(100)).await;}
            })=>r.is_ok()
        };
        if !ready{let _=handle.terminate().await;return}
        tokio::select!{_=handle.wait_ended()=>{},_=gemini::bridge(session,source,sink,flush,store.clone(),call_id.clone())=>{let _=handle.terminate().await;}}
        let _=transcript::summarize(&store,&call_id).await;
    });
}
// Only allowlisted categories from the pinned WhatsApp library. Preserve a
// numeric server status, never the upstream text (which may contain secrets).
fn media_setup_detail(reason:&str)->(&'static str,Option<u16>){
    if let Some(raw)=reason.strip_prefix("the server rejected the offer: "){
        return ("offer_rejected",raw.parse::<u16>().ok().filter(|n|(100..=999).contains(n)))
    }
    // Classify well-known backend/codec preconditions without ever persisting
    // raw provider strings (which can contain identifiers or private payloads).
    let normalized=reason.to_ascii_lowercase();
    for (needle,category) in [
        ("relay has no endpoints","relay_no_endpoints"),
        ("relay endpoint has no ipv4 address","relay_no_ipv4"),
        ("relay endpoint is not a valid ipv4 address","relay_invalid_ipv4"),
        ("relay has no token #","relay_missing_token"),
        ("relay has no <key>","relay_missing_integrity_key"),
        ("unsupported warp mi tag length","relay_unsupported_integrity_tag"),
        ("callkey too short","media_invalid_call_key"),
        ("connection dropped before offer ack","offer_ack_connection_dropped"),
        ("connection changed during call setup","connection_changed"),
        ("relay transport connect failed","relay_transport_connect_failed"),
        ("no relay media transport","relay_transport_unavailable"),
        ("pcm mlow audio requires","media_codec_unavailable"),
        ("pcm audio is supported only","media_codec_unavailable"),
        ("audio format contains a zero","media_invalid_audio_format"),
        ("no voip media backend is installed","media_backend_not_configured"),
    ]{if normalized.contains(needle){return (category,None)}}
    if normalized.contains("no backend") || normalized.contains("backend not configured") {
        return ("media_backend_not_configured",None)
    }
    if normalized.contains("unsupported codec") || normalized.contains("codec unavailable") || normalized.contains("opus codec") {
        return ("media_codec_unavailable",None)
    }
    match reason{
        "the server acked the offer but carried no relay"=>("offer_ack_missing_relay",None),
        "the server did not ack the offer in time"=>("offer_ack_timeout",None),
        "connection dropped during call setup"=>("connection_dropped",None),
        "call_start_cancelled_remote_unconfirmed"=>("setup_cancelled_unconfirmed",None),
        _=>("media_backend_failure",None)
    }
}
fn voice_event_code(event:&whatsapp_rust::voip::CallEvent)->Option<&'static str>{
    use whatsapp_rust::voip::CallEvent::*;
    match event{
        RelayAllocated=>Some("relay_allocated"),MediaConnected=>Some("media_connected"),
        RelayAllocateFailed(_)=>Some("relay_allocate_failed"),RelayAllocateTimedOut=>Some("relay_allocate_timeout"),
        MediaSetupFailed(_)=>Some("media_setup_failed"),RelayReconnectTimedOut=>Some("relay_reconnect_timeout"),
        AudioFormatMismatch{..}=>Some("audio_format_mismatch"),AudioSilent{..}=>Some("audio_silent"),
        AudioReceptionStalled{..}=>Some("audio_reception_stalled"),AudioCodecSourceIsFixed{..}=>Some("audio_codec_mismatch"),
        OutboundMediaDropped{..}=>Some("media_dropped"),Closed(_)=>Some("media_closed"),_=>None
    }
}
async fn record_call_events(handle:Arc<CallHandle>,mut events:whatsapp_rust::voip::CallEvents,store:Arc<Store>,id:String){
    let mut counts=std::collections::BTreeMap::<&'static str,u64>::new();
    let mut setup_detail=None;
    let mut record=|event:&whatsapp_rust::voip::CallEvent|{
        if let Some(code)=voice_event_code(event){let n=counts.entry(code).or_default();*n=n.saturating_add(1);}
        if let whatsapp_rust::voip::CallEvent::MediaSetupFailed(reason)=event{let (category,status)=media_setup_detail(reason);ops_log::emit("voice","media_setup_failed",category,status.unwrap_or(0) as u64,0);setup_detail=Some(json!({"category":category,"server_status":status}));}
    };
    loop{
        tokio::select!{
            _=handle.wait_ended()=>{for _ in 0..64{match events.try_recv(){Ok(e)=>record(&e),Err(_)=>break}}break},
            result=events.recv()=>match result{Ok(e)=>record(&e),Err(_)=>break},
        }
    }
    // Never log raw signaling payloads, audio, peer data or arbitrary error text.
    let diagnostic=json!({"event_counts":counts,"media_setup_detail":setup_detail,"stream_observed":true,"media_connected":handle.media_connected(),
        "audio_audibility_verified":false,"automatic_retry":false});
    let _=tokio::task::spawn_blocking(move||store.dash_save(&format!("voice_signaling:{id}"),&diagnostic)).await;
}
async fn register_call(s:Arc<App>,slot:&mut Option<Call>,handle:CallHandle,input:async_channel::Sender<Vec<i16>>,output:async_channel::Receiver<Vec<i16>>,ai:bool,peer:&str,direction:&str,duration:u64)->ApiResult<String>{
    let id=handle.call_id().to_string();let handle=Arc::new(handle);
    if s.store.new_call(&id,peer,direction,ai).is_err(){let _=handle.terminate().await;return Err(StatusCode::INTERNAL_SERVER_ERROR)}
    *slot=Some(Call{id:id.clone(),handle:handle.clone(),input,output,ai});
    if let Some(events)=handle.take_events(){tokio::spawn(record_call_events(handle.clone(),events,s.store.clone(),id.clone()));}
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
    // Worker modes must precede all service initialization and telemetry.
    if std::env::args().nth(1).as_deref()==Some("restore-file"){
        let source=PathBuf::from(std::env::args().nth(2).context("provide an encrypted archive")?);
        let dest=PathBuf::from(std::env::args().nth(3).context("provide a new restore directory")?);
        println!("{}",external_backup::restore_file(&source,dest)?);
        return Ok(())
    }
    if std::env::args().nth(1).as_deref()==Some("guardian-qualification-test"){return guardian::qualification_test()}
    if std::env::args().nth(1).as_deref()==Some("document-sandbox-test"){return document_sandbox::self_test()}
    if std::env::args().nth(1).as_deref()==Some("document-qualification-test"){return documents::qualification_test()}
    if std::env::args().nth(1).as_deref()==Some("media-sandbox-test"){return media_sandbox::self_test()}
    if std::env::args().nth(1).as_deref()==Some("media-qualification-test"){return media::qualification_test()}
    if std::env::args().nth(1).as_deref()==Some("extract-pdf-worker"){return documents::pdf_worker()}
    if std::env::args().nth(1).as_deref()==Some("extract-office-worker"){return documents::office_worker(&std::env::args().nth(2).context("document type required")?)}
    #[cfg(feature="heap-profile")] let _heap_profile=profiling::heap_profiler();
    #[cfg(feature="tokio-console")] profiling::init_console();
    #[cfg(feature="otel-metrics")] let _otel=profiling::init_otel()?;
    if std::env::args().nth(1).as_deref()==Some("train-bea-personal"){anyhow::bail!("local model training retired by V17 release policy")}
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
    ops_log::emit("runtime","startup","starting",1,0);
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
    credentials::load(&store)?;
    println!("v13: Copilot database opened");
    // Training is an explicit offline CLI, not a production startup task.
    let connected=Arc::new(AtomicBool::new(false));let qr:Qr=Arc::new(Mutex::new(None));let offers:Offers=Arc::new(Mutex::new(HashMap::new()));let ingest_errors=Arc::new(AtomicU64::new(0));
    let qr2=qr.clone();let st=store.clone();let errs=ingest_errors.clone();
    // A 24/7 assistant must not announce itself as the foreground reader.
    // The pinned whatsapp-rust revision supports manual presence on every login.
    let bot=Bot::builder().with_presence_policy(whatsapp_rust::features::PresencePolicy::Manual).with_backend(sqlite)
        .on_qr_code(move |code,ttl|{let qr=qr2.clone();async move{if let Ok(mut q)=qr.lock(){*q=Some((code,Instant::now()+ttl));println!("v13: pairing QR available");}}})
        .on_message(move|ctx|{let st=st.clone();let errs=errs.clone();async move{
            if ctx.ephemeral_expiration.unwrap_or(0)>0||ctx.message.is_view_once()||ctx.message.is_ephemeral(){return;}
            let base=ctx.message.get_base_message();
            let (media,filename)=if base.image_message.is_set(){("image",String::new())}else if base.video_message.is_set(){("video",String::new())}else if base.audio_message.is_set(){("audio",String::new())}else if let Some(d)=base.document_message.as_option(){("document",d.file_name.clone().unwrap_or_default())}else if base.sticker_message.is_set(){("sticker",String::new())}else{("",String::new())};
            let name=ctx.info.push_name.to_string();
            let m=Message{chat:ctx.info.source.chat.to_string(),sender:ctx.info.source.sender.to_string(),id:ctx.info.id.to_string(),timestamp:ctx.info.timestamp.as_millis().to_string(),own:i32::from(ctx.info.source.is_from_me),text:ctx.message.text_content().or_else(||ctx.message.get_caption()).unwrap_or_default().to_string()};
            let descriptor=crate::media::descriptor(&ctx.message);let poll_msg=ctx.message.clone();
            let webhook_live=!ctx.info.is_offline&&!ctx.info.source.is_from_me;
            if !matches!(tokio::task::spawn_blocking(move||{let chat=m.chat.clone();let id=m.id.clone();let sender=m.sender.clone();let ts=m.timestamp.parse::<i64>().unwrap_or(0);st.ingest_meta_event(m,&name,media,&filename,webhook_live)?;st.capture_poll(&poll_msg,&chat,&id,&sender,ts)?;if let Some(d)=descriptor{st.save_descriptor(&chat,&id,&d)?;}Ok::<_,anyhow::Error>(())}).await,Ok(Ok(()))){errs.fetch_add(1,Ordering::Relaxed);}
        }})
        .build().await.map_err(|_|anyhow::anyhow!("WhatsApp client build failed"))?;
    println!("v13: WhatsApp client constructed");
    let client=bot.client();
    let (jobs,job_rx)=tokio::sync::mpsc::channel(64);
    let (self_jobs,self_rx)=tokio::sync::mpsc::channel(16);
    let (history_jobs,history_rx)=tokio::sync::mpsc::channel(4);
    let _history=tokio::spawn(history::run(store.clone(),ingest_errors.clone(),history_rx));
    let _subscription=client.subscribe_handler(Arc::new(Observer{connected:connected.clone(),qr:qr.clone(),offers:offers.clone(),seen_offers:Mutex::new(HashMap::new()),store:store.clone(),live_ready:AtomicBool::new(false),jobs,self_jobs,history_jobs,client:client.clone(),errors:ingest_errors.clone()}));
    let state=Arc::new(App{root:root.clone(),guardian:Arc::new(guardian::Guardian::new(std::env::var("V14_GUARDIAN_RECOVERY").as_deref()==Ok("1"))),calendar:calendar::Calendar::new(root.clone(),store.clone())?,token,mcp_token,client,connected,qr,store,offers,call:AsyncMutex::new(None),writes:std::env::var("V12_ENABLE_WRITES").as_deref()==Ok("1"),ingest_errors,client_running:AtomicBool::new(true)});
    gemini_decisions::qualify_startup(&state.store).await;
    let _guardian_monitor=tokio::spawn(guardian::monitor(state.clone()));
    let _adaptive_feedback=tokio::spawn(guardian::supervise_local(state.clone(),"adaptive_feedback",adaptive_feedback::run));
    let _memory_consolidation=tokio::spawn(guardian::supervise_local(state.clone(),"memory_consolidation",memory_consolidation::run));
    let _memory_backfill=tokio::spawn(guardian::supervise_local(state.clone(),"memory_backfill",memory_backfill::run));
    let _learning_queue=tokio::spawn(guardian::supervise_local(state.clone(),"learning_queue",learning::run));
    let _group_directory=tokio::spawn(guardian::supervise_local(state.clone(),"group_directory",reads::run_group_directory));
    let _backup=tokio::spawn(guardian::supervise_local(state.clone(),"backup_local",|s|async move{backup::scheduled(s.root.clone(),s.guardian.clone()).await}));
    let _push=tokio::spawn(push::run(state.clone()));
    let _bark=tokio::spawn(bark::run(state.clone()));
    let _icloud_contacts=tokio::spawn(guardian::supervise_local(state.clone(),"icloud_contacts",contacts_icloud::run));
    let monitor_state=state.clone();
    let _monitor=tokio::spawn(async move{let mut tick=tokio::time::interval(Duration::from_secs(300));loop{tick.tick().await;let st=monitor_state.store.clone();let connected=monitor_state.connected.load(Ordering::Acquire);let errors=monitor_state.ingest_errors.load(Ordering::Relaxed);let usage=st.provider_usage().unwrap_or(Value::Null);let rss=std::fs::read_to_string("/proc/self/status").ok().and_then(|v|v.lines().find(|l|l.starts_with("VmRSS:")).and_then(|l|l.split_whitespace().nth(1)).and_then(|v|v.parse::<u64>().ok()));println!("v13_monitor connected={connected} ingest_errors={errors} rss_kb={rss:?} provider_requests={} vectors={}",usage["reserved_provider_requests"],usage["cached_memory_vectors"]);}});
    let _auto=tokio::spawn(auto_answer(state.clone()));
    let _autopilot=tokio::spawn(autopilot::run(state.clone(),job_rx));
    let _organizer=tokio::spawn(organizer::run(state.clone()));
    let _proactive=tokio::spawn(guardian::supervise_local(state.clone(),"proactive_shadow",proactive::run));
    let _goal_dispatch=tokio::spawn(guardian::supervise_local(state.clone(),"goal_dispatch",goals::run_scheduler));
    let _memory_index=tokio::spawn(guardian::supervise_local(state.clone(),"semantic_index",semantic::index_worker));
    let _identity_index=tokio::spawn(people::identity_worker(state.clone()));
    let _style_training=tokio::spawn(guardian::supervise_local(state.clone(),"style_training",style_training::run));
    let _calendar_availability=tokio::spawn(guardian::supervise_local(state.clone(),"calendar_availability",calendar::availability_worker));
    let _selfchat=tokio::spawn(organizer::run_self(state.clone(),self_rx));
    let _webhook=tokio::spawn(webhook::run(state.store.clone()));
    struct AbortWorkers(Vec<tokio::task::AbortHandle>);impl Drop for AbortWorkers{fn drop(&mut self){for h in &self.0{h.abort();}}}
    let _workers=AbortWorkers(vec![_webhook.abort_handle(),_history.abort_handle(),_guardian_monitor.abort_handle(),_proactive.abort_handle(),_goal_dispatch.abort_handle(),_adaptive_feedback.abort_handle(),_memory_consolidation.abort_handle(),_memory_backfill.abort_handle(),_learning_queue.abort_handle(),_group_directory.abort_handle(),_backup.abort_handle(),_push.abort_handle(),_monitor.abort_handle(),_auto.abort_handle(),_autopilot.abort_handle(),_organizer.abort_handle(),_memory_index.abort_handle(),_identity_index.abort_handle(),_style_training.abort_handle(),_calendar_availability.abort_handle(),_bark.abort_handle(),_icloud_contacts.abort_handle(),_selfchat.abort_handle()]);
    let app=Router::new().route("/mcp",post(mcp::handle)).route("/mcp/",post(mcp::handle)).route("/mcp/compact",post(mcp::handle)).route("/mcp/compact/",post(mcp::handle)).route("/mcp/adaptive",post(mcp::handle)).route("/mcp/adaptive/",post(mcp::handle)).route("/mcp/full",post(mcp::handle)).route("/mcp/full/",post(mcp::handle)).route("/v12/pair.svg",get(operator::qr_svg)).route("/v12/health",get(health)).route("/v12/pair",get(pairing)).route("/v12/messages",get(recent)).route("/v12/send",post(send)).route("/v12/offers",get(pending_offers)).route("/v12/calls",post(dial)).route("/v12/calls/{id}/accept",post(answer)).route("/v12/calls/{id}/end",post(end)).route("/v12/calls/{id}/audio",post(audio_in).get(audio_out)).layer(axum::extract::DefaultBodyLimit::max(7_000_000)).layer(middleware::from_fn_with_state(state.clone(),auth)).with_state(state.clone()).merge(operator::public_routes()).merge(dashboard::routes(state.clone())).merge(calendar::routes(state.clone())).merge(client_api::routes(state.clone())).merge(rest_api::routes(state.clone())).merge(Router::new().route("/readyz",get(|State(s):State<Arc<App>>|async move{if s.connected.load(Ordering::Acquire){StatusCode::OK}else{StatusCode::SERVICE_UNAVAILABLE}})).with_state(state.clone()));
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

#[cfg(test)]mod outbound_voip_error_tests{use super::*;#[test]fn stable_non_pii_error_categories(){use whatsapp_rust::CallError;assert_eq!(voip_failure_stage(&CallError::MissingDeviceIdentity),"voip_missing_device_identity");assert_eq!(voip_failure_stage(&CallError::NoDevices),"voip_no_devices");assert_eq!(voip_failure_stage(&CallError::Media("no known LID for the PN callee; cannot derive media keys")),"voip_missing_peer_lid");assert_eq!(voip_failure_stage(&CallError::Setup("private payload".into())),"voip_device_or_crypto_setup");}}

#[cfg(test)]mod incoming_voice_scope_tests{use super::*;#[test]fn no_memory_disclosure_without_exact_grant(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();s.save_record("memory",None,json!({"text":"private fixture","confirmed_by_user":true})).unwrap();s.save_record("memory",None,json!({"text":"shared fixture","confirmed_by_user":true,"shareable":true,"allowed_chat_jids":["123@s.whatsapp.net"]})).unwrap();assert!(incoming_shared_facts(&s,&["456@s.whatsapp.net".into()]).unwrap().is_empty());let f=incoming_shared_facts(&s,&["123@s.whatsapp.net".into()]).unwrap();assert_eq!(f.len(),1);assert_eq!(f[0]["text"],"shared fixture");}}

#[cfg(test)]mod routing_store_tests{use super::*;#[test]fn persisted_policy_validation(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();assert_eq!(routing_settings(&st).unwrap()["default_delay"],15);let good=json!({"default_delay":15,"unknown_delay":20,"rules":{"123@lid":"manual","456@s.whatsapp.net":2}});assert_eq!(save_routing(&st,&good).unwrap(),good);assert_eq!(routing_settings(&st).unwrap(),good);assert!(save_routing(&st,&json!({"default_delay":30,"unknown_delay":20,"rules":{}})).is_err());assert!(save_routing(&st,&json!({"default_delay":15,"unknown_delay":20,"rules":{"123@g.us":2}})).is_err());assert_eq!(routing_settings(&st).unwrap(),good);}}

#[cfg(test)]mod voice_event_code_tests{
 use super::*;
 use whatsapp_rust::voip::CallEvent;
 #[test]fn signaling_diagnostics_never_preserve_raw_error_payload(){
  assert_eq!(voice_event_code(&CallEvent::MediaSetupFailed("private fixture".into())),Some("media_setup_failed"));
  assert_eq!(voice_event_code(&CallEvent::RelayAllocateFailed(401)),Some("relay_allocate_failed"));
  assert_eq!(voice_event_code(&CallEvent::MediaConnected),Some("media_connected"));
 }
}

#[cfg(test)]mod media_setup_detail_tests{
 use super::*;
 #[test]fn classify_server_failure_without_retaining_private_payload(){
  assert_eq!(media_setup_detail("the server rejected the offer: 403"),("offer_rejected",Some(403)));
  assert_eq!(media_setup_detail("the server rejected the offer: 403 private fixture"),("offer_rejected",None));
  assert_eq!(media_setup_detail("the server acked the offer but carried no relay"),("offer_ack_missing_relay",None));
  assert_eq!(media_setup_detail("the server did not ack the offer in time"),("offer_ack_timeout",None));
  assert_eq!(media_setup_detail("No backend configured"),("media_backend_not_configured",None));
  assert_eq!(media_setup_detail("unsupported codec: Opus"),("media_codec_unavailable",None));
  assert_eq!(media_setup_detail("call setup failed: relay setup failed: relay has no token #5"),("relay_missing_token",None));
  assert_eq!(media_setup_detail("relay transport connect failed: private address"),("relay_transport_connect_failed",None));
  assert_eq!(media_setup_detail("private fixture"),("media_backend_failure",None));
 }
}


