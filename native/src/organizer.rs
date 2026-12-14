//! Owner-only self-chat commands and local reminders/digest. No third-party sends.
use crate::{App,store::Store};
use anyhow::{Result,Context,ensure};
use serde_json::{Value,json};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection,SqliteConnection};
use diesel::sql_types::{Text,BigInt};
use std::sync::{Arc,atomic::{AtomicBool,Ordering}};
use chrono::Timelike;
static RUNNING:AtomicBool=AtomicBool::new(false);
struct Worker;impl Drop for Worker{fn drop(&mut self){RUNNING.store(false,Ordering::Release);}}
fn now()->i64{chrono::Utc::now().timestamp_millis()}
pub fn self_enabled()->bool{std::env::var("V13_ENABLE_SELF_CHAT").as_deref()==Ok("1")}
pub fn status(st:&Store)->Value{json!({"worker_running":RUNNING.load(Ordering::Acquire),"self_chat_enabled":self_enabled(),"settings":st.dash_setting("organizer_settings").unwrap_or(Value::Null),"third_party_sends":false})}
pub fn configure(st:&Store,v:&Value)->Result<Value>{
 let o=v.as_object().context("settings required")?;ensure!(o.keys().all(|k|matches!(k.as_str(),"confirmed_by_user"|"reminders_enabled"|"digest_hour"|"timezone"))&&v["confirmed_by_user"]==true,"explicit owner configuration required");
 let current=st.dash_setting("organizer_settings")?;let mut result=if current.is_object(){current}else{json!({"reminders_enabled":false,"digest_hour":null,"timezone":"Europe/Rome"})};
 if let Some(x)=v.get("reminders_enabled"){ensure!(x.is_boolean(),"invalid reminder switch");result["reminders_enabled"]=x.clone();}
 if let Some(x)=v.get("digest_hour"){ensure!(x.is_null()||x.as_u64().is_some_and(|h|h<24),"invalid digest hour");result["digest_hour"]=x.clone();}
 if let Some(x)=v.get("timezone"){let tz=x.as_str().context("timezone")?;let _:chrono_tz::Tz=tz.parse().map_err(|_|anyhow::anyhow!("invalid timezone"))?;result["timezone"]=x.clone();}
 st.dash_save("organizer_settings",&result)?;Ok(json!({"settings":result,"local_notifications_only":true,"sent":false}))
}
// Owner-initiated local commitments. No external send or calendar write.
pub fn save_work(st:&Store,a:&Value)->Result<Value>{
    let id=a["record_id"].as_str().filter(|v|!v.is_empty()&&v.len()<=128);
    ensure!(a["record_id"].is_null()||id.is_some(),"invalid work id");
    let changes=a["changes"].as_object().context("work changes required")?;
    ensure!(!changes.is_empty()&&changes.keys().all(|k|matches!(k.as_str(),"title"|"state"|"due_at"|"remind_at")),"invalid work changes");
    let mut data=a["changes"].clone();
    if id.is_none(){data["owner"]=json!("me");data["state"]=json!("open");}
    if let Some(state)=data.get("state"){ensure!(state.as_str().is_some_and(|s|matches!(s,"open"|"waiting"|"done"|"skip"|"snoozed")),"invalid work state");}
    let saved=st.save_record("work",id,data)?;
    crate::events::publish("work");
    Ok(saved)
}
#[derive(QueryableByName)]struct Record{#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]chat:String,#[diesel(sql_type=Text)]payload:String}
#[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}
fn emit(c:&mut SqliteConnection,id:&str,chat:&str,kind:&str,data:&Value)->Result<bool>{
 let n=sql_query("INSERT OR IGNORE INTO organizer_events(id,state,created_ms) VALUES(?,'emitted',?)").bind::<Text,_>(id).bind::<BigInt,_>(now()).execute(c)?;
 if n==0{return Ok(false)}
 sql_query("INSERT OR IGNORE INTO records(kind,id,chat,payload,updated_ms) VALUES('notification',?,?,?,?)").bind::<Text,_>(id).bind::<Text,_>(chat).bind::<Text,_>(data.to_string()).bind::<BigInt,_>(now()).execute(c)?;
 sql_query("INSERT INTO activity(kind,record_id,state,created_ms) VALUES('notification',?,?,?)").bind::<Text,_>(id).bind::<Text,_>(kind).bind::<BigInt,_>(now()).execute(c)?;Ok(true)
}
impl Store{
 fn reminder_tick(&self)->Result<usize>{
    let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
    c.transaction::<usize,anyhow::Error,_>(|c|{
      let rows=sql_query("SELECT id,chat,payload FROM records WHERE kind='work' AND json_extract(payload,'$.state') IN ('open','waiting') AND julianday(json_extract(payload,'$.remind_at'))<=julianday('now') AND NOT EXISTS (SELECT 1 FROM organizer_reminder_seen e WHERE e.work_id=records.id AND e.remind_at=json_extract(records.payload,'$.remind_at')) ORDER BY updated_ms LIMIT 500").load::<Record>(c)?;
      let mut emitted=0;
      for r in rows{
        let d:Value=serde_json::from_str(&r.payload)?;let Some(at)=d["remind_at"].as_str().and_then(|v|chrono::DateTime::parse_from_rfc3339(v).ok())else{continue};
        if at.timestamp_millis()>now(){continue}
        sql_query("INSERT OR IGNORE INTO organizer_reminder_seen(work_id,remind_at) VALUES(?,?)").bind::<Text,_>(&r.id).bind::<Text,_>(d["remind_at"].as_str().unwrap_or("")).execute(c)?;
        let id=crate::store::fingerprint("reminder",&json!({"work_id":r.id,"at_ms":at.timestamp_millis()}));
        if d["cancel_on_reply"]==true{
          if let Some(source)=d["source_message_id"].as_str(){
            let replied=sql_query("SELECT COUNT(*) AS n FROM messages source JOIN messages reply ON reply.chat=source.chat AND reply.own=0 AND CAST(reply.timestamp AS INTEGER)>CAST(source.timestamp AS INTEGER) WHERE source.chat=? AND source.id=? AND source.own<>0").bind::<Text,_>(&r.chat).bind::<Text,_>(source).get_result::<Count>(c)?.n>0;
            if replied{sql_query("INSERT OR IGNORE INTO organizer_events(id,state,created_ms) VALUES(?,'cancelled_by_reply',?)").bind::<Text,_>(&id).bind::<BigInt,_>(now()).execute(c)?;continue}
          }
        }
        let title=d["title"].as_str().unwrap_or("").chars().take(512).collect::<String>();
        if emit(c,&id,&r.chat,"reminder_ready",&json!({"type":"reminder","title":title,"work_id":r.id,"chat_jid":r.chat,"due_at":d["due_at"],"remind_at":d["remind_at"],"internal_only":true}))?{emitted+=1;}
        if emitted>=50{break}
      }Ok(emitted)
    })
 }
 fn digest_tick(&self,day:&str,tz:&str)->Result<bool>{
   let id=crate::store::fingerprint("digest",&json!({"day":day,"timezone":tz}));
   {let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;if sql_query("SELECT COUNT(*) AS n FROM organizer_events WHERE id=?").bind::<Text,_>(&id).get_result::<Count>(&mut *c)?.n>0{return Ok(false)}}
   let a=self.conversation_analytics(&json!({"days":1}))?;
   let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
   c.transaction::<bool,anyhow::Error,_>(|c|emit(c,&id,"","daily_digest_ready",&json!({"type":"daily_digest","local_day":day,"timezone":tz,"analytics":a,"internal_only":true,"history_complete":false})))
 }
 fn claim_self(&self,j:&SelfJob)->Result<bool>{
    let id=crate::store::fingerprint("self_command",&json!({"chat":j.chat,"id":j.id}));
    let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
    Ok(sql_query("INSERT OR IGNORE INTO organizer_events(id,state,created_ms) VALUES(?,'claimed',?)").bind::<Text,_>(&id).bind::<BigInt,_>(now()).execute(&mut *c)?==1)
 }
}
pub async fn run(s:Arc<App>){
 RUNNING.store(true,Ordering::Release);let _worker=Worker;
 let mut tick=tokio::time::interval(std::time::Duration::from_secs(60));tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
 loop{
  tick.tick().await;if !s.client_running.load(Ordering::Acquire){return}
  if s.store.pause().unwrap_or(true){continue}
  let st=s.store.clone();
  let _=tokio::task::spawn_blocking(move||->Result<()>{
    let config=st.dash_setting("organizer_settings")?;
    if config["reminders_enabled"]==true&&st.reminder_tick()?>0{crate::events::publish("work");}
    if let Some(hour)=config["digest_hour"].as_u64().filter(|h|*h<24){
      let zone=config["timezone"].as_str().unwrap_or("Europe/Rome");let tz:chrono_tz::Tz=zone.parse().map_err(|_|anyhow::anyhow!("invalid timezone"))?;
      let local=chrono::Utc::now().with_timezone(&tz);
      if local.hour()as u64>=hour&&st.digest_tick(&local.format("%Y-%m-%d").to_string(),zone)?{crate::events::publish("work");}
    }Ok(())
  }).await;
 }
}
pub struct SelfJob{pub chat:String,pub id:String,pub text:String,pub timestamp_ms:i64}
pub fn owner_chat(client:&whatsapp_rust::Client,chat:&str)->bool{
 let Some((id,domain))=chat.split_once('@')else{return false};
 if id.is_empty()||!id.bytes().all(|b|b.is_ascii_digit()){return false}
 match domain{"s.whatsapp.net"=>client.pn().is_some_and(|j|j.user.as_str()==id),"lid"=>client.lid().is_some_and(|j|j.user.as_str()==id),_=>false}
}
fn digest_text(a:&Value)->String{
 let mut out=format!("Ultime 24 ore (archivio sincronizzato): {} messaggi, {} ricevuti, {} inviati.",a["total"],a["incoming"],a["outgoing"]);
 for r in a["top_chats"].as_array().into_iter().flatten().take(5){out.push_str(&format!("\n• {}: {}",r["name"].as_str().unwrap_or("Chat"),r["total"]));}out
}
fn command(st:&Store,j:&SelfJob)->Result<String>{
 let cmd=j.text.strip_prefix("/wa ").context("command")?.trim();
 match cmd{
 "help"=>Ok("Comandi: /wa status, /wa digest, /wa memory <ricerca>, /wa remind <data-ora ISO con fuso> <testo>. Nessuna azione verso terzi.".into()),
 "status"=>{let(m,c)=st.counts()?;Ok(format!("Archivio: {m} messaggi, {c} chat. Cronologia completa non garantita."))},
 "digest"=>Ok(digest_text(&st.conversation_analytics(&json!({"days":1}))?)),
 _ if cmd.starts_with("memory ")=>{let q=cmd[7..].trim();ensure!(!q.is_empty()&&q.len()<=256,"query");let mut rows=Vec::new();for k in ["memory","correction"]{rows.extend(st.records(k,None,None,200)?.into_iter().filter(crate::workspace::current));}let rows=crate::semantic::lexical_rank(q,rows,5);if rows.is_empty(){return Ok("Nessuna memoria confermata corrispondente.".into())}Ok(rows.iter().filter_map(|r|r["data"]["text"].as_str()).map(|x|x.chars().take(500).collect::<String>()).collect::<Vec<_>>().join("\n"))},
 _ if cmd.starts_with("remind ")=>{let rest=cmd[7..].trim();let(at,title)=rest.split_once(' ').context("format: ISO timestamp and text")?;let at=chrono::DateTime::parse_from_rfc3339(at)?;ensure!(at.timestamp_millis()>now()&&title.len()<=512&&!title.trim().is_empty(),"invalid reminder");
 let r=st.save_record("work",None,json!({"title":title.trim(),"owner":"me","state":"open","chat_jid":j.chat,"source_message_id":j.id,"remind_at":at.to_rfc3339()}))?;
 let cfg=st.dash_setting("organizer_settings")?;
 Ok(format!("Promemoria locale salvato per {} ({}). {}",at.to_rfc3339(),r["record_id"].as_str().unwrap_or(""),if cfg["reminders_enabled"]==true{"Notifiche locali abilitate."}else{"Attiva i promemoria nelle impostazioni di WaCopilot per ricevere notifiche."}))},
 _=>Ok("Comando non riconosciuto. Usa /wa help.".into())
 }
}
pub async fn run_self(s:Arc<App>,mut rx:tokio::sync::mpsc::Receiver<SelfJob>){
 while let Some(j)=rx.recv().await{
  if !self_enabled()||!owner_chat(&s.client,&j.chat)||j.timestamp_ms<now()-120000||j.timestamp_ms>now()+5000||crate::allow_write(&s).is_err(){continue}
  // Only process a real, already materialized owner message in the exact self chat.
  let mut found=false;for _ in 0..10{if let Ok(v)=s.store.context(&j.id,Some(&j.chat),0,0){if v["message"]["is_from_me"]==true&&v["message"]["content"]==j.text{found=true;break}}tokio::time::sleep(std::time::Duration::from_millis(100)).await;}
  if !found||!s.store.claim_self(&j).unwrap_or(false){continue}
  let reply=match command(&s.store,&j){Ok(x)=>x,Err(_)=>"Comando non completato. Verifica sintassi e autorizzazioni con /wa help.".into()};
  if !owner_chat(&s.client,&j.chat){continue}
  let id=crate::store::fingerprint("self_response",&json!({"chat":j.chat,"id":j.id}));
  let mut text=String::from("WaCopilot — ");for ch in reply.chars(){if text.len()+ch.len_utf8()>4800{break}text.push(ch)}
  let _=crate::send(axum::extract::State(s.clone()),axum::Json(crate::Send{request_id:id,recipient:j.chat,text,mentioned_jids:None,quoted_message_id:None})).await;
 }
}
#[cfg(test)]mod tests{use super::*;
#[test]fn reminders_emit_once_and_digest_once(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();let at=(chrono::Utc::now()-chrono::Duration::minutes(1)).to_rfc3339();s.save_record("work",None,json!({"title":"fixture reminder","owner":"me","state":"open","remind_at":at})).unwrap();assert_eq!(s.reminder_tick().unwrap(),1);assert_eq!(s.reminder_tick().unwrap(),0);assert!(s.digest_tick("2026-12-01","Europe/Rome").unwrap());assert!(!s.digest_tick("2026-12-01","Europe/Rome").unwrap());assert_eq!(s.records("notification",None,None,100).unwrap().len(),2);}
#[test]fn configuration_is_explicit(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();assert!(configure(&s,&json!({"reminders_enabled":true})).is_err());assert!(configure(&s,&json!({"confirmed_by_user":true,"digest_hour":25})).is_err());assert_eq!(configure(&s,&json!({"confirmed_by_user":true,"digest_hour":9})).unwrap()["settings"]["digest_hour"],9);}
}

#[cfg(test)]mod work_tests{
    use super::*;
    #[test]fn owner_work_can_be_created_edited_and_closed(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let r=save_work(&st,&json!({"changes":{"title":"fixture task"}})).unwrap();
        assert_eq!(r["data"]["owner"],"me");assert_eq!(r["data"]["state"],"open");
        let id=r["record_id"].as_str().unwrap();
        let r=save_work(&st,&json!({"record_id":id,"changes":{"title":"revised task","state":"done"}})).unwrap();
        assert_eq!(r["data"]["state"],"done");
        assert_eq!(st.records("work",None,None,100).unwrap().len(),1);
        assert!(save_work(&st,&json!({"record_id":id,"changes":{"owner":"them"}})).is_err());
    }
}
