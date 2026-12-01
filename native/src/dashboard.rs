//! Private, same-origin dashboard adapter for the existing Vercel console.
//! All operations use native v12 state; no upstream or legacy forwarding.
use super::{App,store::Store};
use anyhow::{Result,Context,ensure,bail};
use axum::{Router,Json,extract::State,http::{StatusCode,HeaderMap,header},response::{Response,IntoResponse},routing::post};
use base64::{Engine as _,engine::general_purpose::{URL_SAFE_NO_PAD,STANDARD}};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection,SqliteConnection};
use diesel::sql_types::{Text,BigInt};
use serde_json::{Value,json};
use sha2::{Sha256,Digest};
use std::sync::{Arc,atomic::Ordering};
use subtle::ConstantTimeEq;

const COOKIE:&str="__Host-copilot_session";
const TTL:i64=30*24*60*60;

#[cfg(test)]const ORIGINS:&[&str]=&["https://owner.example.test","https://other.example.test"];
fn now()->i64{chrono::Utc::now().timestamp()}
fn digest(s:&str)->String{format!("{:x}",Sha256::digest(s.as_bytes()))}
fn valid_cookie(s:&str)->bool{s.len()==43&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')}
fn epoch(key:&str)->String{digest(&format!("v12-dashboard:{key}"))}
fn cookie(h:&HeaderMap)->Option<&str>{h.get(header::COOKIE)?.to_str().ok()?.split(';').map(str::trim).find_map(|s|s.strip_prefix("__Host-copilot_session=")).filter(|s|valid_cookie(s))}
fn key(s:&App)->String{std::env::var("DASHBOARD_ACCESS_TOKEN").ok().filter(|v|v.len()>=32).unwrap_or_else(||s.token.clone())}
fn authorized(h:&HeaderMap,k:&str)->bool{h.get(header::AUTHORIZATION).and_then(|v|v.to_str().ok()).and_then(|v|v.strip_prefix("Bearer ")).is_some_and(|v|bool::from(v.as_bytes().ct_eq(k.as_bytes())))}
#[derive(QueryableByName)]struct TextRow{#[diesel(sql_type=Text)]value:String}
#[derive(QueryableByName)]struct PolicyRow{#[diesel(sql_type=Text)]jid:String,#[diesel(sql_type=Text)]payload:String,#[diesel(sql_type=Text)]name:String}
#[derive(QueryableByName)]struct EventRow{#[diesel(sql_type=Text)]chat:String,#[diesel(sql_type=Text)]mid:String,#[diesel(sql_type=Text)]state:String,#[diesel(sql_type=Text)]reply:String,#[diesel(sql_type=Text)]reason:String,#[diesel(sql_type=BigInt)]created_ms:i64,#[diesel(sql_type=BigInt)]updated_ms:i64}
fn session_table(c:&mut SqliteConnection)->Result<()>{
    sql_query("CREATE TABLE IF NOT EXISTS dashboard_sessions(digest TEXT PRIMARY KEY,origin TEXT NOT NULL,epoch TEXT NOT NULL,expires INTEGER NOT NULL,created INTEGER NOT NULL)").execute(c)?;Ok(())
}
impl Store{
    fn dashboard_issue(&self,origin:&str,key:&str,old:Option<&str>)->Result<String>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        session_table(&mut c)?;
        let token=URL_SAFE_NO_PAD.encode(rand::random::<[u8;32]>());
        c.transaction::<(),anyhow::Error,_>(|c|{
            sql_query("DELETE FROM dashboard_sessions WHERE expires<=? OR epoch<>?").bind::<BigInt,_>(now()).bind::<Text,_>(epoch(key)).execute(c)?;
            if let Some(old)=old{sql_query("DELETE FROM dashboard_sessions WHERE digest=? AND origin=?").bind::<Text,_>(digest(old)).bind::<Text,_>(origin).execute(c)?;}
            sql_query("INSERT INTO dashboard_sessions VALUES(?,?,?,?,?)").bind::<Text,_>(digest(&token)).bind::<Text,_>(origin).bind::<Text,_>(epoch(key)).bind::<BigInt,_>(now()+TTL).bind::<BigInt,_>(now()).execute(c)?;
            sql_query("DELETE FROM dashboard_sessions WHERE digest IN (SELECT digest FROM dashboard_sessions ORDER BY created DESC,rowid DESC LIMIT -1 OFFSET 30)").execute(c)?;
            Ok(())
        })?;
        Ok(token)
    }
    fn dashboard_valid(&self,origin:&str,key:&str,token:Option<&str>)->Result<bool>{
        let Some(token)=token.filter(|s|valid_cookie(s))else{return Ok(false)};
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;session_table(&mut c)?;
        Ok(!sql_query("SELECT digest AS value FROM dashboard_sessions WHERE digest=? AND origin=? AND epoch=? AND expires>?").bind::<Text,_>(digest(token)).bind::<Text,_>(origin).bind::<Text,_>(epoch(key)).bind::<BigInt,_>(now()).load::<TextRow>(&mut *c)?.is_empty())
    }
    fn dashboard_revoke(&self,origin:&str,token:Option<&str>)->Result<()>{
        if let Some(token)=token{let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;session_table(&mut c)?;sql_query("DELETE FROM dashboard_sessions WHERE digest=? AND origin=?").bind::<Text,_>(digest(token)).bind::<Text,_>(origin).execute(&mut *c)?;}
        Ok(())
    }
    pub(crate) fn dash_setting(&self,k:&str)->Result<Value>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query("SELECT value FROM settings WHERE key=?").bind::<Text,_>(format!("dashboard:{k}")).load::<TextRow>(&mut *c)?;
        Ok(rows.first().map(|r|serde_json::from_str(&r.value)).transpose()?.unwrap_or(Value::Null))
    }
    pub(crate) fn dash_save(&self,k:&str,v:&Value)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO settings(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value").bind::<Text,_>(format!("dashboard:{k}")).bind::<Text,_>(v.to_string()).execute(&mut *c)?;Ok(())
    }
    fn dash_policies(&self)->Result<Vec<Value>>{
        let rows={let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("SELECT p.chat AS jid,p.payload,COALESCE(n.name,p.chat) AS name FROM conversation_policies p LEFT JOIN chat_names n ON n.jid=p.chat ORDER BY p.chat LIMIT 200").load::<PolicyRow>(&mut *c)?};
        rows.into_iter().map(|r|{let p:Value=serde_json::from_str(&r.payload)?;let ev=self.dash_feed(Some(&r.jid),false)?;let latest=ev.first().map(|v|v["events"][0].clone());Ok(json!({"jid":r.jid,"name":r.name,"mode":p["mode"],"paused":p["paused"],"scope":p["scope"],"latest":latest,"media":p["media_enabled"]==true}))}).collect()
    }
    fn dash_feed(&self,j:Option<&str>,issues_only:bool)->Result<Vec<Value>>{
        let rows={let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("SELECT chat,message_id AS mid,state,reply,reason,created_ms,updated_ms FROM auto_reply_events WHERE (?='' OR chat=?) AND (?='0' OR state IN ('unknown_no_retry','failed_no_retry','blocked_before_dispatch')) ORDER BY updated_ms DESC LIMIT 100").bind::<Text,_>(j.unwrap_or("")).bind::<Text,_>(j.unwrap_or("")).bind::<Text,_>(if issues_only{"1"}else{"0"}).load::<EventRow>(&mut *c)?};
        Ok(rows.into_iter().map(|r|{
            let message=self.context(&r.mid,Some(&r.chat),0,0).ok().map(|v|{let mut m=v["message"].clone();m["preview"]=m["content"].clone();m});
            let media_analysis=self.media_analysis(&r.chat,&r.mid).ok().flatten();
            let state=match r.state.as_str(){"accepted"=>"sent","failed_no_retry"=>"exception","blocked_before_dispatch"=>"blocked","unknown_no_retry"=>"needs_owner",x=>x};
            json!({"jid":r.chat,"mid":r.mid,"state":state,"message":message,"media_analysis":media_analysis,"reply":r.reply,"events":[{"state":state,"reason":r.reason,"at":r.updated_ms as f64/1000.0}],"created":r.created_ms as f64/1000.0,"delivery_verified":false})
        }).collect())
    }
}
fn jid(a:&Value)->Result<String>{
    let raw=a["jid"].as_str().context("chat required")?;
    let canonical=super::normalize_recipient(raw).map_err(|_|anyhow::anyhow!("invalid chat"))?;
    let parsed:whatsapp_rust::Jid=canonical.parse().map_err(|_|anyhow::anyhow!("invalid chat"))?;Ok(parsed.to_string())
}
async fn rpc(s:&Arc<App>,n:&str,a:Value)->Result<Value>{super::mcp::invoke(s.clone(),n,a).await}
async fn voice_settings(s:&Arc<App>)->Result<Value>{
    let mut v=rpc(s,"voice_settings",json!({})).await?;
    let probe=s.store.dash_setting("voice_probe")?;
    let paired=s.connected.load(Ordering::Acquire);
    v["saved_auth"]=json!(paired);
    v["worker_installed"]=json!(true);
    v["key_configured"]=json!(std::env::var_os("GEMINI_API_KEY").is_some());
    v["model"]=json!(std::env::var("GEMINI_LIVE_MODEL").unwrap_or_else(|_|"gemini-3.8-live".into()));
    v["live_model"]=v["model"].clone();
    v["gemini"]=probe;
    v["voice_setup_verified"]=json!(v["gemini"]["ok"]==true);
    v["google_calendar"]=rpc(s,"google_calendar_status",json!({})).await?;
    // Unknown usage is not reported as zero: the native call budget remains authoritative.
    Ok(v)
}
async fn dispatch(s:Arc<App>,a:Value)->Result<Value>{
    let action=a["action"].as_str().context("action required")?;
    match action{
        "session_status"=>Ok(json!({"ok":true})),
        "sticker_catalog"=>crate::stickers::search(&s,&a).await,
        "sticker_save"=>crate::stickers::save(&s,&a).await,
        "sticker_forget"=>s.store.forget_sticker(a["record_id"].as_str().context("sticker id required")?),
        "status"=>{
            let feed=s.store.dash_feed(None,true)?;
            let notifications=rpc(&s,"copilot_records",json!({"kind":"notification","limit":30})).await?;
            let notices=notifications["records"].as_array().into_iter().flatten().map(|r|{let mut d=r["data"].clone();d["id"]=r["record_id"].clone();d}).collect::<Vec<_>>();
            let backup=super::backup::status(&s.root)?;
            let backup=if backup["verified_copy_present"]==true{json!({"ok":true,"at":backup["created_at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok()).map(|v|v.timestamp())})}else{Value::Null};
            Ok(json!({"whatsapp":s.connected.load(Ordering::Acquire),"paused":s.store.pause()?||!s.writes||!super::autopilot::enabled(),"gemini":s.store.dash_setting("gemini_probe")?,"backup":backup,"contacts":s.store.dash_policies()?,"issues":feed,"notifications":notices,"backend":"native_rust","autopilot":super::autopilot::status()}))
        }
        "notifications_ack"=>{let id=a["id"].as_str().context("notification required")?;rpc(&s,"copilot_save",json!({"kind":"notification","record_id":id,"data":{"state":"read"}})).await}
        "contacts"=>{
            let q=a["query"].as_str().unwrap_or("").trim();ensure!(q.len()<=100,"query too long");
            let rows=s.store.contacts(if q.is_empty(){None}else{Some(q)},20)?;
            Ok(json!({"matches":rows.into_iter().map(|mut r|{r["chat_jid"]=r["jid"].clone();r}).collect::<Vec<_>>(),"suggestions":[]}))
        }
        "pause_all"=>{let p=a["paused"].as_bool().context("invalid pause")?;if !p{ensure!(s.writes&&super::autopilot::enabled(),"automation disabled in runtime");}s.store.set_pause(p)?;Ok(json!({"ok":true}))}
        "reply_feed"|"events"=>{let j=if a["jid"].is_string(){Some(jid(&a)?)}else{None};Ok(json!(s.store.dash_feed(j.as_deref(),j.is_none())?))}
        "settings"=>{let j=jid(&a)?;let mut changes=a["changes"].clone();if let Some(media)=a["media"].as_bool(){changes["media_enabled"]=json!(media);}if let Some(reactions)=a.get("approved_reactions"){changes["approved_reactions"]=reactions.clone();}rpc(&s,"update_conversation_settings",json!({"chat_jid":j,"changes":changes})).await}
        "history"=>{let mut v=json!({"chat_jid":jid(&a)?,"limit":25});for k in ["query","before"]{if a[k].is_string(){v[k]=a[k].clone();}}rpc(&s,"extended_list_messages",v).await}
        "recovery_draft"=>{let j=jid(&a)?;let mid=a["mid"].as_str().context("message required")?;let v=s.store.conversation(&j,20)?;ensure!(v["reply_to"]==mid,"message is no longer the active reply target");rpc(&s,"gemini_draft_reply",json!({"recipient":j})).await}
        "agent_preferences"=>{let j=jid(&a)?;let v=s.store.dash_setting(&format!("prefs:{j}"))?;Ok(if v.is_null(){json!({"memory":{},"expressive":true,"test":0})}else{v})}
        "save_agent_preferences"=>{let j=jid(&a)?;let text=a["memory"].as_str().context("memory required")?;let source=a["source"].as_str().context("source required")?;let expressive=a["expressive"].as_bool().context("expressive required")?;ensure!(text.len()<=1600&&source.len()<=180,"preference limit");if !source.is_empty(){s.store.context(source,Some(&j),0,0)?;}let mut p=s.store.dash_setting(&format!("prefs:{j}"))?;if p.is_null(){p=json!({"test":0});}p["memory"]=json!({"text":text,"source":source});p["expressive"]=json!(expressive);s.store.dash_save(&format!("prefs:{j}"),&p)?;Ok(json!({"ok":true}))}
        "style"=>{let j=jid(&a)?;let example=a["example"].as_str().context("example required")?.trim();ensure!(example.len()<=800,"example too long");s.store.dash_save(&format!("style:{j}"),&json!(example))?;Ok(json!({"ok":true}))}
        "start_test"=>{let j=jid(&a)?;let p=s.store.policy(&j)?;ensure!(super::autopilot::enabled()&&s.writes&&!s.store.pause()?&&p["mode"]=="automatic"&&p["paused"]==false,"activate exact chat first");let mut prefs=s.store.dash_setting(&format!("prefs:{j}"))?;if prefs.is_null(){prefs=json!({"memory":{},"expressive":true});}prefs["test"]=json!(now());s.store.dash_save(&format!("prefs:{j}"),&prefs)?;Ok(json!({"ok":true}))}
        "test_results"=>{let j=jid(&a)?;let start=s.store.dash_setting(&format!("prefs:{j}"))?["test"].as_i64().unwrap_or(0);let rows=s.store.dash_feed(Some(&j),false)?;Ok(json!(rows.into_iter().filter(|v|start>0&&v["created"].as_f64().is_some_and(|t|t>=start as f64&&t<(start+900) as f64)).collect::<Vec<_>>()))}
        "reconcile"=>{let j=jid(&a)?;let mid=a["mid"].as_str().context("message required")?;let events=s.store.reply_events(&j,100)?;let entry=events["events"].as_array().into_iter().flatten().find(|e|e["message_id"]==mid);let Some(entry)=entry else{return Ok(json!({"state":"unknown","reconciled":0}))};let remote=entry["remote_message_id"].as_str().unwrap_or("");let proved=!remote.is_empty()&&s.store.context(remote,Some(&j),0,0).is_ok_and(|r|r["message"]["is_from_me"]==true);Ok(json!({"state":if proved{"sent"}else{"unknown"},"reconciled":if proved{1}else{0},"delivery_verified":false}))},
        "backup"=>{let v=super::backup::online(s.root.clone()).await?;Ok(json!({"ok":v["verified_copy_present"],"databases":v["files"].as_array().map(Vec::len),"application_restore_tested":v["application_restore_tested"]}))}
        "probe"=>{let key=std::env::var("GEMINI_API_KEY")?;let model=std::env::var("GEMINI_MODEL").context("Gemini text model not configured")?;ensure!(model.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'.'),"invalid model");let client=reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(std::time::Duration::from_secs(20)).build()?;s.store.provider_reserve("dashboard_probe",1)?;let response=client.post(format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent")).header("x-goog-api-key",key).json(&json!({"contents":[{"parts":[{"text":"Reply only OK."}]}],"generationConfig":{"maxOutputTokens":32}})).send().await?;let ok=response.status().is_success()&&response.json::<Value>().await?.pointer("/candidates/0/content/parts/0/text").and_then(Value::as_str).is_some_and(|t|!t.trim().is_empty());let v=json!({"ok":ok,"at":now()});s.store.dash_save("gemini_probe",&v)?;Ok(v)}
        "voice_overview"=>{let settings=voice_settings(&s).await?;let calls=s.store.calls(None,30)?.into_iter().map(|c|json!({"id":c.call_id,"recipient":c.peer,"created":c.created_ms as f64/1000.0,"state":c.state,"media_verified":c.media_connected!=0})).collect::<Vec<_>>();Ok(json!({"settings":settings,"calls":calls}))}
        "voice_save"=>{let mut changes=a["changes"].clone();if let Some(obj)=changes.as_object_mut(){if let Some(model)=obj.remove("live_model"){let configured=std::env::var("GEMINI_LIVE_MODEL").unwrap_or_else(|_|"gemini-3.8-live".into());ensure!(model.as_str().is_some_and(|v|v.is_empty()||v==configured),"model is configured on the server");}}if changes.as_object().is_some_and(|m|!m.is_empty()){rpc(&s,"update_voice_settings",json!({"changes":changes})).await?;}voice_settings(&s).await}
        "voice_preflight"=>{let v=rpc(&s,"voice_preflight",json!({})).await?;Ok(v["synthetic_probe"].clone())}
        "voice_pair"|"voice_pair_status"=>{
            let paired=s.connected.load(Ordering::Acquire);let q=s.qr.lock().map_err(|_|anyhow::anyhow!("QR unavailable"))?;
            let qr=q.as_ref().filter(|(_,t)|*t>std::time::Instant::now()).map(|(text,_)|qrcode::QrCode::new(text.as_bytes()).map(|q|STANDARD.encode(q.render::<qrcode::render::svg::Color>().min_dimensions(320,320).build()))).transpose()?;
            Ok(json!({"paired":paired,"pairing":!paired&&s.client_running.load(Ordering::Acquire),"saved_auth":paired,"qr":qr,"qr_mime":"image/svg+xml"}))
        }
        "voice_start"=>{ensure!(a["confirmed"]==true,"explicit confirmation required");let raw=a["recipient"].as_str().context("recipient required")?;let r=super::normalize_recipient(raw).ok().filter(|v|v.ends_with("@s.whatsapp.net")&&v.split('@').next().is_some_and(|v|v.bytes().all(|b|b.is_ascii_digit())));
            let Some(r)=r else{let rows=s.store.contacts(Some(raw),20)?;return Ok(json!({"status":"recipient_unresolved","candidates":rows.into_iter().map(|mut r|{r["chat_jid"]=r["jid"].clone();r}).collect::<Vec<_>>()}))};
            let mut args=json!({"recipient":r,"objective":a["objective"],"request_id":a["request_id"]});if !a["max_duration_seconds"].is_null(){args["max_duration_seconds"]=a["max_duration_seconds"].clone();}rpc(&s,"start_call",args).await}
        "voice_end"=>rpc(&s,"end_call",json!({"call_id":a["call_id"]})).await,
        "voice_google_status"=>rpc(&s,"google_calendar_status",json!({})).await,
        "voice_google_connect"=>rpc(&s,"google_calendar_connect",json!({})).await,
        "voice_google_disconnect"=>rpc(&s,"google_calendar_disconnect",json!({})).await,
        "push_key"|"push_register"|"push_remove"|"push_test"=>super::push::invoke(&s,action,&a).await,
        _=>bail!("unknown dashboard action")
    }
}
fn response(status:StatusCode,v:Value)->Response{let mut r=(status,Json(v)).into_response();r.headers_mut().insert(header::CACHE_CONTROL,header::HeaderValue::from_static("private, no-store"));r.headers_mut().insert(header::VARY,header::HeaderValue::from_static("Origin, Cookie"));r}
async fn endpoint(State(s):State<Arc<App>>,h:HeaderMap,Json(a):Json<Value>)->Response{
    let origin=h.get(header::ORIGIN).and_then(|v|v.to_str().ok()).unwrap_or("");
    if !std::env::var("DASHBOARD_ORIGIN").ok().is_some_and(|v|v.split(',').map(str::trim).any(|x|!x.is_empty()&&x==origin)){return response(StatusCode::FORBIDDEN,json!({"error":"Origin non autorizzata"}))}
    let k=key(&s);let old=cookie(&h);let action=a["action"].as_str().unwrap_or("");
    if action=="session_login"{
        if !authorized(&h,&k){return response(StatusCode::UNAUTHORIZED,json!({"error":"Chiave di accesso non valida"}))}
        let Ok(token)=s.store.dashboard_issue(origin,&k,old)else{return response(StatusCode::SERVICE_UNAVAILABLE,json!({"error":"Sessione non disponibile"}))};
        let mut r=response(StatusCode::OK,json!({"ok":true,"expires_in":TTL}));
        if let Ok(v)=header::HeaderValue::from_str(&format!("{COOKIE}={token}; Max-Age={TTL}; Path=/; Secure; HttpOnly; SameSite=Strict")){r.headers_mut().insert(header::SET_COOKIE,v);}
        return r;
    }
    if action=="session_logout"{
        let _=s.store.dashboard_revoke(origin,old);let mut r=response(StatusCode::OK,json!({"ok":true}));
        r.headers_mut().insert(header::SET_COOKIE,header::HeaderValue::from_static("__Host-copilot_session=; Max-Age=0; Path=/; Secure; HttpOnly; SameSite=Strict"));return r;
    }
    if !authorized(&h,&k)&&!s.store.dashboard_valid(origin,&k,old).unwrap_or(false){return response(StatusCode::UNAUTHORIZED,json!({"error":"Accesso richiesto"}))}
    match dispatch(s,a).await{Ok(v)=>response(StatusCode::OK,v),Err(_)=>response(StatusCode::UNPROCESSABLE_ENTITY,json!({"error":"Operazione non disponibile nel runtime Rust o parametri non validi"}))}
}
pub fn routes(s:Arc<App>)->Router{Router::new().route("/operator",post(endpoint)).layer(axum::extract::DefaultBodyLimit::max(8192)).with_state(s)}
#[cfg(test)]mod tests{use super::*;#[test]fn sessions_are_revocable_and_bound_to_origin_and_key(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();let key="fixture-key-long-enough-1234567890";let token=s.dashboard_issue(ORIGINS[0],key,None).unwrap();assert!(s.dashboard_valid(ORIGINS[0],key,Some(&token)).unwrap());assert!(!s.dashboard_valid(ORIGINS[1],key,Some(&token)).unwrap());assert!(!s.dashboard_valid(ORIGINS[0],"rotated",Some(&token)).unwrap());s.dashboard_revoke(ORIGINS[0],Some(&token)).unwrap();assert!(!s.dashboard_valid(ORIGINS[0],key,Some(&token)).unwrap());}}
