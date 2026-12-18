//! Private, same-origin dashboard adapter for the existing Vercel console.
//! All operations use native v12 state; no upstream or legacy forwarding.
use super::{App,store::Store};
use anyhow::{Result,Context,ensure,bail};
use axum::{Router,Json,extract::State,http::{StatusCode,HeaderMap,header},response::{Response,IntoResponse},routing::post};
use base64::{Engine as _,engine::general_purpose::{URL_SAFE_NO_PAD,STANDARD}};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection,SqliteConnection};
use diesel::sql_types::{Text,BigInt,Nullable};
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
fn cookie(h:&HeaderMap)->Option<&str>{
 crate::auth_headers::named_cookie(h,COOKIE).filter(|v|valid_cookie(v))
}
fn bootstrap_key(s:&App)->String{std::env::var("DASHBOARD_ACCESS_TOKEN").ok().filter(|v|v.len()>=32).unwrap_or_else(||s.token.clone())}
// The dashboard's password and session epoch are independent from MCP tokens.
#[derive(Clone,QueryableByName)]
struct OwnerAccount{#[diesel(sql_type=Text)]salt:String,#[diesel(sql_type=Text)]hash:String,#[diesel(sql_type=Text)]session_key:String}
const PASSWORD_ROUNDS:std::num::NonZeroU32=std::num::NonZeroU32::new(600_000).unwrap();
// A separately issued, short-lived, single-use enrollment credential never grants dashboard API access.
fn setup_link_valid(h:&HeaderMap,configured:Option<&str>,at:i64)->bool{
    let Some((hash,expires))=configured.and_then(|v|v.split_once(':'))else{return false};
    if hash.len()!=64||!expires.parse::<i64>().is_ok_and(|v|v>at){return false}
    let Some(code)=crate::auth_headers::bearer(h).filter(|v|valid_cookie(v))else{return false};
    bool::from(digest(code).as_bytes().ct_eq(hash.as_bytes()))
}
// Recovery is independent of enrollment and operator credentials. Only the Railway owner can issue a grant.
fn recovery_grant(h:&HeaderMap,configured:Option<&str>,at:i64)->Option<(String,i64)>{
    let (hash,expires)=configured?.split_once(':')?;
    let expires=expires.parse::<i64>().ok()?;
    if expires<=at||expires>at.saturating_add(3600)||!setup_link_valid(h,configured,at){return None}
    Some((hash.to_owned(),expires))
}
fn password_valid(p:&str)->bool{(4..=256).contains(&p.len())&&!p.chars().any(|c|c.is_control())}
const DEVICE_COOKIE:&str="__Host-copilot_device";
fn pin_mode(key:&str)->bool{key.starts_with("pin:")}
fn device_token(key:&str,origin:&str)->String{
    let key=ring::hmac::Key::new(ring::hmac::HMAC_SHA256,key.as_bytes());
    URL_SAFE_NO_PAD.encode(ring::hmac::sign(&key,format!("wacopilot-device-v1:{origin}").as_bytes()).as_ref())
}
fn device_trusted(h:&HeaderMap,key:&str,origin:&str)->bool{
    let expected=device_token(key,origin);
    crate::auth_headers::named_cookie(h,DEVICE_COOKIE).is_some_and(|v|bool::from(v.as_bytes().ct_eq(expected.as_bytes())))
}
fn make_account(password:&str)->Result<OwnerAccount>{
    ensure!(password_valid(password),"password_length");
    let salt=rand::random::<[u8;32]>();let mut hash=[0u8;32];
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256,PASSWORD_ROUNDS,&salt,password.as_bytes(),&mut hash);
    Ok(OwnerAccount{salt:URL_SAFE_NO_PAD.encode(salt),hash:URL_SAFE_NO_PAD.encode(hash),session_key:format!("{}{}",if password.len()<12{"pin:"}else{""},URL_SAFE_NO_PAD.encode(rand::random::<[u8;32]>()))})
}
fn verify_password(a:&OwnerAccount,password:&str)->bool{
    if !password_valid(password){return false}
    let (Ok(salt),Ok(hash))=(URL_SAFE_NO_PAD.decode(&a.salt),URL_SAFE_NO_PAD.decode(&a.hash))else{return false};
    ring::pbkdf2::verify(ring::pbkdf2::PBKDF2_HMAC_SHA256,PASSWORD_ROUNDS,&salt,password.as_bytes(),&hash).is_ok()
}
impl Store{
    fn owner_account(&self)->Result<Option<OwnerAccount>>{let mut c=self.read()?;Ok(sql_query("SELECT salt,hash,session_key FROM dashboard_owner WHERE id=1").load::<OwnerAccount>(&mut *c)?.pop())}
    fn save_owner_account(&self,a:&OwnerAccount,previous:Option<&str>)->Result<bool>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<bool,anyhow::Error,_>(|c|{
            let changed=if let Some(prev)=previous{sql_query("UPDATE dashboard_owner SET salt=?,hash=?,session_key=? WHERE id=1 AND session_key=?").bind::<Text,_>(&a.salt).bind::<Text,_>(&a.hash).bind::<Text,_>(&a.session_key).bind::<Text,_>(prev).execute(c)?}
            else{sql_query("INSERT OR IGNORE INTO dashboard_owner(id,salt,hash,session_key) VALUES(1,?,?,?)").bind::<Text,_>(&a.salt).bind::<Text,_>(&a.hash).bind::<Text,_>(&a.session_key).execute(c)?};
            if changed==1{sql_query("DELETE FROM dashboard_sessions").execute(c)?;sql_query("DELETE FROM dashboard_passkeys").execute(c)?;sql_query("DELETE FROM dashboard_recovery_key").execute(c)?;}Ok(changed==1)
        })
    }
}
impl Store{
    fn recovery_key_configured(&self)->Result<bool>{
        let mut c=self.read()?;
        Ok(!sql_query("SELECT digest AS value FROM dashboard_recovery_key WHERE id=1").load::<TextRow>(&mut *c)?.is_empty())
    }
    fn recovery_key_matches(&self,grant:&str)->Result<bool>{
        let mut c=self.read()?;
        let stored=sql_query("SELECT digest AS value FROM dashboard_recovery_key WHERE id=1").load::<TextRow>(&mut *c)?.pop();
        Ok(stored.is_some_and(|v|bool::from(v.value.as_bytes().ct_eq(grant.as_bytes()))))
    }
    fn issue_recovery_key(&self,previous:&str,origin:&str,session:&str)->Result<String>{
        let code=URL_SAFE_NO_PAD.encode(rand::random::<[u8;32]>());
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<(),anyhow::Error,_>(|c|{
            let owner=sql_query("SELECT session_key AS value FROM dashboard_owner WHERE id=1").load::<TextRow>(c)?.pop();
            ensure!(owner.as_ref().is_some_and(|o|o.value==previous),"owner changed");
            ensure!(!sql_query("SELECT digest AS value FROM dashboard_sessions WHERE digest=? AND origin=? AND epoch=? AND expires>?")
                .bind::<Text,_>(digest(session)).bind::<Text,_>(origin).bind::<Text,_>(epoch(previous)).bind::<BigInt,_>(now()).load::<TextRow>(c)?.is_empty(),"session revoked");
            sql_query("INSERT INTO dashboard_recovery_key(id,digest,created) VALUES(1,?,?) ON CONFLICT(id) DO UPDATE SET digest=excluded.digest,created=excluded.created")
                .bind::<Text,_>(digest(&code)).bind::<BigInt,_>(now()).execute(c)?;
            Ok(())
        })?;
        Ok(code)
    }
    fn recover_owner_account(&self,a:&OwnerAccount,previous:&str,grant:&str,expires:i64)->Result<bool>{
        self.recover_owner(a,previous,grant,Some(expires))
    }
    fn recover_owner(&self,a:&OwnerAccount,previous:&str,grant:&str,expires:Option<i64>)->Result<bool>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        session_table(&mut c)?;
        c.transaction::<bool,anyhow::Error,_>(|c|{
            if let Some(expires)=expires{
                if expires<=now(){return Ok(false)}
                let used=sql_query("INSERT OR IGNORE INTO dashboard_recovery_used(digest,used_at) VALUES(?,?)").bind::<Text,_>(grant).bind::<BigInt,_>(now()).execute(c)?;
                if used!=1{return Ok(false)}
            }else{
                let stored=sql_query("SELECT digest AS value FROM dashboard_recovery_key WHERE id=1").load::<TextRow>(c)?.pop();
                if !stored.is_some_and(|v|bool::from(v.value.as_bytes().ct_eq(grant.as_bytes()))){return Ok(false)}
                sql_query("DELETE FROM dashboard_recovery_key WHERE id=1").execute(c)?;
            }
            let changed=sql_query("UPDATE dashboard_owner SET salt=?,hash=?,session_key=? WHERE id=1 AND session_key=?").bind::<Text,_>(&a.salt).bind::<Text,_>(&a.hash).bind::<Text,_>(&a.session_key).bind::<Text,_>(previous).execute(c)?;
            ensure!(changed==1,"owner changed during recovery");
            sql_query("DELETE FROM dashboard_recovery_key").execute(c)?;
            sql_query("DELETE FROM dashboard_sessions").execute(c)?;
            sql_query("DELETE FROM dashboard_passkeys").execute(c)?;
            Ok(true)
        })
    }
}
fn key(s:&App)->Result<String>{Ok(s.store.owner_account()?.map(|a|a.session_key).unwrap_or_else(||bootstrap_key(s)))}
// One owner, one global authentication lane: cap expensive hashes and repeated guesses.
static AUTH_LANE:tokio::sync::Mutex<Vec<std::time::Instant>>=tokio::sync::Mutex::const_new(Vec::new());
static AUTH_OWNER_LANE:tokio::sync::Mutex<Vec<std::time::Instant>>=tokio::sync::Mutex::const_new(Vec::new());
static CONNECTION_WRITE_LANE:tokio::sync::Mutex<()>=tokio::sync::Mutex::const_new(());
static AUTH_PASSKEY_LANE:tokio::sync::Mutex<Vec<std::time::Instant>>=tokio::sync::Mutex::const_new(Vec::new());
fn authorized(h:&HeaderMap,k:&str)->bool{crate::auth_headers::bearer(h).is_some_and(|v|bool::from(v.as_bytes().ct_eq(k.as_bytes())))}
#[derive(QueryableByName)]struct TextRow{#[diesel(sql_type=Text)]value:String}
#[derive(QueryableByName)]struct PolicyRow{#[diesel(sql_type=Text)]jid:String,#[diesel(sql_type=Text)]payload:String,#[diesel(sql_type=Text)]name:String}
#[derive(QueryableByName)]struct EventRow{#[diesel(sql_type=Text)]chat:String,#[diesel(sql_type=Text)]mid:String,#[diesel(sql_type=Text)]state:String,#[diesel(sql_type=Text)]reply:String,#[diesel(sql_type=Text)]reason:String,#[diesel(sql_type=BigInt)]created_ms:i64,#[diesel(sql_type=BigInt)]updated_ms:i64}
pub(crate) fn session_table(c:&mut SqliteConnection)->Result<()>{
    sql_query("CREATE TABLE IF NOT EXISTS dashboard_sessions(digest TEXT PRIMARY KEY,origin TEXT NOT NULL,epoch TEXT NOT NULL,expires INTEGER NOT NULL,created INTEGER NOT NULL)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS dashboard_auth_attempts(seq INTEGER PRIMARY KEY AUTOINCREMENT,lane TEXT NOT NULL,at_ms INTEGER NOT NULL)").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS dashboard_auth_attempts_lane ON dashboard_auth_attempts(lane,at_ms)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS dashboard_owner(id INTEGER PRIMARY KEY CHECK(id=1),salt TEXT NOT NULL,hash TEXT NOT NULL,session_key TEXT NOT NULL)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS dashboard_recovery_used(digest TEXT PRIMARY KEY,used_at INTEGER NOT NULL)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS dashboard_recovery_key(id INTEGER PRIMARY KEY CHECK(id=1),digest TEXT NOT NULL,created INTEGER NOT NULL)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS dashboard_passkeys(origin TEXT NOT NULL,epoch TEXT NOT NULL,payload TEXT NOT NULL,PRIMARY KEY(origin,epoch))").execute(c)?;Ok(())
}
impl Store{
    // Persist admission before expensive password/WebAuthn operations. A process
    // restart or a cancelled HTTP request cannot reset the attempt budget.
    fn reserve_auth_attempt(&self,lane:&str,at:i64)->Result<bool>{
        ensure!(matches!(lane,"owner"|"password"|"passkey"|"connection"),"invalid authentication lane");
        let mut c=self.0.lock()?;
        c.transaction::<bool,anyhow::Error,_>(|c|{
            sql_query("DELETE FROM dashboard_auth_attempts WHERE at_ms<=?").bind::<BigInt,_>(at.saturating_sub(60_000)).execute(c)?;
            #[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}
            let n=sql_query("SELECT COUNT(*) AS n FROM dashboard_auth_attempts WHERE lane=?").bind::<Text,_>(lane).get_result::<Count>(c)?.n;
            if n>=6{return Ok(false)}
            sql_query("INSERT INTO dashboard_auth_attempts(lane,at_ms) VALUES(?,?)").bind::<Text,_>(lane).bind::<BigInt,_>(at).execute(c)?;
            Ok(true)
        })
    }
    fn clear_auth_attempts(&self,lane:&str)->Result<()>{
        ensure!(matches!(lane,"owner"|"password"|"passkey"|"connection"),"invalid authentication lane");
        let mut c=self.0.lock()?;
        sql_query("DELETE FROM dashboard_auth_attempts WHERE lane=?").bind::<Text,_>(lane).execute(&mut *c)?;Ok(())
    }
    fn dashboard_issue(&self,origin:&str,key:&str,old:Option<&str>)->Result<String>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        session_table(&mut c)?;
        let token=URL_SAFE_NO_PAD.encode(rand::random::<[u8;32]>());
        c.transaction::<(),anyhow::Error,_>(|c|{
            let owner=sql_query("SELECT session_key AS value FROM dashboard_owner WHERE id=1").load::<TextRow>(c)?.pop();
            ensure!(owner.as_ref().is_none_or(|r|r.value==key),"owner epoch changed");
            sql_query("DELETE FROM dashboard_sessions WHERE expires<=? OR epoch<>?").bind::<BigInt,_>(now()).bind::<Text,_>(epoch(key)).execute(c)?;
            if let Some(old)=old{sql_query("DELETE FROM dashboard_sessions WHERE digest=? AND origin=?").bind::<Text,_>(digest(old)).bind::<Text,_>(origin).execute(c)?;}
            sql_query("INSERT INTO dashboard_sessions VALUES(?,?,?,?,?)").bind::<Text,_>(digest(&token)).bind::<Text,_>(origin).bind::<Text,_>(epoch(key)).bind::<BigInt,_>(now()+TTL).bind::<BigInt,_>(now()).execute(c)?;
            sql_query("DELETE FROM dashboard_sessions WHERE digest IN (SELECT digest FROM dashboard_sessions ORDER BY created DESC,rowid DESC LIMIT -1 OFFSET 30)").execute(c)?;
            Ok(())
        })?;
        Ok(token)
    }
    fn dashboard_valid(&self,origin:&str,key:&str,token:Option<&str>)->Result<bool>{
        let mut c=self.read()?;
        dashboard_valid_in(&mut c,origin,key,token)
    }
    fn dashboard_revoke(&self,origin:&str,token:Option<&str>)->Result<()>{
        if let Some(token)=token{let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;session_table(&mut c)?;sql_query("DELETE FROM dashboard_sessions WHERE digest=? AND origin=?").bind::<Text,_>(digest(token)).bind::<Text,_>(origin).execute(&mut *c)?;}
        Ok(())
    }
    pub(crate) fn dash_setting(&self,k:&str)->Result<Value>{
        if k=="gemini_model_catalog"{if let Some(value)=self.2.get(){return Ok(value)}}
        let mut c=self.read().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query("SELECT value FROM settings WHERE key=?").bind::<Text,_>(format!("dashboard:{k}")).load::<TextRow>(&mut *c)?;
        let value=rows.first().map(|r|serde_json::from_str(&r.value)).transpose()?.unwrap_or(Value::Null);
        if k=="gemini_model_catalog"{self.2.put(&value);}
        Ok(value)
    }
    pub(crate) fn dash_save(&self,k:&str,v:&Value)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("INSERT INTO settings(key,value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value").bind::<Text,_>(format!("dashboard:{k}")).bind::<Text,_>(v.to_string()).execute(&mut *c)?;if k=="gemini_model_catalog"{self.2.invalidate();}crate::events::publish(if k.starts_with("voice_live:"){"calls"}else{"settings"});Ok(())
    }
    fn dash_policies(&self)->Result<Vec<Value>>{
        #[derive(QueryableByName)]struct PolicyLatest{#[diesel(sql_type=Text)]jid:String,#[diesel(sql_type=Text)]payload:String,#[diesel(sql_type=Text)]name:String,#[diesel(sql_type=Nullable<Text>)]state:Option<String>,#[diesel(sql_type=Nullable<BigInt>)]updated_ms:Option<i64>,#[diesel(sql_type=BigInt)]last_ms:i64}
        let mut c=self.read()?;
        // Recent direct conversations are useful even when there is no automation rule.
        // Include all existing configured policies; reading a chat does not authorize replies.
        let rows=sql_query("WITH recent AS (SELECT chat,MAX(CAST(timestamp AS INTEGER)) AS last_ms FROM messages WHERE chat LIKE '%@lid' OR chat LIKE '%@s.whatsapp.net' GROUP BY chat ORDER BY last_ms DESC LIMIT 150), ids AS (SELECT chat FROM recent UNION SELECT chat FROM conversation_policies) SELECT ids.chat AS jid,COALESCE(p.payload,'{}') AS payload,COALESCE(NULLIF(s.name,''),NULLIF(n.name,''),ids.chat) AS name,e.state,e.updated_ms,COALESCE(r.last_ms,0) AS last_ms FROM ids LEFT JOIN recent r ON r.chat=ids.chat LEFT JOIN conversation_policies p ON p.chat=ids.chat LEFT JOIN chat_names n ON n.jid=ids.chat LEFT JOIN saved_contacts s ON s.jid=ids.chat LEFT JOIN auto_reply_events e ON e.rowid=(SELECT x.rowid FROM auto_reply_events x WHERE x.chat=ids.chat ORDER BY x.updated_ms DESC LIMIT 1) ORDER BY CASE WHEN p.chat IS NOT NULL THEN 0 ELSE 1 END,COALESCE(r.last_ms,0) DESC LIMIT 300").load::<PolicyLatest>(&mut *c)?;
        rows.into_iter().map(|r|{let p:Value=serde_json::from_str(&r.payload)?;let hold=if p["mode"]=="automatic"{super::live_queue::owner_hold_until(&mut *c,&r.jid,chrono::Utc::now().timestamp_millis())?}else{0};let latest=r.state.map(|state|json!({"state":match state.as_str(){"accepted"=>"sent","failed_no_retry"=>"exception","blocked_before_dispatch"=>"blocked","unknown_no_retry"=>"needs_owner",x=>x},"at":r.updated_ms.map(|v|v as f64/1000.0)}));Ok(json!({"jid":r.jid,"name":r.name,"mode":p["mode"].as_str().unwrap_or("on_request"),"paused":p["paused"]==true,"owner_active_until":hold as f64/1000.0,"scope":p["scope"],"latest":latest,"last_interaction":if r.last_ms>100_000_000_000{r.last_ms as f64/1000.0}else{r.last_ms as f64},"media":p["media_enabled"]==true}))}).collect()
    }
    fn dash_feed(&self,j:Option<&str>,issues_only:bool)->Result<Vec<Value>>{
        let rows={let mut c=self.read().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        sql_query("SELECT chat,message_id AS mid,state,reply,reason,created_ms,updated_ms FROM auto_reply_events WHERE (?='' OR chat=?) AND (?='0' OR state IN ('unknown_no_retry','failed_no_retry','blocked_before_dispatch','needs_owner','expired') OR (?='1' AND reason='media_permission_or_provider_disabled')) ORDER BY updated_ms DESC LIMIT 100").bind::<Text,_>(j.unwrap_or("")).bind::<Text,_>(j.unwrap_or("")).bind::<Text,_>(if issues_only{"1"}else{"0"}).bind::<Text,_>(if issues_only{"1"}else{"0"}).load::<EventRow>(&mut *c)?};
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
    v["backend_release"]=json!(concat!("v",env!("CARGO_PKG_VERSION"),"-native"));
    v["reasoning_model"]=json!(super::provider_http::expert_model(&s.store,false).ok());
    v["live_call_verified"]=json!(s.store.calls(None,100)?.iter().any(|c|c.media_connected!=0));
    v["capabilities"]=json!({"public_reasoning":true,"public_search":true,"scoped_memory":true,"calendar_slots":true,"incoming_calendar_configured":std::env::var("V13_VOICE_CALENDAR_ALLOWLIST").is_ok_and(|v|!v.trim().is_empty()),"raw_audio_saved":false,"live_transcript":true});
    let paired=s.connected.load(Ordering::Acquire);
    v["saved_auth"]=json!(paired);
    v["worker_installed"]=json!(true);
    v["key_configured"]=json!(std::env::var_os("GEMINI_API_KEY").is_some());
    v["model"]=json!(super::provider_http::selected_model(&s.store,"live")?);
    v["live_model"]=v["model"].clone();
    v["gemini"]=probe;
    v["voice_setup_verified"]=json!(v["gemini"]["ok"]==true);
    v["google_calendar"]=rpc(s,"google_calendar_status",json!({})).await?;
    // Unknown usage is not reported as zero: the native call budget remains authoritative.
    Ok(v)
}
async fn dashboard_calls(s:&App)->Result<Vec<Value>>{
    let active=s.call.lock().await.as_ref().map(|c|c.id.clone());
    let rows=s.store.calls(None,30)?;
    let mut db=s.store.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
    rows.into_iter().map(|c|{
        let name=sql_query("SELECT name AS value FROM chat_names WHERE jid=? LIMIT 1").bind::<Text,_>(&c.peer).load::<TextRow>(&mut *db)?.pop().map(|r|r.value);
        let live=c.ended_ms.is_none()&&active.as_deref()==Some(c.call_id.as_str());
        Ok(json!({"id":c.call_id,"recipient":c.peer,"name":name,"direction":c.direction,"ai":c.ai!=0,"created":c.created_ms as f64/1000.0,"ended":c.ended_ms.map(|v|v as f64/1000.0),"active":live,"state":if c.ended_ms.is_none()&&!live{"unknown_no_retry"}else{c.state.as_str()},"media_verified":c.media_connected!=0}))
    }).collect()
}
async fn dispatch(s:Arc<App>,a:Value)->Result<Value>{
    let action=a["action"].as_str().context("action required")?;
    match action{
        "integrator_webhook_list"|"integrator_webhook_save"|"integrator_webhook_remove"=>{
            let root=s.root.clone();
            tokio::task::spawn_blocking(move||crate::webhook::admin(&root,&a,chrono::Utc::now().timestamp())).await?
        }
        "integrator_list"|"integrator_create"|"integrator_rotate"|"integrator_revoke"=>{
            let root=s.root.clone();
            tokio::task::spawn_blocking(move||crate::integrators::admin(&root,&a,chrono::Utc::now().timestamp())).await?
        }
        "blind_review_next"=>super::adaptive_feedback::blind_next(&s.store),
        "blind_review_metrics"=>super::adaptive_feedback::blind_metrics(&s.store),
        "blind_review_evaluate"=>{ensure!(a["confirmed"]==true,"explicit evaluation required");super::adaptive_feedback::blind_evaluate(&s,&jid(&a)?,a["mid"].as_str().context("message required")?,a["revision"].as_str().context("revision required")?).await},
        "blind_review_save"=>super::adaptive_feedback::blind_save(&s.store,&jid(&a)?,a["mid"].as_str().context("message required")?,a["revision"].as_str().context("revision required")?,a["label"].as_str().context("label required")?,a["expected_reply"].as_str().unwrap_or("")),
        "decision_feedback_save"=>{
            let chat=jid(&a)?;
            let mid=a["mid"].as_str().context("message required")?;
            let revision=a["event_updated_ms"].as_i64().context("event revision required")?;
            let label=a["label"].as_str().context("feedback label required")?;
            super::adaptive_feedback::save(&s.store,&chat,mid,revision,label)
        }
        "simulate_bea"=>super::autopilot::simulate(&s,&a).await,
        "calendar_today"=>Ok(super::calendar::day_summary(&s.calendar).await),
        "session_status"=>Ok(json!({"ok":true,"password_configured":s.store.owner_account()?.is_some()})),
        "sticker_catalog"=>crate::stickers::search(&s,&a).await,
        "sticker_save"=>crate::stickers::save(&s,&a).await,
        "sticker_forget"=>s.store.forget_sticker(a["record_id"].as_str().context("sticker id required")?),
        "status"=>{
            let feed=s.store.dash_feed(None,true)?;
            let notifications=rpc(&s,"copilot_records",json!({"kind":"notification","limit":30})).await?;
            let notices=notifications["records"].as_array().into_iter().flatten().map(|r|{let mut d=r["data"].clone();d["id"]=r["record_id"].clone();d}).collect::<Vec<_>>();
            let backup=super::backup::status(&s.root)?;
            let backup=if backup["verified_copy_present"]==true{json!({"ok":true,"at":backup["created_at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok()).map(|v|v.timestamp())})}else{Value::Null};
            Ok(json!({"whatsapp":s.connected.load(Ordering::Acquire),"paused":s.store.pause()?||!s.writes||!super::autopilot::enabled(),"gemini":s.store.dash_setting("gemini_probe")?,"backup":backup,"contacts":s.store.dash_policies()?,"issues":feed,"notifications":notices,"backend":"native_rust","backend_release":concat!("v",env!("CARGO_PKG_VERSION"),"-native"),"autopilot":super::autopilot::status()}))
        }
        "today"=>{
            let inbox=rpc(&s,"assistant_inbox",json!({"filter":"needs_reply","limit":40})).await?;
            let pending=rpc(&s,"list_pending_actions",json!({"limit":20})).await?;
            let calls=dashboard_calls(&s).await?;
            let icloud=rpc(&s,"icloud_calendar_status",json!({})).await?;
            let google=rpc(&s,"google_calendar_status",json!({})).await?;
            let work=s.store.records("work",None,None,100)?.into_iter().filter(|r|matches!(r["data"]["state"].as_str(),Some("open"|"waiting"|"snoozed"|"proposed"))).take(20).collect::<Vec<_>>();
            let recent={
                #[derive(QueryableByName)]struct Recent{
                    #[diesel(sql_type=Text)]chat:String,#[diesel(sql_type=Text)]mid:String,
                    #[diesel(sql_type=Text)]state:String,#[diesel(sql_type=Text)]reason:String,
                    #[diesel(sql_type=BigInt)]updated_ms:i64,
                    #[diesel(sql_type=Nullable<Text>)]feedback:Option<String>,
                    #[diesel(sql_type=BigInt)]reviewable:i64
                }
                let mut c=s.store.read()?;
                sql_query("SELECT e.chat,e.message_id AS mid,e.state,e.reason,e.updated_ms,f.label AS feedback,
                    CASE WHEN e.state IN ('accepted','draft_ready','needs_owner','skipped') AND json_extract(p.payload,'$.confirmed_by_user')=1
                    AND json_extract(p.payload,'$.learn_persona')=1 AND COALESCE(json_extract(p.payload,'$.paused'),1)=0
                    AND COALESCE(json_extract(p.payload,'$.legacy_review_required'),0)=0
                    AND EXISTS(SELECT 1 FROM messages m WHERE m.chat=e.chat AND m.id=e.message_id AND m.own=0
                    AND CAST(m.timestamp AS INTEGER)>COALESCE(json_extract(p.payload,'$.activated_ms'),9223372036854775807)) THEN 1 ELSE 0 END AS reviewable
                    FROM auto_reply_events e LEFT JOIN decision_owner_feedback f ON f.chat=e.chat AND f.mid=e.message_id AND f.event_updated_ms=e.updated_ms
                    LEFT JOIN conversation_policies p ON p.chat=e.chat
                    WHERE e.state IN ('accepted','draft_ready','failed_no_retry','unknown_no_retry','blocked_before_dispatch','needs_owner','expired')
                    OR (e.state='skipped' AND e.reason='no_response_needed') ORDER BY e.updated_ms DESC LIMIT 12")
                    .load::<Recent>(&mut *c)?.into_iter().map(|r|json!({"jid":r.chat,"mid":r.mid,"state":r.state,"reason":r.reason,
                    "at":r.updated_ms as f64/1000.0,"event_updated_ms":r.updated_ms,"feedback":r.feedback,"reviewable":r.reviewable!=0&&super::autopilot::private_chat(&r.chat)})).collect::<Vec<_>>()
            };
            let mut items=inbox["items"].as_array().cloned().unwrap_or_default();
            items.sort_by_key(|r|match (r["decision_attention"]["priority"].as_str(),r["decision_attention"]["highlight"].as_bool()){(Some("high"),_)=>0,(_,Some(true))=>1,_=>2});
            let reply=items.iter().filter(|r|r["attention"]["kind"]=="reply").cloned().take(12).collect::<Vec<_>>();
            let review=items.iter().filter(|r|r["attention"]["kind"]=="review").cloned().take(12).collect::<Vec<_>>();
            let ack=items.iter().filter(|r|r["attention"]["kind"]=="acknowledgment").count();
            let today=chrono::Utc::now().with_timezone(&chrono_tz::Europe::Rome).date_naive();
            let calls=calls.into_iter().filter(|r|r["active"]==true||r["created"].as_f64().and_then(|v|chrono::DateTime::from_timestamp(v as i64,0)).is_some_and(|t|t.with_timezone(&chrono_tz::Europe::Rome).date_naive()==today)).take(12).collect::<Vec<_>>();
            Ok(json!({"connected":s.connected.load(Ordering::Acquire),"inbox":inbox,"attention":{"reply":reply,"review":review,"acknowledgments":ack,"bounded":true,"history_complete":false},"work":work,"organizer":super::organizer::status(&s.store),"guardian":s.guardian.status(),"decision_usage":super::gemini_decisions::usage(&s.store).unwrap_or(Value::Null),"provider_usage":s.store.provider_usage().unwrap_or(Value::Null),"system1":json!({"state":"retired","local_models_enabled":false,"routing_authority":false}),"adaptive_feedback":super::adaptive_feedback::status(),"autopilot_health":s.store.autopilot_health()?,"recent_decisions":recent,"actual_auto_replies":s.store.actual_auto_replies(30)?,"pending":pending,"calls":calls,"integrations":{"bark":super::bark::status(&s.store),"contacts":super::contacts_icloud::status(&s.store),"google":google,"icloud":icloud},"paused":s.store.pause()?||!s.writes}))
        }
        "organizer_status"=>Ok(super::organizer::status(&s.store)),
        "organizer_configure"=>super::organizer::configure(&s.store,&a["settings"]),
        "organizer_work_save"=>super::organizer::save_work(&s.store,&a),
        "global_mode"=>super::global_mode::status(&s.store),
        "global_mode_save"=>super::global_mode::save(&s.store,&a),
        "global_mode_profile"=>super::global_mode::profile(&s.store,a["mode"].as_str().context("mode required")?),
        "global_mode_profile_save"=>super::global_mode::save_profile(&s.store,&a),
        "universal_search"=>{
            let q=a["query"].as_str().map(str::trim).filter(|x|!x.is_empty()&&x.len()<=160).context("search term required")?;
            let st=s.store.clone();let search=q.to_owned();
            let local=tokio::task::spawn_blocking(move||->Result<Value>{
                let q=search;
                #[derive(QueryableByName)]struct Hit{#[diesel(sql_type=Text)]call_id:String,#[diesel(sql_type=Text)]text:String,#[diesel(sql_type=BigInt)]at_ms:i64}
                let transcript={let mut c=st.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;sql_query("SELECT call_id,text,at_ms FROM call_transcript WHERE instr(lower(text),lower(?))>0 ORDER BY at_ms DESC LIMIT 20").bind::<Text,_>(&q).load::<Hit>(&mut *c)?};
                Ok(json!({"contacts":st.contacts(Some(&q),20)?,"messages":st.query_messages(serde_json::from_value(json!({"query":q,"limit":20}))?)?,"memory":st.records("memory",Some(&q),None,20)?,"transcripts":transcript.into_iter().map(|h|json!({"call_id":h.call_id,"text":h.text,"at_ms":h.at_ms})).collect::<Vec<_>>()}))
            }).await??;
            let mut local=local;if q.len()<=128{if let Ok(r)=rpc(&s,"resolve_contact",json!({"query":q,"limit":20})).await{local["contacts"]=r["contacts"].clone();local["contact_ambiguous"]=r["ambiguous"].clone();}}local["media"]=rpc(&s,"media_search",json!({"query":q,"limit":20})).await.unwrap_or_else(|_|json!({"unavailable":true}));Ok(local)
        }
        "memory_scope"=>{ensure!(a["confirmed"]==true,"explicit scope confirmation required");let k=a["kind"].as_str().context("memory kind required")?;let id=a["record_id"].as_str().context("record required")?;let scope=a["scope"].as_str().context("scope required")?;let r=s.store.memory_scope(k,id,&a["expected_data"],scope)?;super::events::publish("memory");Ok(r)}
        "memory_grant"=>{ensure!(a["confirmed"]==true,"explicit confirmation required");let k=a["kind"].as_str().context("memory kind required")?;let id=a["record_id"].as_str().context("record required")?;let permit=a["permit"].as_bool().context("permit required")?;let r=s.store.memory_grant(k,id,&a["expected_data"],permit)?;super::events::publish("memory");Ok(r)}
        "memory_review_groups"=>{let q=a["query"].as_str().filter(|v|!v.is_empty()&&v.len()<=160);let mut out=s.store.memory_review_groups(q,a["filter"].as_str().unwrap_or("all"),a["page"].as_i64().unwrap_or(0))?;out["status"]=s.store.memory_status()?;out["acquisition"]=crate::memory_backfill::status();Ok(out)}
        "memory_review_list"=>{
            let q=a["query"].as_str().filter(|v|!v.is_empty()&&v.len()<=160);
            let j=a["jid"].as_str().map(crate::normalize_recipient).transpose().map_err(|_|anyhow::anyhow!("invalid chat"))?;
            let filter=a["filter"].as_str().unwrap_or("all");
            // The group key comes from the owner's review-card query. It is
            // an opaque exact database key, not a recipient to canonicalize.
            // Legacy imported groups can be reviewed privately, never granted
            // dispatch authority through this filter.
            let group=memory_review_key(a.get("group_key"))?;
            let mut out=s.store.memory_review_group_page(q,j.as_deref(),filter,a["page"].as_i64().unwrap_or(0),group)?;
            out["status"]=s.store.memory_status()?;
            out["acquisition"]=crate::memory_backfill::status();
            Ok(out)
        }
        "memory_preview"=>{ensure!(a["confirmed"]==true,"explicit owner memory preview required");crate::memory_backfill::preview(&s,&jid(&a)?).await},
        "memory_review_save"=>{let k=a["kind"].as_str().filter(|k|matches!(*k,"memory"|"correction")).context("invalid memory kind")?;let id=a["record_id"].as_str();let decision=a["decision"].as_str().context("decision required")?;let data=match decision{
            "confirm"=>{ensure!(id.is_some(),"record required");json!({"confirmed_by_user":true,"shareable":false})},
            "confirm_use"=>{ensure!(id.is_some()&&a["confirmed"]==true,"explicit exact-chat use approval required");let old=&a["expected_data"];let chat=old["chat_jid"].as_str().context("memory chat required")?;ensure!(old["status"]=="active"&&(crate::autopilot::private_chat(chat)||crate::autopilot::group_chat(chat)),"active exact-chat memory required");if crate::autopilot::group_chat(chat){let p=s.store.policy(chat)?;ensure!(p["confirmed_by_user"]==true&&p["learn_memory"]==true,"group memory permission required");}json!({"confirmed_by_user":true,"shareable":true,"owner_global":false,"allowed_chat_jids":[chat]})},
            "retract"=>{ensure!(id.is_some(),"record required");json!({"status":"retracted","shareable":false})},
            "save"=>{let text=a["text"].as_str().map(str::trim).filter(|v|!v.is_empty()&&v.len()<=8000).context("memory text required")?;if id.is_none()&&k=="memory"{json!({"text":text,"subject":"owner","subject_name":"Owner","confirmed_by_user":true,"shareable":false,"status":"active"})}else{json!({"text":text,"confirmed_by_user":true,"shareable":false,"status":"active"})}},
            _=>bail!("invalid review decision")};
            let expected=if id.is_some(){Some((a["expected_updated_ms"].as_i64().context("memory revision required")?,a.get("expected_data").context("memory snapshot required")?))}else{None};
            let r=s.store.save_record_checked(k,id,data,expected)?;super::events::publish("memory");Ok(r)}
        "favorites"=>Ok(s.store.dash_setting("favorites")?.as_array().cloned().map(Value::Array).unwrap_or_else(||json!([]))),
        "favorite_save"=>{let j=jid(&a)?;ensure!(super::call_routing::direct_identity(&j),"direct contact required");let mut rows=s.store.dash_setting("favorites")?.as_array().cloned().unwrap_or_default();rows.retain(|r|r["jid"]!=j);if a["enabled"]==true{ensure!(rows.len()<30,"favorite limit");let name=a["name"].as_str().filter(|n|!n.trim().is_empty()&&n.len()<=240).context("name required")?;rows.push(json!({"jid":j,"name":name}));}s.store.dash_save("favorites",&json!(rows))?;Ok(json!(rows))}
        "proposal_meetings"=>Ok(json!({"meetings":s.store.records("meeting",None,None,100)?.into_iter().filter(|r|r["data"]["state"]=="confirmed").collect::<Vec<_>>(),"calendar":rpc(&s,"icloud_calendar_status",json!({})).await?})),
        "proposal_meeting_save"=>{ensure!(a["confirmed"]==true,"explicit confirmation required");s.store.save_record("meeting",None,json!({"title":a["title"],"start":a["start"],"end":a["end"],"state":"confirmed"}))},
        "calendar_probe"=>rpc(&s,"icloud_calendar_probe",json!({})).await,
        "calendar_status"=>rpc(&s,"icloud_calendar_status",json!({})).await,
        "notifications_ack"=>{let id=a["id"].as_str().context("notification required")?;rpc(&s,"copilot_save",json!({"kind":"notification","record_id":id,"data":{"state":"read"}})).await}
        "contacts"=>{
            let q=a["query"].as_str().unwrap_or("").trim();ensure!(q.len()<=100,"query too long");
            let (rows,ambiguous)=if q.is_empty(){(s.store.contacts(None,20)?,false)}else{let r=rpc(&s,"resolve_contact",json!({"query":q,"limit":20})).await?;(r["contacts"].as_array().cloned().unwrap_or_default(),r["ambiguous"]==true)};
            Ok(json!({"matches":rows.into_iter().map(|mut r|{r["chat_jid"]=r.get("preferred_chat_jid").cloned().unwrap_or_else(||r["jid"].clone());r}).collect::<Vec<_>>(),"ambiguous":ambiguous,"suggestions":[]}))
        }
        "pause_all"=>{let p=a["paused"].as_bool().context("invalid pause")?;if !p{ensure!(s.writes&&super::autopilot::enabled(),"automation disabled in runtime");}s.store.set_pause(p)?;Ok(json!({"ok":true}))}
        "reply_feed"|"events"=>{let j=if a["jid"].is_string(){Some(jid(&a)?)}else{None};Ok(json!(s.store.dash_feed(j.as_deref(),j.is_none())?))}
        "v18_initiatives"=>crate::proactive::status(&s.store,a["limit"].as_i64().unwrap_or(30),chrono::Utc::now().timestamp_millis()),
        "v18_initiative_dismiss"=>{ensure!(a["confirmed"]==true,"explicit dismissal required");crate::proactive::dismiss(&s.store,a["work_id"].as_str().context("work required")?,a["source_revision"].as_i64().context("revision required")?)},
        "v18_command_status"=>Ok(json!({"self_chat_enabled":crate::organizer::self_enabled(),"commands":["/help","/status","/memory","/why","/start","/stop","/pause","/forget"],"registry":crate::command_engine::catalog_for(&s.store)?,"conversational_focus_minutes":10,"explicit_send_confirmation":true,"voice_draft_instruction":true,"captioned_attachment_draft":true,"typed_confirmation_only":true,"forget_enabled":true,"third_party_actions_require_confirmation":true})),
        "v18_free_reactive_status"=>crate::free_provider::reactive_status(&s.store),
        "v18_free_reactive_save"=>{ensure!(a["confirmed"]==true,"explicit owner provider and exact chat approval required");crate::free_provider::configure_reactive(&s.store,&a).await},
        "v18_free_hold_clear"=>{ensure!(a["confirmed"]==true,"explicit owner cost review required");crate::free_provider::clear_cost_hold(&s.store,&a["expected"])},
        "v18_free_models_status"=>crate::free_provider::status(&s.store),
        "v18_free_models_save"=>{ensure!(a["confirmed"]==true,"explicit owner provider and privacy approval required");crate::free_provider::configure(&s.store,a["expected_revision"].as_i64().context("revision required")?,a["enabled"].as_bool().context("enabled required")?,a["hybrid"].as_bool().unwrap_or(false),&a["candidates"],&a["extractor"],&a["reviewer"]).await},
        "v18_extensions_status"=>crate::command_engine::extension_status(&s.store),
        "v18_extensions_save"=>anyhow::bail!("owner transaction required"),
        "v18_benchmark_runs"=>crate::model_benchmark::runs(&s.store),
        "v18_benchmark_start"=>{ensure!(a["confirmed"]==true,"explicit synthetic benchmark required");crate::model_benchmark::start_run(&s.store,a["model"].as_str().context("model required")?)},
        "v18_benchmark_progress"=>crate::model_benchmark::progress(&s.store,a["run_id"].as_str().context("run required")?),
        "v18_benchmark_advance"=>{ensure!(a["confirmed"]==true,"explicit synthetic benchmark required");crate::model_benchmark::advance(&s.store,a["run_id"].as_str().context("run required")?).await},
        "v18_benchmark_catalog"=>crate::model_benchmark::catalog(&s.store),
        "v18_benchmark_run"=>{ensure!(a["confirmed"]==true,"explicit synthetic benchmark required");let slot=a["slot"].as_u64().context("model slot required")? as usize;let offset=a["offset"].as_u64().context("offset required")? as usize;let limit=a["limit"].as_u64().unwrap_or(1) as usize;crate::model_benchmark::run(&s.store,slot,offset,limit).await},
        "v18_memory_schedule"=>crate::memory_backfill::batch_schedule(&s.store),
        "v18_memory_schedule_save"=>{ensure!(a["confirmed"]==true,"explicit owner schedule required");crate::memory_backfill::save_batch_schedule(&s.store,&a["window"])},
        "v18_release_status"=>{
            let costs=s.store.v18_cost_status()?;
            let vault=crate::credentials::status();
            let calendar=rpc(&s,"icloud_calendar_status",json!({})).await.unwrap_or(Value::Null);
            let benchmark=crate::model_benchmark::catalog(&s.store).unwrap_or(Value::Null);
            Ok(json!({"api_version":18,"release_ready":false,"channel":"development","vault_ready":vault["vault_ready"]==true,"budget_configured":costs["configured"]==true,"memory_free_only":crate::free_provider::free_only_for(&s.store).unwrap_or(true),"self_chat_enabled":crate::organizer::self_enabled(),"icloud_verified":calendar["live_verified"]==true,"benchmark_cases":benchmark["cases"].as_u64().unwrap_or(0),"automatic_initiatives":false}))
        }
        "v18_price_status"=>s.store.v18_price_status(),
        "v18_price_configure"=>{ensure!(a["confirmed"]==true,"explicit owner price ceilings required");s.store.v18_price_configure(&a["prices"],a["expected_revision"].as_i64().context("revision required")?)},
        "v18_cost_attempts"=>s.store.v18_cost_attempts(a["offset"].as_i64().unwrap_or(0)),
        "v18_cost_owner_reconcile"=>{ensure!(a["confirmed"]==true,"explicit external per-request billing review required");s.store.v18_cost_owner_reconcile(a["id"].as_str().context("attempt required")?,a["actual_micros"].as_i64().context("amount required")?,a["expected_charged"].as_i64().context("expected amount required")?,a["receipt"].as_str().context("receipt reference required")?)},
        "v18_cost_status"=>s.store.v18_cost_status(),
        "v18_cost_configure"=>{ensure!(a["confirmed"]==true,"explicit owner monetary budget required");s.store.v18_cost_configure(a["total_micros"].as_i64().context("total required")?,a["audio_micros"].as_i64().context("audio reserve required")?,a["expected_revision"].as_i64().context("revision required")?)},
        "v18_contact_card"=>s.store.v18_contact_card(&jid(&a)?),
        "v18_contact_save"=>{ensure!(a["confirmed"]==true,"explicit owner contact settings required");s.store.v18_contact_save(&jid(&a)?,a["priority"].as_i64().context("priority required")?,a["instructions"].as_str().context("instructions required")?,a["expected_revision"].as_i64().context("revision required")?)},
        "v18_permissions"=>{let j=jid(&a)?;let p=s.store.policy(&j)?;let mut v=crate::permission_engine::summary(&p);v["revision"]=json!(crate::assistant::hash(&p));Ok(v)},
        "v18_replay_cases"=>crate::adaptive_feedback::replay_cases(&s.store,&jid(&a)?,a["limit"].as_i64().unwrap_or(8)),
        "v18_replay_evaluate"=>{ensure!(a["confirmed"]==true,"explicit historical simulation required");crate::adaptive_feedback::replay_evaluate(&s,&jid(&a)?,a["mid"].as_str().context("message required")?,a["revision"].as_str().context("source revision required")?,a["expected_revision"].as_str().context("policy revision required")?,&a["delegations"]).await},
        "v18_permissions_preview"=>{let j=jid(&a)?;let rev=a["expected_revision"].as_str().context("policy revision required")?;crate::permission_engine::preview(&s.store,&j,&a["delegations"],rev,chrono::Utc::now().timestamp_millis())},
        "v18_calendar_preview"=>crate::calendar::preview_slot(&s,&a).await,
        "v18_calendar_simulate"=>{ensure!(a["confirmed"]==true,"explicit calendar simulation required");crate::calendar::simulate_slots(&s,&a).await},
        "v18_projects"=>crate::coordination::list(&s.store),
        "v18_project_detail"=>crate::coordination::detail(&s.store,a["project_id"].as_str().context("project required")?),
        "v18_project_save"=>crate::coordination::save(&s.store,&a),
        "v18_project_work_link"=>crate::coordination::link_work(&s.store,&a),
        "v18_permissions_save"=>{ensure!(a["confirmed"]==true,"explicit owner confirmation required");let j=jid(&a)?;let rev=a["expected_revision"].as_str().context("policy revision required")?;let p=s.store.change_policy_checked(&j,&json!({"delegations":a["delegations"],"confirmed_by_user":true}),Some(rev))?;let mut v=crate::permission_engine::summary(&p);v["revision"]=json!(crate::assistant::hash(&p));Ok(v)},
        "conversation_policy"=>rpc(&s,"conversation_settings",json!({"chat_jid":jid(&a)?})).await,
        "settings"=>{let j=jid(&a)?;let mut changes=a["changes"].clone();if let Some(media)=a["media"].as_bool(){changes["media_enabled"]=json!(media);}if let Some(reactions)=a.get("approved_reactions"){changes["approved_reactions"]=reactions.clone();}
            let mut args=json!({"chat_jid":j,"changes":changes});if let Some(rev)=a["expected_revision"].as_str(){args["expected_revision"]=json!(rev);}
            rpc(&s,"update_conversation_settings",args).await}

        "history"=>{let mut v=json!({"chat_jid":jid(&a)?,"limit":25,"page":a["page"].as_i64().unwrap_or(0)});if let Some(q)=a["query"].as_str().filter(|x|!x.is_empty()){v["query"]=json!(q);}if let Some(date)=a["before"].as_str().filter(|x|!x.is_empty()){
            let date=chrono::NaiveDate::parse_from_str(date,"%Y-%m-%d")?;
            let midnight=chrono::TimeZone::from_local_datetime(&chrono_tz::Europe::Rome,&date.and_hms_opt(0,0,0).context("invalid date")?).single().context("invalid date")?;
            v["before"]=json!(midnight.to_rfc3339());
        }rpc(&s,"extended_list_messages",v).await}
        "history_anchor"=>s.store.history_anchor(&jid(&a)?),
        "history_request"=>{ensure!(a["confirmed"]==true,"explicit owner history request required");let j=jid(&a)?;let mut args=s.store.history_anchor(&j)?;
            ensure!(args["can_request"]==true,"no local message anchor");
            let obj=args.as_object_mut().context("invalid history anchor")?;obj.remove("can_request");obj.remove("history_complete");obj.insert("request_id".into(),a["request_id"].clone());obj.insert("count".into(),json!(50));
            rpc(&s,"extended_request_history",args).await}
        "recovery_draft"=>{let j=jid(&a)?;let mid=a["mid"].as_str().context("message required")?;let v=s.store.conversation(&j,20)?;ensure!(v["reply_to"]==mid,"message is no longer the active reply target");rpc(&s,"gemini_draft_reply",json!({"recipient":j})).await}
        "person_profile"=>{let j=jid(&a)?;ensure!(super::call_routing::direct_identity(&j),"direct contact required");let pair=super::native_ops::verified_identity(&s,&j).await;
            let ids=pair.as_ref().map(|(p,l)|vec![p.clone(),l.clone()]).unwrap_or_else(||vec![j.clone()]);
            let routes=super::routing_settings(&s.store)?;let rules=ids.iter().filter_map(|id|routes["rules"].get(id).cloned()).collect::<Vec<_>>();
            let call_rule=if rules.iter().any(|r|r=="manual"){json!("manual")}else{rules.iter().filter_map(Value::as_u64).max().map(|n|json!(n)).unwrap_or(Value::Null)};
            let records=ids.iter().map(|id|s.store.records("contact",None,Some(id),20)).collect::<Result<Vec<_>>>()?.into_iter().flatten().collect::<Vec<_>>();
            Ok(json!({"jid":j,"person":s.store.known_person(&j)?,"identity_verified":pair.is_some(),"preferred_call_jid":pair.as_ref().map(|(p,_)|p),"call_rule":call_rule,"default_delay":routes["default_delay"],"records":records,"message_policy":s.store.policy(&j)?,"scope":"exact_chat_policy"}))}
        "person_call_rule"=>{let j=jid(&a)?;ensure!(super::call_routing::direct_identity(&j),"direct contact required");let pair=super::native_ops::verified_identity(&s,&j).await;let ids=pair.map(|(p,l)|vec![p,l]).unwrap_or_else(||vec![j.clone()]);let mut settings=super::routing_settings(&s.store)?;let rules=settings["rules"].as_object_mut().context("routing invalid")?;for id in &ids{rules.remove(id);}if !a["rule"].is_null(){rules.insert(ids[0].clone(),a["rule"].clone());}super::save_routing(&s.store,&settings)}
        "person_alias"=>{let j=jid(&a)?;ensure!(super::call_routing::direct_identity(&j),"direct contact required");let (pn,_)=super::native_ops::verified_identity(&s,&j).await.context("contact not verified by WhatsApp")?;let name=a["name"].as_str().filter(|v|!v.trim().is_empty()&&v.len()<=240).context("name required")?;let alias=a["alias"].as_str().map(str::trim).filter(|v|!v.is_empty()&&v.len()<=80&&!v.contains('@')&&!v.chars().any(|c|c.is_control())).context("alias required")?;
            let records=s.store.records("contact",None,Some(&pn),20)?;ensure!(records.len()<=1,"multiple existing contact records require review");let id=records.first().and_then(|r|r["record_id"].as_str());let mut aliases=records.first().and_then(|r|r["data"]["aliases"].as_array()).cloned().unwrap_or_default();if !aliases.iter().any(|x|x.as_str().is_some_and(|x|x.eq_ignore_ascii_case(alias))){ensure!(aliases.len()<20,"alias limit");aliases.push(json!(alias));}s.store.save_record("contact",id,json!({"chat_jid":pn,"name":name,"aliases":aliases,"confirmed_by_user":true}))}
        "today_proposal_execute"=>{
            ensure!(a["confirmed"]==true,"explicit execution confirmation required");
            let call=a["call_id"].as_str().filter(|v|!v.is_empty()&&v.len()<=256).context("call required")?;
            let id=a["action_id"].as_str().filter(|v|!v.is_empty()&&v.len()<=128).context("proposal required")?;
            let proposal=s.store.call_proposals(call)?.into_iter().find(|p|p["action_id"]==id).context("proposal not found")?;
            if !matches!(proposal["state"].as_str(),Some("pending"|"approved")){return Ok(json!({"state":proposal["state"],"executed":false,"must_not_retry":true}))}
            let kind=proposal["proposal"]["kind"].as_str().context("proposal kind missing")?;
            if kind=="follow_up"{let title=a["title"].as_str().context("follow-up title required")?;return s.store.accept_follow_up(call,id,title,&a["due_at"],&a["remind_at"]);}
            let request_id=format!("proposal-{:x}",Sha256::digest(format!("{call}\0{id}").as_bytes()));
            let plan=match kind{
                "message"=>{
                    let recipient=a["recipient"].as_str().filter(|j|super::call_routing::direct_identity(j)).context("exact identity required")?;
                    let text=a["message"].as_str().map(str::trim).filter(|v|!v.is_empty()&&v.len()<=5000).context("message required")?;
                    ensure!(super::allow_write(&s).is_ok(),"WhatsApp writes unavailable");
                    ensure!(super::native_ops::verified_identity(&s,recipient).await.is_some(),"recipient not verified");
                    json!({"kind":"message","recipient":recipient,"message":text,"request_id":request_id})
                }
                "calendar"=>{
                    let alias=a["calendar_alias"].as_str().filter(|v|!v.is_empty()&&v.len()<=64).context("calendar required")?;
                    ensure!(std::env::var("V12_ENABLE_ICLOUD_WRITES").as_deref()==Ok("1"),"calendar writes not enabled");
                    let mut m=if let Some(id)=a["meeting_id"].as_str(){s.store.record("meeting",id)?["data"].clone()}else{a["meeting"].clone()};
                    let title=m["title"].as_str().filter(|v|!v.trim().is_empty()&&v.len()<=512).context("meeting title required")?;
                    let start=chrono::DateTime::parse_from_rfc3339(m["start"].as_str().context("start required")?)?;
                    let end=chrono::DateTime::parse_from_rfc3339(m["end"].as_str().context("end required")?)?;
                    ensure!(end>start&&end.with_timezone(&chrono::Utc)>chrono::Utc::now()&&end-start<=chrono::Duration::days(31),"invalid meeting interval");
                    m=json!({"title":title,"start":start.to_rfc3339(),"end":end.to_rfc3339(),"state":"confirmed"});
                    json!({"kind":"calendar","meeting":m,"calendar_alias":alias,"request_id":request_id})
                }
                _=>bail!("proposal requires manual follow-up")
            };
            let claim=s.store.claim_owner_execution(call,id,&plan)?;
            if claim["new_claim"]!=true{return Ok(json!({"state":claim["state"],"executed":false,"must_not_retry":true}))}
            let outcome=async{
                if kind=="message"{rpc(&s,"extended_send_message",json!({"recipient":plan["recipient"],"message":plan["message"],"request_id":request_id})).await}
                else{
                    let meeting=s.store.save_record("meeting",None,plan["meeting"].clone())?;
                    rpc(&s,"copilot_save",json!({"kind":"meeting","record_id":meeting["record_id"],"data":{"calendar_booking":{"confirmed_by_user":true,"calendar_alias":plan["calendar_alias"],"request_id":request_id}}})).await
                }
            }.await.unwrap_or_else(|_|json!({"state":"unknown_no_retry"}));
            let remote=outcome["message_id"].as_str().or_else(||outcome["external_event_id"].as_str()).unwrap_or("");
            let executed=outcome["state"]=="accepted"&&!remote.is_empty();
            let state=if executed{"executed"}else{"unknown"};
            let result=rpc(&s,"action_resolve",json!({"call_id":call,"action_id":id,"expected_state":"processing","new_state":state,"external_id":if executed{remote}else{""}})).await?;
            super::events::publish("decisions");
            Ok(json!({"state":result["state"],"provider_accepted":executed,"external_id":if executed{remote}else{""},"must_not_retry":true}))
        }
        "today_proposal_review"=>{let next=a["decision"].as_str().filter(|x|matches!(*x,"approved"|"rejected")).context("invalid review decision")?;rpc(&s,"action_resolve",json!({"call_id":a["call_id"],"action_id":a["action_id"],"expected_state":"pending","new_state":next})).await}
        "agent_preferences"=>{let j=jid(&a)?;let v=s.store.dash_setting(&format!("prefs:{j}"))?;Ok(if v.is_null(){json!({"memory":{},"expressive":true,"test":0})}else{v})}
        "save_agent_preferences"=>{let j=jid(&a)?;let text=a["memory"].as_str().context("memory required")?;let source=a["source"].as_str().context("source required")?;let expressive=a["expressive"].as_bool().context("expressive required")?;ensure!(text.len()<=1600&&source.len()<=180,"preference limit");if !source.is_empty(){s.store.context(source,Some(&j),0,0)?;}let mut p=s.store.dash_setting(&format!("prefs:{j}"))?;if p.is_null(){p=json!({"test":0});}p["memory"]=json!({"text":text,"source":source});p["expressive"]=json!(expressive);s.store.dash_save(&format!("prefs:{j}"),&p)?;Ok(json!({"ok":true}))}
        "style"=>{let j=jid(&a)?;let example=a["example"].as_str().context("example required")?.trim();ensure!(example.len()<=800,"example too long");s.store.dash_save(&format!("style:{j}"),&json!(example))?;Ok(json!({"ok":true}))}
        "start_test"=>{let j=jid(&a)?;let p=s.store.policy(&j)?;ensure!(super::autopilot::enabled()&&s.writes&&!s.store.pause()?&&p["mode"]=="automatic"&&p["paused"]==false,"activate exact chat first");let mut prefs=s.store.dash_setting(&format!("prefs:{j}"))?;if prefs.is_null(){prefs=json!({"memory":{},"expressive":true});}prefs["test"]=json!(now());s.store.dash_save(&format!("prefs:{j}"),&prefs)?;Ok(json!({"ok":true}))}
        "test_results"=>{let j=jid(&a)?;let start=s.store.dash_setting(&format!("prefs:{j}"))?["test"].as_i64().unwrap_or(0);let rows=s.store.dash_feed(Some(&j),false)?;Ok(json!(rows.into_iter().filter(|v|start>0&&v["created"].as_f64().is_some_and(|t|t>=start as f64&&t<(start+900) as f64)).collect::<Vec<_>>()))}
        "reconcile"=>{let j=jid(&a)?;let mid=a["mid"].as_str().context("message required")?;let events=s.store.reply_events(&j,100)?;let entry=events["events"].as_array().into_iter().flatten().find(|e|e["message_id"]==mid);let Some(entry)=entry else{return Ok(json!({"state":"unknown","reconciled":0}))};let remote=entry["remote_message_id"].as_str().unwrap_or("");let proved=!remote.is_empty()&&s.store.context(remote,Some(&j),0,0).is_ok_and(|r|r["message"]["is_from_me"]==true);Ok(json!({"state":if proved{"sent"}else{"unknown"},"reconciled":if proved{1}else{0},"delivery_verified":false}))},
        "backup"=>{let v=super::backup::online(s.root.clone()).await?;Ok(json!({"ok":v["verified_copy_present"],"databases":v["files"].as_array().map(Vec::len),"application_restore_tested":v["application_restore_tested"]}))}
        "actual_auto_replies"=>s.store.actual_auto_replies(100),
        "gemini_model_settings"=>super::provider_http::model_settings(&s.store),
        "gemini_model_catalog"=>super::provider_http::refresh_model_catalog(&s.store).await,
        "gemini_model_save"=>super::provider_http::save_selection(&s.store,&a["changes"]).await,
        "gemini_model_test"=>{let role=a["role"].as_str().context("model_selection_invalid")?;let model=a["model"].as_str().context("model_selection_invalid")?;super::provider_http::test_selection(&s.store,role,model).await},
        "probe"=>{let model=super::provider_http::text_model(&s.store)?;let v=super::provider_http::test_selection(&s.store,"text",&model).await?;s.store.dash_save("gemini_probe",&v)?;Ok(v)},
        "voice_overview"=>{let settings=voice_settings(&s).await?;let calls=dashboard_calls(&s).await?;Ok(json!({"settings":settings,"calls":calls}))}
        "voice_live"=>Ok(json!({"calls":dashboard_calls(&s).await?,"server_ms":chrono::Utc::now().timestamp_millis(),"release":concat!("v",env!("CARGO_PKG_VERSION"),"-native")})),
        "voice_incoming"=>Ok(json!({"offers":super::dashboard_pending_offers(&s).await?})),
        "voice_routing"=>super::routing_settings(&s.store),
        "voice_route_save"=>super::save_routing(&s.store,&a["settings"]),
        "voice_incoming_decision"=>{let id=a["call_id"].as_str().filter(|x|!x.is_empty()&&x.len()<=256).context("offer id required")?;let action=a["decision"].as_str().context("decision required")?;super::decide_offer(s,id,action).await},
        "voice_detail"=>{let id=a["call_id"].as_str().filter(|v|!v.is_empty()&&v.len()<=256).context("call id required")?;let rows=s.store.calls(Some(id),1)?;ensure!(!rows.is_empty(),"call not found");let transcript=s.store.transcript(id)?;let proposals=s.store.call_proposals(id)?;let metrics=s.store.dash_setting(&format!("voice_stats:{id}"))?;let live=s.store.dash_setting(&format!("voice_live:{id}"))?;Ok(json!({"call":rows.first(),"transcript":transcript["segments"],"summary":transcript["summary"],"proposals":proposals,"metrics":metrics,"live":live,"raw_audio_saved":false,"transcription_unverified":true}))}
        "voice_save"=>{let mut changes=a["changes"].clone();if let Some(obj)=changes.as_object_mut(){if let Some(model)=obj.remove("live_model"){let configured=super::provider_http::selected_model(&s.store,"live")?;ensure!(model.as_str().is_some_and(|v|v.is_empty()||v==configured),"model is configured on the server");}}if changes.as_object().is_some_and(|m|!m.is_empty()){rpc(&s,"update_voice_settings",json!({"changes":changes})).await?;}voice_settings(&s).await}
        "voice_preflight"=>{let v=rpc(&s,"voice_preflight",json!({})).await?;Ok(v["synthetic_probe"].clone())}
        "voice_pair"|"voice_pair_status"=>{
            let paired=s.connected.load(Ordering::Acquire);let q=s.qr.lock().map_err(|_|anyhow::anyhow!("QR unavailable"))?;
            let qr=q.as_ref().filter(|(_,t)|*t>std::time::Instant::now()).map(|(text,_)|qrcode::QrCode::new(text.as_bytes()).map(|q|STANDARD.encode(q.render::<qrcode::render::svg::Color>().min_dimensions(320,320).build()))).transpose()?;
            Ok(json!({"paired":paired,"pairing":!paired&&s.client_running.load(Ordering::Acquire),"saved_auth":paired,"qr":qr,"qr_mime":"image/svg+xml"}))
        }
        "voice_start"=>{ensure!(a["confirmed"]==true,"explicit confirmation required");let raw=a["recipient"].as_str().context("recipient required")?;
            let mut args=json!({"recipient":raw,"objective":a["objective"],"request_id":a["request_id"]});if !a["max_duration_seconds"].is_null(){args["max_duration_seconds"]=a["max_duration_seconds"].clone();}rpc(&s,"start_call",args).await}
        "voice_end"=>rpc(&s,"end_call",json!({"call_id":a["call_id"]})).await,
        "voice_google_status"=>rpc(&s,"google_calendar_status",json!({})).await,
        "voice_google_connect"=>rpc(&s,"google_calendar_connect",json!({})).await,
        "voice_google_disconnect"=>rpc(&s,"google_calendar_disconnect",json!({})).await,
        "push_status"|"push_device_status"|"push_key"|"push_register"|"push_remove"|"push_test"=>super::push::invoke(&s,action,&a).await,
        "bark_status"|"bark_save"|"bark_test"=>super::bark::invoke(&s,action,&a).await,
        "icloud_contacts_status"|"icloud_contacts_save"|"icloud_contacts_sync"=>super::contacts_icloud::invoke(s,action,&a).await,
        _=>bail!("unknown dashboard action")
    }
}
fn response(status:StatusCode,v:Value)->Response{let mut r=(status,Json(v)).into_response();r.headers_mut().insert(header::CACHE_CONTROL,header::HeaderValue::from_static("private, no-store"));r.headers_mut().insert(header::VARY,header::HeaderValue::from_static("Origin, Cookie"));r}
fn canonical_https_origin(origin:&str)->bool{reqwest::Url::parse(origin).is_ok_and(|u|u.scheme()=="https"&&u.host_str().is_some()&&u.username().is_empty()&&u.password().is_none()&&u.origin().ascii_serialization()==origin)}
fn origin_allowed(origin:&str)->bool{
    if !canonical_https_origin(origin){return false}
    #[cfg(test)]
    if origin=="https://auth-fixture.example.test"{return true}
    std::env::var("DASHBOARD_ORIGIN").ok().is_some_and(|v|v.split(',').map(str::trim).any(|x|!x.is_empty()&&x==origin))
}
async fn endpoint(State(s):State<Arc<App>>,h:HeaderMap,Json(a):Json<Value>)->Response{
    let _measure=super::telemetry::Measure::new(&super::telemetry::DASHBOARD);
    let mut origins=h.get_all(header::ORIGIN).iter();
    let origin=origins.next().and_then(|v|v.to_str().ok()).unwrap_or("");
    if origins.next().is_some(){return response(StatusCode::FORBIDDEN,json!({"error":"Origin non autorizzata"}))}
    if !origin_allowed(origin){return response(StatusCode::FORBIDDEN,json!({"error":"Origin non autorizzata"}))}
    let account=match s.store.owner_account(){Ok(a)=>a,Err(_)=>return response(StatusCode::SERVICE_UNAVAILABLE,json!({"error":"Accesso temporaneamente non disponibile"}))};
    let k=account.as_ref().map(|a|a.session_key.clone()).unwrap_or_else(||bootstrap_key(&s));
    let old=cookie(&h);let action=a["action"].as_str().unwrap_or("");
    let session=s.store.dashboard_valid(origin,&k,old).unwrap_or(false);
    let legacy=account.is_none()&&authorized(&h,&k);
    if action=="account_status"{let (enabled,count)=passkeys::status(&s.store,origin,account.as_ref());return response(StatusCode::OK,json!({"password_configured":account.is_some(),"authenticated":session,"passkeys_enabled":enabled,"passkey_count":count,"recovery_key_configured":session&&s.store.recovery_key_configured().unwrap_or(false)}))}
    if matches!(action,"passkey_register_begin"|"passkey_register_finish"|"passkey_login_begin"|"passkey_login_finish"|"passkey_recover_begin"|"passkey_recover_finish"){
        return match passkeys::handle(&s,&a,origin,account.as_ref(),session,old).await{Ok(r)=>r,Err(_)=>response(StatusCode::UNAUTHORIZED,json!({"error":"Passkey non disponibile o verifica non riuscita. Riprova o usa la password."}))};
    }
    if matches!(action,"session_login"|"account_setup"|"account_change"|"account_recover"|"recovery_key_issue"){
        let denied=||response(StatusCode::UNAUTHORIZED,json!({"error":"Credenziali non valide"}));
        // Setup is one-time and needs the existing owner credential or an authenticated session.
        let enrollment=action=="account_setup"&&account.is_none()&&setup_link_valid(&h,std::env::var("WACOPILOT_OWNER_SETUP_SHA256").ok().as_deref(),now());
        if action=="account_setup"&&(account.is_some()||!(session||legacy||enrollment)){return denied()}
        if matches!(action,"account_change"|"recovery_key_issue")&&(!session||account.is_none()){return denied()}
        // Reject untrusted-device PIN attempts and invalid high-entropy recovery
        // proofs before consuming the scarce password hashing lane.
        if action=="session_login"{
            if let Some(acc)=account.as_ref(){
                if pin_mode(&acc.session_key)&&!device_trusted(&h,&acc.session_key,origin){
                    return response(StatusCode::FORBIDDEN,json!({"error":"PIN utilizzabile solo sul dispositivo attivato. Per un nuovo dispositivo serve una nuova attivazione."}))
                }
            }else if !legacy{return denied()}
        }
        if action=="account_recover"{
            if account.is_none(){return denied()}
            let Some(code)=crate::auth_headers::bearer(&h).filter(|v|valid_cookie(v))else{return denied()};
            let emergency=recovery_grant(&h,std::env::var("WACOPILOT_OWNER_RECOVERY_SHA256").ok().as_deref(),now());
            if emergency.is_none()&&!s.store.recovery_key_matches(&digest(code)).unwrap_or(false){return denied()}
        }
        let trusted=session||legacy||enrollment||action=="account_recover"||account.as_ref().is_some_and(|acc|device_trusted(&h,&acc.session_key,origin));
        let lane_name=if trusted{"owner"}else{"password"};
        let lane=if trusted{&AUTH_OWNER_LANE}else{&AUTH_LANE};
        let Ok(mut lane)=lane.try_lock()else{return response(StatusCode::TOO_MANY_REQUESTS,json!({"error":"Riprova tra qualche secondo"}))};
        lane.retain(|t|t.elapsed()<std::time::Duration::from_secs(60));
        if lane.len()>=6{return response(StatusCode::TOO_MANY_REQUESTS,json!({"error":"Troppi tentativi. Riprova tra un minuto."}))}
        if !s.store.reserve_auth_attempt(lane_name,chrono::Utc::now().timestamp_millis()).unwrap_or(false){return response(StatusCode::TOO_MANY_REQUESTS,json!({"error":"Troppi tentativi. Riprova tra un minuto."}))}
        lane.push(std::time::Instant::now());
        if action=="recovery_key_issue"{
            let Some(acc)=account else{return denied()};
            let Some(session_token)=old else{return denied()};
            let password=a["password"].as_str().unwrap_or("").to_owned();let previous=acc.session_key.clone();
            if !tokio::task::spawn_blocking(move||verify_password(&acc,&password)).await.unwrap_or(false){return denied()}
            return match s.store.issue_recovery_key(&previous,origin,session_token){
                Ok(code)=>{let _=s.store.clear_auth_attempts(lane_name);lane.clear();response(StatusCode::OK,json!({"recovery_key":code,"single_use":true}))},
                Err(_)=>denied()
            }
        }
        let next_key=if action=="account_recover"{
            let Some(acc)=account else{return denied()};
            let Some(code)=crate::auth_headers::bearer(&h).filter(|v|valid_cookie(v)) else{return denied()};
            let grant=digest(code);
            let emergency=recovery_grant(&h,std::env::var("WACOPILOT_OWNER_RECOVERY_SHA256").ok().as_deref(),now());
            let password=a["password"].as_str().unwrap_or("").to_owned();
            if !password_valid(&password){return response(StatusCode::UNPROCESSABLE_ENTITY,json!({"error":"Scegli almeno 4 caratteri (massimo 256 byte)."}))}
            let Ok(Ok(new_account))=tokio::task::spawn_blocking(move||make_account(&password)).await else{return denied()};
            let recovered=if let Some((hash,expires))=emergency{s.store.recover_owner_account(&new_account,&acc.session_key,&hash,expires)}else{s.store.recover_owner(&new_account,&acc.session_key,&grant,None)};
            match recovered{
                Ok(true)=>new_account.session_key,
                _=>return denied()
            }
        }else if action=="session_login"{
            if let Some(acc)=account{
                let p=a["password"].as_str().unwrap_or("").to_owned();let epoch=acc.session_key.clone();
                if pin_mode(&epoch)&&!device_trusted(&h,&epoch,origin){return response(StatusCode::FORBIDDEN,json!({"error":"PIN utilizzabile solo sul dispositivo attivato. Per un nuovo dispositivo serve una nuova attivazione."}))}
                if !tokio::task::spawn_blocking(move||verify_password(&acc,&p)).await.unwrap_or(false){return denied()}
                epoch
            }else{if !legacy{return denied()}k}
        }else{
            let password=a["password"].as_str().unwrap_or("").to_owned();
            if !password_valid(&password){return response(StatusCode::UNPROCESSABLE_ENTITY,json!({"error":"Scegli almeno 4 caratteri (massimo 256 byte)."}))}
            let previous=account.as_ref().map(|x|x.session_key.clone());
            let current=a["current_password"].as_str().unwrap_or("").to_owned();
            let result=tokio::task::spawn_blocking(move||{
                if let Some(acc)=account{ensure!(verify_password(&acc,&current),"invalid_credentials");}
                make_account(&password)
            }).await;
            let Ok(Ok(new_account))=result else{return denied()};
            match s.store.save_owner_account(&new_account,previous.as_deref()){
                Ok(true)=>new_account.session_key,
                _=>return response(StatusCode::CONFLICT,json!({"error":"Credenziali modificate. Accedi nuovamente."}))
            }
        };
        // Re-read the current key: a stale login must not revoke a newly issued session.
        if key(&s).ok().as_deref()!=Some(next_key.as_str()){return denied()}
        let Ok(token)=s.store.dashboard_issue(origin,&next_key,old)else{return response(StatusCode::SERVICE_UNAVAILABLE,json!({"error":"Sessione non disponibile"}))};
        let _=s.store.clear_auth_attempts(lane_name);lane.clear();
        let mut r=response(StatusCode::OK,json!({"ok":true,"expires_in":TTL}));
        if let Ok(v)=header::HeaderValue::from_str(&format!("{COOKIE}={token}; Max-Age={TTL}; Path=/; Secure; HttpOnly; SameSite=Strict")){r.headers_mut().insert(header::SET_COOKIE,v);}
        // Short credentials require a separate high-entropy device credential.
        // Rotate it when the owner changes the password; never expose it to JS.
        if pin_mode(&next_key){
            if let Ok(v)=header::HeaderValue::from_str(&format!("{DEVICE_COOKIE}={}; Max-Age=31536000; Path=/; Secure; HttpOnly; SameSite=Strict",device_token(&next_key,origin))){r.headers_mut().append(header::SET_COOKIE,v);}
        }else if let Ok(v)=header::HeaderValue::from_str(&format!("{DEVICE_COOKIE}=; Max-Age=0; Path=/; Secure; HttpOnly; SameSite=Strict")){r.headers_mut().append(header::SET_COOKIE,v);}
        return r;
    }
    if action=="session_logout"{
        let _=s.store.dashboard_revoke(origin,old);let mut r=response(StatusCode::OK,json!({"ok":true}));
        r.headers_mut().insert(header::SET_COOKIE,header::HeaderValue::from_static("__Host-copilot_session=; Max-Age=0; Path=/; Secure; HttpOnly; SameSite=Strict"));return r;
    }
    if !legacy&&!session{return response(StatusCode::UNAUTHORIZED,json!({"error":"Accesso richiesto"}))}
    // Credential values are write-only. Require the established owner account
    // and current session, not a legacy bearer or generic MCP credentials.
    if action.starts_with("v18_connections_"){
        if !session||account.is_none(){return response(StatusCode::FORBIDDEN,json!({"error":"Serve una sessione personale autenticata"}))}
        if action=="v18_connections_status"{return response(StatusCode::OK,crate::credentials::status())}
        if action!="v18_connections_save"{return response(StatusCode::BAD_REQUEST,json!({"error":"Operazione non valida"}))}
        let Some(name)=a["name"].as_str().filter(|n|crate::credentials::allowed(n))else{return response(StatusCode::BAD_REQUEST,json!({"error":"Connessione non valida"}))};
        let Some(rev)=a["expected_revision"].as_i64().filter(|r|*r>=0)else{return response(StatusCode::BAD_REQUEST,json!({"error":"Ricarica la configurazione"}))};
        let Some(disable)=a["disable"].as_bool()else{return response(StatusCode::BAD_REQUEST,json!({"error":"Operazione non valida"}))};
        let value=a["credential"].as_str();
        // The explicit Save button is the authorization, in the established
        // origin-bound owner session. No second password or checkbox.
        if a["confirmed"]!=true||(!disable&&value.is_none_or(|v|v.is_empty()||v.len()>4096)){return response(StatusCode::BAD_REQUEST,json!({"error":"Inserisci una credenziale valida"}))}
        let Ok(_lane)=CONNECTION_WRITE_LANE.try_lock()else{return response(StatusCode::TOO_MANY_REQUESTS,json!({"error":"Una connessione è già in aggiornamento"}))};
        if crate::credentials::revision(name)!=rev{return response(StatusCode::CONFLICT,json!({"error":"Configurazione cambiata. Ricarica le connessioni."}))}
        if !s.store.reserve_auth_attempt("connection",chrono::Utc::now().timestamp_millis()).unwrap_or(false){return response(StatusCode::TOO_MANY_REQUESTS,json!({"error":"Troppi aggiornamenti. Riprova tra un minuto."}))}
        let encoded=if !disable&&crate::credentials::paired(name){match crate::credentials::encode_named(name,a["account"].as_str().unwrap_or(""),value.unwrap_or("")){Ok(v)=>Some(v),Err(_)=>return response(StatusCode::BAD_REQUEST,json!({"error":"Account o password specifica non valida"}))}}else{None};
        let verification=if disable{json!({"verified":false,"disabled":true})}else{
            let result=match name{
                "ICLOUD_CALENDAR"=>crate::calendar::verify_credentials(&s.calendar,a["account"].as_str().unwrap_or("").trim(),value.unwrap_or("")).await,
                "GOOGLE_OAUTH"=>crate::calendar::verify_google_config(),
                "ICLOUD_CONTACTS"=>crate::contacts_icloud::verify_credentials(a["account"].as_str().unwrap_or("").trim(),value.unwrap_or("")).await,
                _=>crate::credentials::verify(name,value.unwrap_or("")).await
            };
            match result{Ok(v)=>v,Err(_)=>return response(StatusCode::UNPROCESSABLE_ENTITY,json!({"error":"Credenziale non valida o servizio non raggiungibile. Configurazione precedente conservata."}))}
        };
        if !s.store.dashboard_valid(origin,&k,old).unwrap_or(false){return response(StatusCode::UNAUTHORIZED,json!({"error":"Sessione scaduta"}))}
        let secret=if disable{None}else{encoded.as_deref().or(value)};
        let owner=OwnerSession{origin,key:&k,token:old};
        let saved=if name=="GOOGLE_OAUTH"{crate::calendar::save_google_config(&s,secret,rev,&owner).await}else if name=="ICLOUD_CALENDAR"{crate::calendar::save_apple_config(&s,secret,rev,&owner).await}else{crate::credentials::save(&s.store,name,secret,rev,&owner)};
        return match saved{
            Ok(mut v)=>{v["verification"]=verification;crate::events::publish("integrations");response(StatusCode::OK,v)},
            Err(_)=>response(StatusCode::CONFLICT,json!({"error":"Salvataggio non riuscito. Ricarica le connessioni e verifica che la cifratura sia disponibile."}))
        }
    }
    // Calendar selection is owner-session only; generic MCP/legacy tokens cannot change it.
    if action=="v18_calendar_selection_list"||action=="v18_calendar_selection_save"{
        if !session||account.is_none(){return response(StatusCode::FORBIDDEN,json!({"error":"Serve una sessione personale autenticata"}))}
        let result=if action=="v18_calendar_selection_list"{crate::calendar::dashboard_selection_list(&s.calendar).await}else{crate::calendar::dashboard_selection_save(&s.calendar,&a,&OwnerSession{origin,key:&k,token:old}).await};
        return match result{Ok(v)=>{if action=="v18_calendar_selection_save"{crate::events::publish("integrations");}response(StatusCode::OK,v)},Err(_)=>response(StatusCode::CONFLICT,json!({"error":"Selezione non disponibile. Configura iCloud nelle Connessioni, ricarica i calendari e riprova."}))}
    }
    if action=="v20_operational_history"{
        if !session||account.is_none(){return response(StatusCode::FORBIDDEN,json!({"error":"Serve una sessione personale autenticata"}))}
        let owner=OwnerSession{origin,key:&k,token:old};
        let result=(||->Result<Value>{let mut c=s.store.read()?;owner.require(&mut c)?;drop(c);crate::ops_log::history(&s.store,100)})();
        return match result{Ok(v)=>response(StatusCode::OK,v),Err(_)=>response(StatusCode::CONFLICT,json!({"error":"Registro non disponibile."}))}
    }
    // V20 owner goals use the same origin-bound session and transaction guard
    // as managed credentials; they cannot be mutated through MCP or legacy tokens.
    if action.starts_with("v20_goal"){
        if !session||account.is_none(){return response(StatusCode::FORBIDDEN,json!({"error":"Serve una sessione personale autenticata"}))}
        let owner=OwnerSession{origin,key:&k,token:old};
        let result=if action=="v20_goal_follow_up_send"{crate::goals::execute_follow_up(&s,&owner,&a).await}else if action=="v20_goal_disclosure_send"{crate::goals::execute_share(&s,&owner,&a).await}else if action=="v20_goal_calendar_plan"{crate::goals::calendar_plan(&s,&owner,&a).await}else if action=="v20_goal_group_snapshot"{crate::goals::group_snapshot(&s,&owner,&a).await}else{crate::goals::dispatch(&s.store,&owner,action,&a)};
        return match result{
            Ok(v)=>response(StatusCode::OK,v),
            Err(_)=>response(StatusCode::CONFLICT,json!({"error":"Obiettivo non disponibile, modifica in conflitto o piano da aggiornare."}))
        }
    }
    if action=="v18_extensions_save"{
        if !session||account.is_none()||a["confirmed"]!=true{return response(StatusCode::FORBIDDEN,json!({"error":"Serve una sessione personale autenticata e la conferma"}))}
        let owner=OwnerSession{origin,key:&k,token:old};
        let result=a["expected_revision"].as_i64().context("revision required").and_then(|rev|crate::command_engine::save_extensions_owner(&s.store,&owner,&a["extensions"],rev));
        return match result{Ok(v)=>response(StatusCode::OK,v),Err(_)=>response(StatusCode::CONFLICT,json!({"error":"Configurazione o sessione cambiata."}))}
    }
    // Managed-key administration is never available to a legacy operator bearer.
    if (action.starts_with("integrator_")||action=="v18_extensions_save")&&(!session||account.is_none()){return response(StatusCode::FORBIDDEN,json!({"error":"Serve una sessione personale autenticata"}))}
    match dispatch(s,a).await{Ok(v)=>response(StatusCode::OK,v),Err(e)=>{let (status,code,message,recovery)=super::intent::public_error(&e.to_string());response(status,json!({"error":message,"code":code,"recovery":recovery,"execution_status":"check_operation_if_write"}))}}
}
mod stream;
mod passkeys;
async fn enrollment_status(State(s):State<Arc<App>>)->Response{
    match s.store.owner_account(){
        Ok(a)=>response(StatusCode::OK,json!({"password_configured":a.is_some(),"enrollment_protocol":3})),
        Err(_)=>response(StatusCode::SERVICE_UNAVAILABLE,json!({"error":"Accesso temporaneamente non disponibile"}))
    }
}
pub fn routes(s:Arc<App>)->Router{Router::new().route("/operator",post(endpoint).get(enrollment_status)).route("/operator/events",axum::routing::get(stream::stream_events)).layer(axum::extract::DefaultBodyLimit::max(32768)).with_state(s)}
#[cfg(test)]mod tests{use super::*;#[test]fn sessions_are_revocable_and_bound_to_origin_and_key(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();let key=&"fixture-key-".repeat(4);let token=s.dashboard_issue(ORIGINS[0],key,None).unwrap();assert!(s.dashboard_valid(ORIGINS[0],key,Some(&token)).unwrap());assert!(!s.dashboard_valid(ORIGINS[1],key,Some(&token)).unwrap());assert!(!s.dashboard_valid(ORIGINS[0],"rotated",Some(&token)).unwrap());s.dashboard_revoke(ORIGINS[0],Some(&token)).unwrap();assert!(!s.dashboard_valid(ORIGINS[0],key,Some(&token)).unwrap());}}

#[cfg(test)]mod account_tests{use super::*;
 #[test]fn owner_password_survives_reopen_and_revokes_old_sessions(){
   let path=std::env::temp_dir().join(format!("bea-auth-{}.sqlite",rand::random::<u64>()));
   let old_key="old_operator_fixture";let origin=ORIGINS[0];let st=Store::open(&path).unwrap();
   let old=st.dashboard_issue(origin,old_key,None).unwrap();
   let a=make_account("a long fixture password").unwrap();assert!(st.save_owner_account(&a,None).unwrap());
   assert!(!st.save_owner_account(&a,None).unwrap());assert!(!st.dashboard_valid(origin,old_key,Some(&old)).unwrap());
   let token=st.dashboard_issue(origin,&a.session_key,None).unwrap();drop(st);
   let st=Store::open(&path).unwrap();let restored=st.owner_account().unwrap().unwrap();
   assert!(verify_password(&restored,"a long fixture password"));assert!(!verify_password(&restored,"wrong fixture password"));
   assert!(st.dashboard_valid(origin,&restored.session_key,Some(&token)).unwrap());
   let next=make_account("another long fixture password").unwrap();assert!(st.save_owner_account(&next,Some(&restored.session_key)).unwrap());
   assert!(!st.dashboard_valid(origin,&restored.session_key,Some(&token)).unwrap());assert!(make_account("abc").is_err());assert!(make_account("short").is_ok());
   drop(st);let _=std::fs::remove_file(path);
 }
}

#[cfg(test)]mod mobile_chat_tests{use super::*;
 #[test]fn recent_unconfigured_chat_is_visible_without_granting_automation(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  {let mut c=st.0.lock().unwrap();sql_query("INSERT INTO messages(chat,id,sender,timestamp,own,text) VALUES('123@lid','fixture','123@lid','1796314000000',0,'fixture')").execute(&mut *c).unwrap();}
  let before=st.policy("123@lid").unwrap();let rows=st.dash_policies().unwrap();
  assert_eq!(rows.len(),1);assert_eq!(rows[0]["jid"],"123@lid");assert_eq!(rows[0]["mode"],"on_request");assert_eq!(rows[0]["last_interaction"],1796314000.0);
  assert_eq!(st.policy("123@lid").unwrap(),before);
 }
}

