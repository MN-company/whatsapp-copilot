//! V18 shadow initiative queue. Durable discovery only; no provider calls,
//! external notifications, WhatsApp dispatch, or changes to permissions.
use crate::{store::Store,permission_engine::{self,Capability},guardian::Outcome,App};
use anyhow::{Result,ensure};
use serde_json::{Value,json};
use diesel::{Connection,RunQueryDsl,sql_query,QueryableByName,SqliteConnection,sql_types::{Text,BigInt}};
use std::{sync::{Arc,atomic::Ordering},time::Duration};
const BATCH:i64=128;
pub fn init(c:&mut SqliteConnection)->Result<()>{
 sql_query("CREATE TABLE IF NOT EXISTS v18_initiative(work_id TEXT PRIMARY KEY,chat TEXT NOT NULL,due TEXT NOT NULL,source_revision INTEGER NOT NULL,state TEXT NOT NULL CHECK(state IN ('candidate','dismissed','resolved')),discovered_ms INTEGER NOT NULL)").execute(c)?;
 sql_query("CREATE INDEX IF NOT EXISTS v18_initiative_state ON v18_initiative(state,due)").execute(c)?;Ok(())
}
#[derive(QueryableByName)]struct Work{#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]chat:String,#[diesel(sql_type=Text)]due:String,#[diesel(sql_type=BigInt)]updated_ms:i64}
#[derive(QueryableByName)]struct Title{#[diesel(sql_type=Text)]title:String}
#[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}
#[derive(QueryableByName)]struct Candidate{#[diesel(sql_type=Text)]work_id:String,#[diesel(sql_type=Text)]chat:String,#[diesel(sql_type=Text)]due:String,#[diesel(sql_type=BigInt)]source_revision:i64,#[diesel(sql_type=Text)]state:String}
fn current(c:&mut SqliteConnection,x:&Candidate,at:&str)->Result<bool>{
 Ok(sql_query("SELECT COUNT(*) AS n FROM records WHERE kind='work' AND id=? AND chat=? AND updated_ms=? AND json_extract(payload,'$.state')='waiting' AND json_extract(payload,'$.owner')='them' AND json_extract(payload,'$.due_at')=? AND julianday(json_extract(payload,'$.due_at'))<=julianday(?)").bind::<Text,_>(&x.work_id).bind::<Text,_>(&x.chat).bind::<BigInt,_>(x.source_revision).bind::<Text,_>(&x.due).bind::<Text,_>(at).get_result::<Count>(c)?.n==1)
}
fn scan(st:&Store,t:i64)->Result<usize>{
 let at=chrono::DateTime::from_timestamp_millis(t).ok_or_else(||anyhow::anyhow!("invalid time"))?.to_rfc3339();
 let mut c=st.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
  // Resolve removed, completed, edited or no longer overdue sources. A
  // dismissed item stays dismissed for the same recipient and due date.
  sql_query("UPDATE v18_initiative AS q SET state='resolved' WHERE q.state='candidate' AND NOT EXISTS(SELECT 1 FROM records r WHERE r.kind='work' AND r.id=q.work_id AND r.chat=q.chat AND r.updated_ms=q.source_revision AND json_extract(r.payload,'$.state')='waiting' AND json_extract(r.payload,'$.owner')='them' AND json_extract(r.payload,'$.due_at')=q.due AND julianday(q.due)<=julianday(?))").bind::<Text,_>(&at).execute(c)?;
  let rows=sql_query("SELECT r.id,r.chat,CAST(json_extract(r.payload,'$.due_at') AS TEXT) AS due,r.updated_ms FROM records r LEFT JOIN v18_initiative q ON q.work_id=r.id WHERE r.kind='work' AND r.chat<>'' AND json_extract(r.payload,'$.state')='waiting' AND json_extract(r.payload,'$.owner')='them' AND julianday(json_extract(r.payload,'$.due_at'))<=julianday(?) AND (q.work_id IS NULL OR q.chat<>r.chat OR q.due<>json_extract(r.payload,'$.due_at') OR (q.state<>'dismissed' AND (q.source_revision<>r.updated_ms OR q.state='resolved'))) ORDER BY julianday(json_extract(r.payload,'$.due_at')),r.id LIMIT ?").bind::<Text,_>(&at).bind::<BigInt,_>(BATCH).load::<Work>(c)?;
  let mut n=0;
  for row in rows{
   if !crate::autopilot::private_chat(&row.chat)&&!crate::autopilot::group_chat(&row.chat){continue}
   n+=sql_query("INSERT INTO v18_initiative(work_id,chat,due,source_revision,state,discovered_ms) VALUES(?,?,?,?,'candidate',?) ON CONFLICT(work_id) DO UPDATE SET chat=excluded.chat,due=excluded.due,source_revision=excluded.source_revision,state='candidate',discovered_ms=excluded.discovered_ms").bind::<Text,_>(&row.id).bind::<Text,_>(&row.chat).bind::<Text,_>(&row.due).bind::<BigInt,_>(row.updated_ms).bind::<BigInt,_>(t).execute(c)?;
  }Ok(n)
 })
}
pub fn status(st:&Store,limit:i64,at:i64)->Result<Value>{
 ensure!((1..=100).contains(&limit),"invalid initiative limit");
 let stamp=chrono::DateTime::from_timestamp_millis(at).ok_or_else(||anyhow::anyhow!("invalid time"))?.to_rfc3339();
 let paused=st.pause()?;let mut c=st.read()?;
 let rows=sql_query("SELECT work_id,chat,due,source_revision,state FROM v18_initiative WHERE state='candidate' ORDER BY julianday(due),work_id LIMIT ?").bind::<BigInt,_>(limit).load::<Candidate>(&mut *c)?;
 let mut out=vec![];
 for x in rows{
  if !current(&mut *c,&x,&stamp)?{continue}
  let group=crate::autopilot::group_chat(&x.chat);
  let group_verified=if group{sql_query("SELECT COUNT(*) AS n FROM group_directory g JOIN group_directory_state s ON s.id=1 WHERE g.jid=? AND s.last_success_ms BETWEEN ? AND ?").bind::<Text,_>(&x.chat).bind::<BigInt,_>(at.saturating_sub(900_000)).bind::<BigInt,_>(at).get_result::<Count>(&mut *c)?.n==1}else{true};
  let policy=crate::assistant::policy(&mut *c,&x.chat)?;
  let hold=crate::live_queue::owner_hold_until(&mut *c,&x.chat,at)?>at;
  let grant=!paused&&!hold&&permission_engine::allowed(&policy,Capability::FollowUp,at,group,group_verified);
  let title=sql_query("SELECT CAST(json_extract(payload,'$.title') AS TEXT) AS title FROM records WHERE kind='work' AND id=?").bind::<Text,_>(&x.work_id).get_result::<Title>(&mut *c)?.title;
  out.push(json!({"title":title,"work_id":x.work_id,"chat_jid":x.chat,"due_at":x.due,"source_revision":x.source_revision,"state":x.state,"follow_up_permission_current":grant,"dispatch_authorized":false}));
 }
 let active=sql_query("SELECT COUNT(*) AS n FROM v18_initiative WHERE state='candidate'").get_result::<Count>(&mut *c)?.n;
 Ok(json!({"mode":"shadow","candidates":out,"stored_candidate_count":active,"global_pause":paused,"external_actions_executed":false,"provider_calls":0,"limit":limit}))
}
pub fn dismiss(st:&Store,id:&str,rev:i64)->Result<Value>{
 let mut c=st.0.lock()?;
 let n=sql_query("UPDATE v18_initiative SET state='dismissed' WHERE work_id=? AND source_revision=? AND state='candidate'").bind::<Text,_>(id).bind::<BigInt,_>(rev).execute(&mut *c)?;
 ensure!(n==1,"initiative revision conflict");Ok(json!({"dismissed":true,"external_actions_executed":false}))
}
pub async fn run(s:Arc<App>){
 loop{
  if !s.client_running.load(Ordering::Acquire){return}
  s.guardian.begin("proactive_shadow");
  let (outcome,delay)=if !s.guardian.maintenance_allowed(){(Outcome::Skipped,None)}else{
   let st=s.store.clone();
   match tokio::task::spawn_blocking(move||{
    let now=chrono::Utc::now().timestamp_millis();
    // Independently commit both bounded local scans; neither can send messages.
    let work=scan(&st,now);
    let goals=crate::goals::scan_notices(&st,now);
    (work,goals)
   }).await{
    Ok((work,goals))=>{
     let n=work.as_ref().copied().unwrap_or(0);
     if n>0||goals.as_ref().is_ok_and(|g|*g>0){crate::events::publish("work");}
     (if work.is_ok()&&goals.is_ok(){Outcome::Healthy}else{Outcome::Failed},if n>=BATCH as usize{Some(15)}else{None})
    },
    _=>(Outcome::Failed,None)
   }
  };
  let delay:Duration=s.guardian.finish_with_delay("proactive_shadow",outcome,delay);
  tokio::time::sleep(delay).await;
 }
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn shadow_is_idempotent_and_dismissal_survives_restart(){
  let dir=tempfile::tempdir().unwrap();let path=dir.path().join("shadow.db");let now=chrono::Utc::now().timestamp_millis();let due=(chrono::Utc::now()-chrono::Duration::minutes(1)).to_rfc3339();
  let id;
  {let st=Store::open(&path).unwrap();let r=st.save_record("work",None,json!({"chat_jid":"123@lid","title":"fixture","owner":"them","state":"waiting","due_at":due})).unwrap();id=r["record_id"].as_str().unwrap().to_owned();
   st.save_record("work",None,json!({"chat_jid":"456@lid","title":"owner task","owner":"me","state":"waiting","due_at":due})).unwrap();
   assert_eq!(scan(&st,now).unwrap(),1);assert_eq!(scan(&st,now).unwrap(),0);let r=status(&st,20,now).unwrap();assert_eq!(r["candidates"].as_array().unwrap().len(),1);let x=&r["candidates"][0];assert_eq!(x["dispatch_authorized"],false);assert_eq!(x["follow_up_permission_current"],false);dismiss(&st,&id,x["source_revision"].as_i64().unwrap()).unwrap();}
  let st=Store::open(&path).unwrap();assert_eq!(scan(&st,now).unwrap(),0);assert_eq!(status(&st,20,now).unwrap()["stored_candidate_count"],0);
  st.save_record("work",Some(&id),json!({"due_at":(chrono::Utc::now()-chrono::Duration::minutes(2)).to_rfc3339()})).unwrap();assert_eq!(scan(&st,now).unwrap(),1);
  st.save_record("work",Some(&id),json!({"state":"done"})).unwrap();assert_eq!(scan(&st,now).unwrap(),0);assert_eq!(status(&st,20,now).unwrap()["stored_candidate_count"],0);
 }
 #[test]fn revoked_and_stale_sources_never_report_current_grant(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();let now=chrono::Utc::now().timestamp_millis();let r=st.save_record("work",None,json!({"chat_jid":"123@lid","title":"fixture","owner":"them","state":"waiting","due_at":"2020-01-01T00:00:00Z"})).unwrap();
  scan(&st,now).unwrap();let p=st.policy("123@lid").unwrap();st.change_policy_checked("123@lid",&json!({"delegations":{"follow_up":true},"confirmed_by_user":true}),Some(&crate::assistant::hash(&p))).unwrap();
  assert_eq!(status(&st,10,now).unwrap()["candidates"][0]["follow_up_permission_current"],true);st.set_pause(true).unwrap();assert_eq!(status(&st,10,now).unwrap()["candidates"][0]["follow_up_permission_current"],false);
  st.save_record("work",r["record_id"].as_str(),json!({"state":"done"})).unwrap();assert!(status(&st,10,now).unwrap()["candidates"].as_array().unwrap().is_empty());
 }
}
