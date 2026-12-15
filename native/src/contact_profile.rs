//! Owner-only contact card. Exact-chat evidence; no inherited disclosure or permission.
use crate::store::Store;
use anyhow::{Result,ensure};
use serde_json::{Value,json};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection,SqliteConnection,sql_types::{Text,BigInt}};
pub fn init(c:&mut SqliteConnection)->Result<()>{
 sql_query("CREATE TABLE IF NOT EXISTS v18_contact_settings(chat TEXT PRIMARY KEY,priority INTEGER NOT NULL,instructions TEXT NOT NULL,revision INTEGER NOT NULL)").execute(c)?;Ok(())
}
#[derive(QueryableByName)]struct Settings{#[diesel(sql_type=BigInt)]priority:i64,#[diesel(sql_type=Text)]instructions:String,#[diesel(sql_type=BigInt)]revision:i64}
#[derive(QueryableByName)]struct Document{#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]filename:String,#[diesel(sql_type=Text)]stamp:String}
#[derive(QueryableByName)]struct Project{#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]payload:String}
fn direct(chat:&str)->Result<()>{ensure!(crate::call_routing::direct_identity(chat),"exact direct chat required");Ok(())}
fn settings(c:&mut SqliteConnection,chat:&str)->Result<Value>{
 let rows=sql_query("SELECT priority,instructions,revision FROM v18_contact_settings WHERE chat=?").bind::<Text,_>(chat).load::<Settings>(c)?;
 Ok(rows.first().map(|r|json!({"priority":r.priority,"instructions":r.instructions,"revision":r.revision})).unwrap_or_else(||json!({"priority":0,"instructions":"","revision":0})))
}
impl Store{
 pub fn v18_contact_card(&self,chat:&str)->Result<Value>{
  direct(chat)?;
  let (prefs,docs,projects)={let mut c=self.read()?;
   let p=settings(&mut *c,chat)?;
   let docs=sql_query("SELECT m.id,mm.filename,CAST(m.timestamp AS TEXT) AS stamp FROM message_meta mm JOIN messages m ON m.chat=mm.chat AND m.id=mm.id WHERE mm.chat=? AND mm.media_type='document' ORDER BY CAST(m.timestamp AS INTEGER) DESC,m.id LIMIT 30").bind::<Text,_>(chat).load::<Document>(&mut *c)?;
   let projects=sql_query("SELECT id,payload FROM records WHERE kind='project' AND (chat=? OR EXISTS(SELECT 1 FROM json_each(records.payload,'$.chat_jids') WHERE value=?)) ORDER BY updated_ms DESC LIMIT 30").bind::<Text,_>(chat).bind::<Text,_>(chat).load::<Project>(&mut *c)?;
   (p,docs.into_iter().map(|r|json!({"message_id":r.id,"filename":r.filename,"timestamp":r.stamp})).collect::<Vec<_>>(),projects.into_iter().filter_map(|r|{let v=serde_json::from_str::<Value>(&r.payload).ok()?;Some(json!({"record_id":r.id,"name":v["name"]}))}).collect::<Vec<_>>())
  };
  let memories=self.records("memory",None,Some(chat),50)?;
  let work=self.records("work",None,Some(chat),50)?;
  let relationship=memories.iter().filter(|r|r["data"]["category"]=="relationship_context"&&crate::workspace::current(r)).cloned().collect::<Vec<_>>();
  let preferences=memories.iter().filter(|r|matches!(r["data"]["category"].as_str(),Some("preference"|"communication_pattern"|"shared_language"))&&crate::workspace::current(r)).cloned().collect::<Vec<_>>();
  let follow_up=work.iter().filter(|r|matches!(r["data"]["state"].as_str(),Some("open"|"waiting"|"proposed"|"snoozed"))).cloned().collect::<Vec<_>>();
  let policy=self.policy(chat)?;
  Ok(json!({"chat_jid":chat,"name":self.memory_contact_name(chat)?,"identity":self.known_person(chat)?,"aliases":self.records("contact",None,Some(chat),20)?,"memories":memories,"relationship":relationship,"preferences":preferences,"projects":projects,"commitments":work,"documents":docs,"follow_up":follow_up,"permissions":crate::permission_engine::summary(&policy),"message_policy":policy,"settings":prefs,"activity":self.reply_events(chat,20)?,"history_complete":false,"scope":"owner_only_exact_chat","limits":{"memories":50,"work":50,"documents":30,"projects":30,"activity":20},"automatic_instruction_execution":false}))
 }
 pub fn v18_contact_save(&self,chat:&str,priority:i64,instructions:&str,expected:i64)->Result<Value>{
  direct(chat)?;ensure!((0..=3).contains(&priority)&&instructions.len()<=2000&&!instructions.contains('\0'),"invalid contact settings");
  let mut c=self.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
   let old=settings(c,chat)?;ensure!(old["revision"]==expected,"contact_revision_conflict");
   let next=expected.checked_add(1).ok_or_else(||anyhow::anyhow!("revision overflow"))?;
   sql_query("INSERT INTO v18_contact_settings(chat,priority,instructions,revision) VALUES(?,?,?,?) ON CONFLICT(chat) DO UPDATE SET priority=excluded.priority,instructions=excluded.instructions,revision=excluded.revision").bind::<Text,_>(chat).bind::<BigInt,_>(priority).bind::<Text,_>(instructions).bind::<BigInt,_>(next).execute(c)?;
   sql_query("INSERT INTO activity(kind,record_id,state,created_ms) VALUES('contact_profile',?,'owner_updated',?)").bind::<Text,_>(chat).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(c)?;
   settings(c,chat)
  })
 }
}
#[cfg(test)]mod tests{use super::*;#[test]fn exact_contact_only_and_revision(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();let a="123@lid";let b="456@lid";s.save_record("memory",None,json!({"chat_jid":a,"text":"fixture preference","subject":"contact","category":"preference","confirmed_by_user":true})).unwrap();s.v18_contact_save(a,3,"fixture instruction",0).unwrap();assert!(s.v18_contact_save(a,1,"",0).is_err());let p=s.v18_contact_card(a).unwrap();assert_eq!(p["settings"]["priority"],3);assert_eq!(p["preferences"].as_array().unwrap().len(),1);let p=s.v18_contact_card(b).unwrap();assert_eq!(p["settings"]["priority"],0);assert!(p["memories"].as_array().unwrap().is_empty());assert!(!p.to_string().contains("fixture instruction"));assert!(s.v18_contact_card("123@g.us").is_err());}}