#[cfg(test)]mod enrollment_tests{use super::*;
 #[test]fn enrollment_is_bound_to_hash_and_expiry(){
  let code=URL_SAFE_NO_PAD.encode([7u8;32]);let mut h=HeaderMap::new();h.insert(header::AUTHORIZATION,header::HeaderValue::from_str(&format!("Bearer {code}")).unwrap());
  let setting=format!("{}:100",digest(&code));
  assert!(setup_link_valid(&h,Some(&setting),99));
  assert!(!setup_link_valid(&h,Some(&setting),100));
  assert!(!setup_link_valid(&h,Some("incorrect:100"),99));
  assert!(!setup_link_valid(&HeaderMap::new(),Some(&setting),99));
 }
}

#[cfg(test)]mod pin_tests{use super::*;
 #[test]fn four_character_pin_requires_bound_device(){
  assert!(!password_valid("123"));assert!(password_valid("1234"));
  let account=make_account("1234").unwrap();assert!(pin_mode(&account.session_key));assert!(verify_password(&account,"1234"));assert!(!verify_password(&account,"1235"));
  let origin="https://owner.example.test";let mut h=HeaderMap::new();
  assert!(!device_trusted(&h,&account.session_key,origin));
  h.insert(header::COOKIE,header::HeaderValue::from_str(&format!("{DEVICE_COOKIE}={}",device_token(&account.session_key,origin))).unwrap());
  assert!(device_trusted(&h,&account.session_key,origin));assert!(!device_trusted(&h,&account.session_key,"https://other.example.test"));
  assert!(!device_trusted(&h,"pin:rotated",origin));
 }
}

