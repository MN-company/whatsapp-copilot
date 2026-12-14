//! Complete local history coverage, independent of AI disclosure and reply grants.
//! Reuse the existing learning worker. Persist only bounded descriptive counts.
use crate::store::Store;
use anyhow::{Result,ensure};
use diesel::{Connection,RunQueryDsl,sql_query,QueryableByName,sql_types::{Text,BigInt,Integer}};
use serde_json::{Value,json};
use std::collections::BTreeMap;
#[derive(QueryableByName)]struct Chat{#[diesel(sql_type=Text)]chat:String}
#[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}
#[derive(QueryableByName)]struct Row{
 #[diesel(sql_type=BigInt)]rid:i64,
 #[diesel(sql_type=Integer)]own:i32,
 #[diesel(sql_type=Text)]content:String,
 #[diesel(sql_type=Text)]media:String,
 #[diesel(sql_type=BigInt)]bytes:i64
}
pub(crate) fn init(c:&mut diesel::SqliteConnection)->Result<()>{
 sql_query("CREATE TABLE IF NOT EXISTS v17_history_dirty(chat TEXT PRIMARY KEY)").execute(c)?;
 sql_query("CREATE TABLE IF NOT EXISTS v17_history_stats(chat TEXT PRIMARY KEY,examined INTEGER NOT NULL,payload TEXT NOT NULL,updated_ms INTEGER NOT NULL)").execute(c)?;
 for (name,event,table,selection) in [
  ("mi","INSERT","messages","SELECT NEW.chat"),
  ("mu","UPDATE","messages","SELECT OLD.chat UNION SELECT NEW.chat"),
  ("md","DELETE","messages","SELECT OLD.chat"),
  ("xi","INSERT","message_meta","SELECT NEW.chat"),
  ("xu","UPDATE","message_meta","SELECT OLD.chat UNION SELECT NEW.chat"),
  ("xd","DELETE","message_meta","SELECT OLD.chat")
 ]{
  sql_query(format!("CREATE TRIGGER IF NOT EXISTS v17_history_{name} AFTER {event} ON {table} BEGIN INSERT OR IGNORE INTO v17_history_dirty(chat) {selection}; END")).execute(c)?;
 }
 Ok(())
}
pub(crate) fn refresh(st:&Store,force:bool)->Result<Value>{
 {
  let mut c=st.0.lock()?;
  if force{sql_query("DELETE FROM v17_history_stats").execute(&mut *c)?;}
  sql_query("INSERT OR IGNORE INTO v17_history_dirty(chat) SELECT DISTINCT m.chat FROM messages m WHERE NOT EXISTS(SELECT 1 FROM v17_history_stats h WHERE h.chat=m.chat)").execute(&mut *c)?;
 }
 let chats={let mut c=st.read()?;sql_query("SELECT chat FROM v17_history_dirty ORDER BY chat").load::<Chat>(&mut *c)?};
 for d in chats{
  let mut c=st.0.lock()?;
  c.transaction::<(),anyhow::Error,_>(|c|{
   let mut cursor=0i64;let mut total=0i64;let mut incoming=0i64;let mut outgoing=0i64;
   let mut media=0i64;let mut sensitive=0i64;let mut oversized=0i64;let mut empty=0i64;
   let mut intents=BTreeMap::<String,u64>::new();
   loop{
    let rows=sql_query("SELECT m.rowid AS rid,m.own,CASE WHEN length(CAST(m.text AS BLOB))<=4096 THEN m.text ELSE '' END AS content,COALESCE(x.media_type,'') AS media,length(CAST(m.text AS BLOB)) AS bytes FROM messages m LEFT JOIN message_meta x ON x.chat=m.chat AND x.id=m.id WHERE m.chat=? AND m.rowid>? ORDER BY m.rowid LIMIT 512").bind::<Text,_>(&d.chat).bind::<BigInt,_>(cursor).load::<Row>(c)?;
    if rows.is_empty(){break}
    for r in rows{
     cursor=r.rid;total+=1;
     if r.own==0{incoming+=1}else{outgoing+=1}
     if !r.media.is_empty(){media+=1;continue}
     if r.bytes>4096{oversized+=1;continue}
     if r.content.trim().is_empty(){empty+=1;continue}
     if crate::memory_backfill::secret_hint(&r.content){sensitive+=1;continue}
     // These are descriptive heuristic categories, never training labels or
     // permission to act. Do not retain text, excerpts or participant names.
     if r.own==0{*intents.entry(crate::system1::predict(&r.content,"").intent.label().to_owned()).or_default()+=1;}
    }
   }
   if total==0{
    sql_query("DELETE FROM v17_history_stats WHERE chat=?").bind::<Text,_>(&d.chat).execute(c)?;
   }else{
    let payload=json!({"incoming":incoming,"outgoing":outgoing,"media_metadata_only":media,"sensitive_skipped":sensitive,"oversized_skipped":oversized,"empty_text":empty,"incoming_intents":intents});
    sql_query("INSERT INTO v17_history_stats(chat,examined,payload,updated_ms) VALUES(?,?,?,?) ON CONFLICT(chat) DO UPDATE SET examined=excluded.examined,payload=excluded.payload,updated_ms=excluded.updated_ms").bind::<Text,_>(&d.chat).bind::<BigInt,_>(total).bind::<Text,_>(payload.to_string()).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(c)?;
   }
   sql_query("DELETE FROM v17_history_dirty WHERE chat=?").bind::<Text,_>(&d.chat).execute(c)?;
   Ok(())
  })?;
 }
 status(st)
}
pub(crate) fn clear(st:&Store)->Result<()>{
 let mut c=st.0.lock()?;
 sql_query("DELETE FROM v17_history_stats").execute(&mut *c)?;
 sql_query("DELETE FROM v17_history_dirty").execute(&mut *c)?;
 Ok(())
}
pub(crate) fn status(st:&Store)->Result<Value>{
 #[derive(QueryableByName)]struct Totals{
  #[diesel(sql_type=BigInt)]known:i64,#[diesel(sql_type=BigInt)]catalog_chats:i64,#[diesel(sql_type=BigInt)]with_messages:i64,
  #[diesel(sql_type=BigInt)]empty_groups:i64,#[diesel(sql_type=BigInt)]empty_participating_groups:i64,#[diesel(sql_type=BigInt)]messages:i64,
  #[diesel(sql_type=BigInt)]scanned_chats:i64,#[diesel(sql_type=BigInt)]scanned_messages:i64,
  #[diesel(sql_type=BigInt)]dirty:i64,#[diesel(sql_type=BigInt)]updated_ms:i64,
  #[diesel(sql_type=BigInt)]sensitive:i64,#[diesel(sql_type=BigInt)]oversized:i64,#[diesel(sql_type=BigInt)]media:i64
 }
 let mut c=st.read()?;
 let t=sql_query("WITH catalog AS (SELECT chat FROM messages UNION SELECT jid FROM chat_names UNION SELECT jid FROM group_directory), ids AS (SELECT chat FROM catalog UNION SELECT chat FROM conversation_policies) SELECT (SELECT COUNT(*) FROM ids) AS known,(SELECT COUNT(*) FROM catalog) AS catalog_chats,(SELECT COUNT(DISTINCT chat) FROM messages) AS with_messages,(SELECT COUNT(*) FROM ids i WHERE i.chat LIKE '%@g.us' AND NOT EXISTS(SELECT 1 FROM messages m WHERE m.chat=i.chat)) AS empty_groups,(SELECT COUNT(*) FROM group_directory g WHERE NOT EXISTS(SELECT 1 FROM messages m WHERE m.chat=g.jid)) AS empty_participating_groups,(SELECT COUNT(*) FROM messages) AS messages,(SELECT COUNT(*) FROM v17_history_stats) AS scanned_chats,COALESCE(SUM(examined),0) AS scanned_messages,(SELECT COUNT(*) FROM v17_history_dirty) AS dirty,COALESCE(MAX(updated_ms),0) AS updated_ms,COALESCE(SUM(json_extract(payload,'$.sensitive_skipped')),0) AS sensitive,COALESCE(SUM(json_extract(payload,'$.oversized_skipped')),0) AS oversized,COALESCE(SUM(json_extract(payload,'$.media_metadata_only')),0) AS media FROM v17_history_stats").get_result::<Totals>(&mut *c)?;
 Ok(json!({"known_chats":t.known,"catalog_chats":t.catalog_chats,"policy_only_chats":t.known-t.catalog_chats,"chats_with_local_messages":t.with_messages,"empty_known_groups":t.empty_groups,"empty_participating_groups":t.empty_participating_groups,"other_known_empty_chats":(t.known-t.with_messages-t.empty_groups).max(0),"messages_available":t.messages,"chats_scanned":t.scanned_chats,"messages_scanned":t.scanned_messages,"dirty_chats":t.dirty,"local_snapshot_complete":t.dirty==0&&t.scanned_chats==t.with_messages&&t.scanned_messages==t.messages,"updated_ms":t.updated_ms,"sensitive_text_skipped":t.sensitive,"oversized_text_skipped":t.oversized,"media_metadata_only":t.media,"remote_history_complete":false,"external_requests":0,"raw_text_persisted":false,"routing_authority":false,"memory_sharing_authority":false}))
}
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn all_local_chats_including_old_groups_and_edits_are_accounted_for(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  for (chat,id,own,text) in [("123@lid","a",0,"come va?"),("123@lid","b",1,"bene"),("456@g.us","c",0,"ciao gruppo"),("789@lid","d",0,"password fixture")]{
   st.ingest(crate::store::Message{chat:chat.into(),id:id.into(),sender:chat.into(),timestamp:"1600000000000".into(),own,text:text.into()}).unwrap();
  }
  {let mut c=st.0.lock().unwrap();sql_query("INSERT INTO group_directory(jid,subject) VALUES('456@g.us','fixture'),('777@g.us','empty')").execute(&mut *c).unwrap();sql_query("INSERT INTO chat_names(jid,name) VALUES('888@lid','name-only'),('999@g.us','former group')").execute(&mut *c).unwrap();}
  let v=refresh(&st,true).unwrap();assert_eq!(v["known_chats"],6);assert_eq!(v["catalog_chats"],6);assert_eq!(v["other_known_empty_chats"],1);assert_eq!(v["chats_scanned"],3);assert_eq!(v["messages_scanned"],4);assert_eq!(v["empty_known_groups"],2);assert_eq!(v["empty_participating_groups"],1);assert_eq!(v["sensitive_text_skipped"],1);assert_eq!(v["local_snapshot_complete"],true);
  {let mut c=st.0.lock().unwrap();sql_query("UPDATE messages SET text='salve' WHERE chat='789@lid' AND id='d'").execute(&mut *c).unwrap();sql_query("DELETE FROM messages WHERE chat='456@g.us'").execute(&mut *c).unwrap();}
  assert_eq!(status(&st).unwrap()["local_snapshot_complete"],false);
  let v=refresh(&st,false).unwrap();assert_eq!(v["messages_scanned"],3);assert_eq!(v["chats_scanned"],2);assert_eq!(v["sensitive_text_skipped"],0);assert_eq!(v["empty_known_groups"],3);assert_eq!(v["empty_participating_groups"],2);assert_eq!(v["local_snapshot_complete"],true);
  assert_eq!(v["external_requests"],0);assert_eq!(v["routing_authority"],false);
 }
}