#[cfg(test)]mod recovery_tests{use super::*;
 #[test]fn recovery_grant_requires_correct_code_and_bounded_expiry(){
    let code=URL_SAFE_NO_PAD.encode([42u8;32]);let mut h=HeaderMap::new();
    h.insert(header::AUTHORIZATION,header::HeaderValue::from_str(&format!("Bearer {code}")).unwrap());
    let hash=digest(&code);
    assert!(recovery_grant(&h,Some(&format!("{hash}:200")),100).is_some());
    assert!(recovery_grant(&h,Some(&format!("{hash}:100")),100).is_none());
    assert!(recovery_grant(&h,Some(&format!("{hash}:3701")),100).is_none());
    assert!(recovery_grant(&HeaderMap::new(),Some(&format!("{hash}:200")),100).is_none());
 }
 #[test]fn recovery_is_atomic_revokes_sessions_and_rejects_replay(){
    let path=std::env::temp_dir().join(format!("bea-recover-{}.sqlite",rand::random::<u64>()));
    let st=Store::open(&path).unwrap();let a=make_account("old fixture password").unwrap();
    assert!(st.save_owner_account(&a,None).unwrap());
    let token=st.dashboard_issue(ORIGINS[0],&a.session_key,None).unwrap();
    let b=make_account("new fixture password").unwrap();let grant=digest("fixture grant");
    assert!(st.recover_owner_account(&b,"stale epoch",&grant,now()+60).is_err());
    assert!(st.recover_owner_account(&b,&a.session_key,&grant,now()+60).unwrap());
    assert!(!st.dashboard_valid(ORIGINS[0],&a.session_key,Some(&token)).unwrap());
    drop(st);let st=Store::open(&path).unwrap();
    assert!(!st.recover_owner_account(&a,&b.session_key,&grant,now()+60).unwrap());
    assert!(verify_password(&st.owner_account().unwrap().unwrap(),"new fixture password"));
    drop(st);let _=std::fs::remove_file(path);
 }
}

#[cfg(test)]mod master_key_tests{use super::*;
 #[test]fn recovery_key_rotates_and_is_one_time_and_never_issued_to_revoked_session(){
    let st=Store::open(std::path::Path::new(":memory:")).unwrap();
    let a=make_account("1234").unwrap();assert!(st.save_owner_account(&a,None).unwrap());
    let token=st.dashboard_issue(ORIGINS[0],&a.session_key,None).unwrap();
    let first=st.issue_recovery_key(&a.session_key,ORIGINS[0],&token).unwrap();
    let second=st.issue_recovery_key(&a.session_key,ORIGINS[0],&token).unwrap();
    assert!(valid_cookie(&second)&&first!=second);
    let b=make_account("5678").unwrap();
    assert!(!st.recover_owner(&b,&a.session_key,&digest(&first),None).unwrap());
    assert!(st.recover_owner(&b,"stale",&digest(&second),None).is_err());
    assert!(st.recover_owner(&b,&a.session_key,&digest(&second),None).unwrap());
    assert!(!st.recovery_key_configured().unwrap());
    assert!(!st.recover_owner(&a,&b.session_key,&digest(&second),None).unwrap());
    assert!(st.issue_recovery_key(&b.session_key,ORIGINS[0],&token).is_err());
    assert!(verify_password(&st.owner_account().unwrap().unwrap(),"5678"));
 }
}

#[cfg(test)]mod http_auth_e2e{
    use super::*;
    use std::collections::BTreeMap;
    use webauthn_authenticator_rs::{WebauthnAuthenticator,softpasskey::SoftPasskey};
    use webauthn_rs::prelude::Url;
    use whatsapp_rust::prelude::*;
    const ORIGIN:&str="https://auth-fixture.example.test";
    struct Fixture{root:std::path::PathBuf,server:tokio::task::JoinHandle<()>,url:String,client:reqwest::Client,app:Arc<App>}
    impl Drop for Fixture{fn drop(&mut self){self.server.abort();let _=std::fs::remove_dir_all(&self.root);}}
    impl Fixture{
        async fn new()->Self{
            let root=std::env::temp_dir().join(format!("bea-auth-http-{}",rand::random::<u64>()));
            std::fs::create_dir_all(&root).unwrap();
            let sqlite=SqliteStore::open(root.join("wa.db").to_str().unwrap()).await.unwrap();
            let bot=Bot::builder().with_backend(sqlite).build().await.unwrap();
            let client=bot.client();
            // The bot is deliberately never spawned. Only the HTTP auth
            // routes are served; no WhatsApp, calendar, provider or push work.
            let store=Arc::new(Store::open(&root.join("test.db")).unwrap());
            let app=Arc::new(App{root:root.clone(),guardian:Arc::new(crate::guardian::Guardian::new(false)),calendar:crate::calendar::Calendar::new(root.clone(),store.clone()).unwrap(),token:URL_SAFE_NO_PAD.encode(rand::random::<[u8;32]>()),mcp_token:URL_SAFE_NO_PAD.encode(rand::random::<[u8;32]>()),client,connected:Arc::new(std::sync::atomic::AtomicBool::new(false)),qr:Arc::new(std::sync::Mutex::new(None)),store,offers:Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),call:tokio::sync::Mutex::new(None),writes:false,ingest_errors:Arc::new(std::sync::atomic::AtomicU64::new(0)),client_running:std::sync::atomic::AtomicBool::new(false)});
            let listener=tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url=format!("http://{}/operator",listener.local_addr().unwrap());
            let routes=routes(app.clone());
            let server=tokio::spawn(async move{axum::serve(listener,routes).await.unwrap()});
            Self{root,server,url,client:reqwest::Client::builder().timeout(std::time::Duration::from_secs(8)).build().unwrap(),app}
        }
        async fn post(&self,cookies:&mut BTreeMap<String,String>,origin:&str,action:&str,mut body:Value,bearer:Option<&str>)->(u16,Value){
            body["action"]=json!(action);
            let mut req=self.client.post(&self.url).header("Origin",origin).json(&body);
            if !cookies.is_empty(){req=req.header("Cookie",cookies.iter().map(|(k,v)|format!("{k}={v}")).collect::<Vec<_>>().join("; "))}
            if let Some(b)=bearer{req=req.bearer_auth(b);}
            let res=req.send().await.unwrap();let status=res.status().as_u16();
            for header in res.headers().get_all("set-cookie"){
                let raw=header.to_str().unwrap();let (name,value)=raw.split(';').next().unwrap().split_once('=').unwrap();
                if value.is_empty(){cookies.remove(name);}else{cookies.insert(name.into(),value.into());}
            }
            (status,res.json().await.unwrap())
        }
        async fn ok(&self,c:&mut BTreeMap<String,String>,action:&str,body:Value)->Value{
            let (status,result)=self.post(c,ORIGIN,action,body,None).await;assert_eq!(status,200,"HTTP action {action}");result
        }
    }
    #[tokio::test]
    async fn full_password_master_key_and_passkey_http_flow(){
        let f=Fixture::new().await;
        let mut jar=BTreeMap::new();let mut stranger=BTreeMap::new();
        assert_eq!(f.post(&mut stranger,"https://wrong.example.test","account_status",json!({}),None).await.0,403);
        assert_eq!(f.post(&mut stranger,ORIGIN,"recovery_key_issue",json!({"password":"1234"}),None).await.0,401);
        assert_eq!(f.post(&mut stranger,ORIGIN,"account_setup",json!({"password":"1234"}),None).await.0,401);
        // Initial owner setup authorized by the isolated fixture's bootstrap.
        assert_eq!(f.post(&mut jar,ORIGIN,"account_setup",json!({"password":"1234"}),Some(&f.app.token)).await.0,200);
        assert!(jar.contains_key(DEVICE_COOKIE));
        // No real provider requests or vault mutations: an intentionally
        // stale revision proves the authorized request reaches CAS without
        // a second password, while unrelated origins/tokens are rejected.
        let change=json!({"name":"OPENROUTER_API_KEY","expected_revision":i64::MAX,"disable":false,"confirmed":true,"credential":"fixture-not-a-real-key"});
        assert_eq!(f.post(&mut jar,ORIGIN,"v18_connections_save",change.clone(),None).await.0,409);
        assert_eq!(f.post(&mut jar,"https://wrong.example.test","v18_connections_save",change.clone(),None).await.0,403);
        assert_eq!(f.post(&mut stranger,ORIGIN,"v18_connections_save",change.clone(),Some(&f.app.mcp_token)).await.0,401);
        assert_eq!(f.post(&mut stranger,ORIGIN,"session_login",json!({"password":"1234"}),None).await.0,403);
        let mut auth=WebauthnAuthenticator::new(SoftPasskey::new(true));
        let url=Url::parse(ORIGIN).unwrap();
        let begin=f.ok(&mut jar,"passkey_register_begin",json!({"password":"1234"})).await;
        let credential=auth.do_registration(url.clone(),serde_json::from_value(begin["options"].clone()).unwrap()).unwrap();
        f.ok(&mut jar,"passkey_register_finish",json!({"challenge_id":begin["challenge_id"],"credential":credential})).await;
        let mut old=jar.clone();
        let begin=f.ok(&mut stranger,"passkey_recover_begin",json!({})).await;
        let credential=auth.do_authentication(url.clone(),serde_json::from_value(begin["options"].clone()).unwrap()).unwrap();
        f.ok(&mut stranger,"passkey_recover_finish",json!({"challenge_id":begin["challenge_id"],"credential":credential,"password":"5678"})).await;
        assert!(stranger.contains_key(DEVICE_COOKIE));
        assert_eq!(f.ok(&mut stranger,"account_status",json!({})).await["passkey_count"],1);
        assert_eq!(f.post(&mut old,ORIGIN,"session_status",json!({}),None).await.0,401);
        let mut fresh=BTreeMap::new();
        let begin=f.ok(&mut fresh,"passkey_login_begin",json!({})).await;
        let credential=auth.do_authentication(url,serde_json::from_value(begin["options"].clone()).unwrap()).unwrap();
        f.ok(&mut fresh,"passkey_login_finish",json!({"challenge_id":begin["challenge_id"],"credential":credential})).await;
        assert!(fresh.contains_key(DEVICE_COOKIE));
        assert_eq!(f.post(&mut fresh,ORIGIN,"recovery_key_issue",json!({"password":"wrong"}),None).await.0,401);
        let key=f.ok(&mut fresh,"recovery_key_issue",json!({"password":"5678"})).await["recovery_key"].as_str().unwrap().to_owned();
        assert!(valid_cookie(&key));
        let mut recovered=BTreeMap::new();
        assert_eq!(f.post(&mut recovered,ORIGIN,"account_recover",json!({"password":"2468"}),Some(&key)).await.0,200);
        assert_eq!(f.ok(&mut recovered,"account_status",json!({})).await["passkey_count"],0);
        assert_eq!(f.ok(&mut recovered,"account_status",json!({})).await["recovery_key_configured"],false);
        assert_eq!(f.post(&mut fresh,ORIGIN,"session_status",json!({}),None).await.0,401);
        assert_eq!(f.post(&mut BTreeMap::new(),ORIGIN,"account_recover",json!({"password":"9999"}),Some(&key)).await.0,401);
        f.ok(&mut recovered,"session_logout",json!({})).await;
        f.ok(&mut recovered,"session_login",json!({"password":"2468"})).await;
        assert_eq!(f.ok(&mut recovered,"account_status",json!({})).await["authenticated"],true);
        println!("Auth HTTP E2E passed: short device PIN, passkey registration, passkey reset/login, protected recovery key, one-use recovery and revocation. No real account.");
    }
}

#[cfg(test)]mod security_rotation_tests{
 use super::*;
 #[test]fn ordinary_password_change_revokes_recovery_secret(){
    let st=Store::open(std::path::Path::new(":memory:")).unwrap();
    let a=make_account("old fixture password").unwrap();
    assert!(st.save_owner_account(&a,None).unwrap());
    let tok=st.dashboard_issue(ORIGINS[0],&a.session_key,None).unwrap();
    let recovery=st.issue_recovery_key(&a.session_key,ORIGINS[0],&tok).unwrap();
    assert!(st.recovery_key_matches(&digest(&recovery)).unwrap());
    let b=make_account("new fixture password").unwrap();
    assert!(st.save_owner_account(&b,Some(&a.session_key)).unwrap());
    assert!(!st.recovery_key_matches(&digest(&recovery)).unwrap());
    assert!(!st.recover_owner(&a,&b.session_key,&digest(&recovery),None).unwrap());
    assert!(!st.dashboard_valid(ORIGINS[0],&a.session_key,Some(&tok)).unwrap());
 }
}

#[cfg(test)]mod v17_auth_boundary_tests{
 use super::*;
 #[test]fn attempt_budget_is_durable_and_lanes_are_isolated(){
  let dir=tempfile::tempdir().unwrap();let path=dir.path().join("auth.sqlite");
  {let st=Store::open(&path).unwrap();for i in 0..6{assert!(st.reserve_auth_attempt("password",100_000+i).unwrap());}assert!(!st.reserve_auth_attempt("password",100_006).unwrap());assert!(st.reserve_auth_attempt("owner",100_006).unwrap());assert!(st.reserve_auth_attempt("passkey",100_006).unwrap());}
  let st=Store::open(&path).unwrap();assert!(!st.reserve_auth_attempt("password",100_007).unwrap());assert!(st.reserve_auth_attempt("owner",100_007).unwrap());st.clear_auth_attempts("owner").unwrap();assert!(!st.reserve_auth_attempt("password",100_008).unwrap());assert!(st.reserve_auth_attempt("password",160_006).unwrap());assert!(st.reserve_auth_attempt("invalid",160_007).is_err());
 }
 #[test]fn rejects_ambiguous_cookies_and_noncanonical_origins(){
  let token="A".repeat(43);let mut h=HeaderMap::new();h.append(header::COOKIE,header::HeaderValue::from_str(&format!("__Host-copilot_session={token}")).unwrap());assert_eq!(cookie(&h),Some(token.as_str()));h.append(header::COOKIE,header::HeaderValue::from_str(&format!("__Host-copilot_session={token}")).unwrap());assert!(cookie(&h).is_none());
  for bad in ["null","http://owner.example.test","https://owner.example.test/","https://owner.example.test/path","https://name@owner.example.test","https://owner.example.test?x=1","https://owner.example.test#x","https://OWNER.example.test"]{assert!(!canonical_https_origin(bad),"{bad}");}
  assert!(canonical_https_origin("https://owner.example.test"));assert!(canonical_https_origin("https://owner.example.test:8443"));
 }
}

fn memory_review_key(v:Option<&Value>)->Result<Option<&str>>{
    match v{
        None|Some(Value::Null)=>Ok(None),
        Some(Value::String(key)) if key.len()<=512&&!key.chars().any(|c|c.is_control())=>Ok(Some(key.as_str())),
        _=>bail!("invalid memory review group key"),
    }
}
#[cfg(test)]
mod exact_memory_review_key_tests{
    use super::*;
    #[test]fn review_keys_are_opaque_and_never_implicitly_unfiltered(){
        for key in ["","123","123@g.us","legacy-group:fixture"]{
            let value=json!(key);
            assert_eq!(memory_review_key(Some(&value)).unwrap(),Some(key));
        }
        assert!(memory_review_key(Some(&json!(123))).is_err());
        assert!(memory_review_key(Some(&json!("bad\nkey"))).is_err());
        assert!(memory_review_key(Some(&json!("a".repeat(513)))).is_err());
        assert_eq!(memory_review_key(None).unwrap(),None);
    }
}

fn dashboard_valid_in(c:&mut SqliteConnection,origin:&str,key:&str,token:Option<&str>)->Result<bool>{
    let Some(token)=token.filter(|s|valid_cookie(s))else{return Ok(false)};
    Ok(!sql_query("SELECT digest AS value FROM dashboard_sessions WHERE digest=? AND origin=? AND epoch=? AND expires>?").bind::<Text,_>(digest(token)).bind::<Text,_>(origin).bind::<Text,_>(epoch(key)).bind::<BigInt,_>(now()).load::<TextRow>(c)?.is_empty())
}
pub(crate) struct OwnerSession<'a>{origin:&'a str,key:&'a str,token:Option<&'a str>}
impl OwnerSession<'_>{
    pub(crate) fn require(&self,c:&mut SqliteConnection)->Result<()>{
        let owner=sql_query("SELECT session_key AS value FROM dashboard_owner WHERE id=1").load::<TextRow>(c)?.pop();
        ensure!(owner.is_some_and(|r|r.value==self.key)&&dashboard_valid_in(c,self.origin,self.key,self.token)?,"owner session expired");
        Ok(())
    }
}
#[cfg(test)]
mod atomic_owner_session_tests{
    use super::*;
    #[test]fn transaction_guard_rejects_revoked_or_rotated_sessions(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let a=make_account("fixture-password").unwrap();assert!(st.save_owner_account(&a,None).unwrap());
        let token=st.dashboard_issue(ORIGINS[0],&a.session_key,None).unwrap();
        let guard=OwnerSession{origin:ORIGINS[0],key:&a.session_key,token:Some(&token)};
        {let mut c=st.0.lock().unwrap();assert!(guard.require(&mut c).is_ok());}
        st.dashboard_revoke(ORIGINS[0],Some(&token)).unwrap();
        {let mut c=st.0.lock().unwrap();assert!(guard.require(&mut c).is_err());}
        let token2=st.dashboard_issue(ORIGINS[0],&a.session_key,None).unwrap();
        let guard2=OwnerSession{origin:ORIGINS[0],key:&a.session_key,token:Some(&token2)};
        let b=make_account("fixture-new-password").unwrap();assert!(st.save_owner_account(&b,Some(&a.session_key)).unwrap());
        {let mut c=st.0.lock().unwrap();assert!(guard2.require(&mut c).is_err());}
    }
}
