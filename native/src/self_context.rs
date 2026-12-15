//! Persistent owner self-chat focus, pending draft and outgoing provenance.
use crate::store::Store;
use anyhow::{Result,ensure,Context};
use serde_json::{Value,json};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection,SqliteConnection,sql_types::{Text,BigInt}};
fn now()->i64{chrono::Utc::now().timestamp_millis()}
const TTL:i64=600_000;
pub fn init(c:&mut SqliteConnection)->Result<()>{
 sql_query("CREATE TABLE IF NOT EXISTS v18_self_focus(self_chat TEXT PRIMARY KEY,target TEXT NOT NULL,expires_ms INTEGER NOT NULL,draft_id TEXT NOT NULL DEFAULT '',context_fp TEXT NOT NULL DEFAULT '')").execute(c)?;
 sql_query("CREATE TABLE IF NOT EXISTS v18_self_generated(digest TEXT PRIMARY KEY,expires_ms INTEGER NOT NULL)").execute(c)?;
 sql_query("CREATE TABLE IF NOT EXISTS v18_self_preview(self_chat TEXT NOT NULL,purpose TEXT NOT NULL,item TEXT NOT NULL,digest TEXT NOT NULL,accepted_ms INTEGER NOT NULL DEFAULT 0,expires_ms INTEGER NOT NULL,PRIMARY KEY(self_chat,purpose))").execute(c)?;
 sql_query("CREATE TABLE IF NOT EXISTS v18_self_forget(self_chat TEXT PRIMARY KEY,kind TEXT NOT NULL,id TEXT NOT NULL,revision TEXT NOT NULL,expires_ms INTEGER NOT NULL)").execute(c)?;
 sql_query("DELETE FROM v18_self_preview WHERE expires_ms<=CAST(unixepoch()*1000 AS INTEGER)").execute(c)?;
 sql_query("DELETE FROM v18_self_forget WHERE expires_ms<=CAST(unixepoch()*1000 AS INTEGER)").execute(c)?;
 sql_query("DELETE FROM v18_self_focus WHERE expires_ms<=CAST(unixepoch()*1000 AS INTEGER)").execute(c)?;
 sql_query("DELETE FROM v18_self_generated WHERE expires_ms<=CAST(unixepoch()*1000 AS INTEGER)").execute(c)?;Ok(())
}
#[derive(QueryableByName)]struct Focus{#[diesel(sql_type=Text)]target:String,#[diesel(sql_type=BigInt)]expires_ms:i64,#[diesel(sql_type=Text)]draft_id:String,#[diesel(sql_type=Text)]context_fp:String}
#[derive(QueryableByName)]struct Forget{#[diesel(sql_type=Text)]kind:String,#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]revision:String}
#[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}
fn digest(text:&str)->String{crate::store::fingerprint("v18_self_generated",&json!({"text":text.trim().to_lowercase()}))}
pub fn generated(c:&mut SqliteConnection,text:&str)->Result<bool>{Ok(sql_query("SELECT COUNT(*) AS n FROM v18_self_generated WHERE digest=? AND expires_ms>?").bind::<Text,_>(digest(text)).bind::<BigInt,_>(now()).get_result::<Count>(c)?.n!=0)}
impl Store{
 pub(crate) fn mark_self_generated(&self,text:&str)->Result<()>{
  let mut c=self.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
   sql_query("DELETE FROM v18_self_generated WHERE expires_ms<=?").bind::<BigInt,_>(now()).execute(c)?;
   sql_query("INSERT INTO v18_self_generated(digest,expires_ms) VALUES(?,?) ON CONFLICT(digest) DO UPDATE SET expires_ms=MAX(expires_ms,excluded.expires_ms)").bind::<Text,_>(digest(text)).bind::<BigInt,_>(now()+TTL).execute(c)?;Ok(())
  })
 }
 pub(crate) fn self_focus(&self,self_chat:&str)->Result<Option<Value>>{
  let mut c=self.read()?;Ok(sql_query("SELECT target,expires_ms,draft_id,context_fp FROM v18_self_focus WHERE self_chat=? AND expires_ms>?").bind::<Text,_>(self_chat).bind::<BigInt,_>(now()).load::<Focus>(&mut *c)?.pop().map(|r|json!({"target":r.target,"expires_ms":r.expires_ms,"draft_id":r.draft_id,"context_fp":r.context_fp})))
 }
 pub(crate) fn set_self_focus(&self,self_chat:&str,target:&str)->Result<()>{
  ensure!(crate::autopilot::private_chat(self_chat)&&(crate::autopilot::private_chat(target)||crate::autopilot::group_chat(target))&&self_chat!=target,"invalid self context");
  let mut c=self.0.lock()?;sql_query("INSERT INTO v18_self_focus(self_chat,target,expires_ms,draft_id,context_fp) VALUES(?,?,?,'','') ON CONFLICT(self_chat) DO UPDATE SET target=excluded.target,expires_ms=excluded.expires_ms,draft_id='',context_fp=''").bind::<Text,_>(self_chat).bind::<Text,_>(target).bind::<BigInt,_>(now()+TTL).execute(&mut *c)?;Ok(())
 }
 pub(crate) fn clear_self_focus(&self,self_chat:&str,target:Option<&str>)->Result<()>{
  let mut c=self.0.lock()?;
  if let Some(t)=target{sql_query("DELETE FROM v18_self_focus WHERE self_chat=? AND target=?").bind::<Text,_>(self_chat).bind::<Text,_>(t).execute(&mut *c)?;}else{sql_query("DELETE FROM v18_self_focus WHERE self_chat=?").bind::<Text,_>(self_chat).execute(&mut *c)?;}Ok(())
 }
 pub(crate) fn stage_self_draft(&self,self_chat:&str,target:&str,id:&str,fp:&str,preview:&str)->Result<()>{
  ensure!(!id.is_empty()&&!fp.is_empty()&&!preview.is_empty(),"draft context required");
  let mut c=self.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
   let n=sql_query("UPDATE v18_self_focus SET draft_id=?,context_fp=?,expires_ms=? WHERE self_chat=? AND target=? AND expires_ms>?").bind::<Text,_>(id).bind::<Text,_>(fp).bind::<BigInt,_>(now()+TTL).bind::<Text,_>(self_chat).bind::<Text,_>(target).bind::<BigInt,_>(now()).execute(c)?;
   ensure!(n==1,"self focus expired or changed");stage_preview(c,self_chat,"draft",id,preview)
  })
 }
 pub(crate) fn take_self_draft(&self,self_chat:&str,target:&str,id:&str,fp:&str,confirm_at:i64)->Result<bool>{
  let mut c=self.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
   if !preview_confirmed(c,self_chat,"draft",id,confirm_at)?{return Ok(false)}
   let n=sql_query("UPDATE v18_self_focus SET draft_id='',context_fp='' WHERE self_chat=? AND target=? AND draft_id=? AND context_fp=? AND expires_ms>?").bind::<Text,_>(self_chat).bind::<Text,_>(target).bind::<Text,_>(id).bind::<Text,_>(fp).bind::<BigInt,_>(now()).execute(c)?;
   if n==1{delete_preview(c,self_chat,"draft")?;}Ok(n==1)
  })
 }
 pub(crate) fn self_preview_accepted(&self,self_chat:&str,text:&str)->Result<()>{
  let mut c=self.0.lock()?;
  sql_query("UPDATE v18_self_preview SET accepted_ms=? WHERE self_chat=? AND digest=? AND accepted_ms=0 AND expires_ms>?").bind::<BigInt,_>(now()).bind::<Text,_>(self_chat).bind::<Text,_>(digest(text)).bind::<BigInt,_>(now()).execute(&mut *c)?;Ok(())
 }
 pub(crate) fn stage_self_forget(&self,self_chat:&str,kind:&str,id:&str,revision:&str,preview:&str)->Result<()>{
  ensure!(matches!(kind,"memory"|"correction"),"invalid forget scope");
  let mut c=self.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
   sql_query("INSERT INTO v18_self_forget(self_chat,kind,id,revision,expires_ms) VALUES(?,?,?,?,?) ON CONFLICT(self_chat) DO UPDATE SET kind=excluded.kind,id=excluded.id,revision=excluded.revision,expires_ms=excluded.expires_ms").bind::<Text,_>(self_chat).bind::<Text,_>(kind).bind::<Text,_>(id).bind::<Text,_>(revision).bind::<BigInt,_>(now()+TTL).execute(c)?;
   stage_preview(c,self_chat,"forget",id,preview)
  })
 }
 pub(crate) fn take_self_forget(&self,self_chat:&str,id:&str,confirm_at:i64)->Result<Option<(String,String)>>{
  let mut c=self.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
   if !preview_confirmed(c,self_chat,"forget",id,confirm_at)?{return Ok(None)}
   let row=sql_query("SELECT kind,id,revision FROM v18_self_forget WHERE self_chat=? AND id=? AND expires_ms>?").bind::<Text,_>(self_chat).bind::<Text,_>(id).bind::<BigInt,_>(now()).load::<Forget>(c)?.pop();
   let Some(row)=row else{return Ok(None)};ensure!(row.id==id,"forget target mismatch");
   sql_query("DELETE FROM v18_self_forget WHERE self_chat=?").bind::<Text,_>(self_chat).execute(c)?;delete_preview(c,self_chat,"forget")?;Ok(Some((row.kind,row.revision)))
  })
 }
}
fn stage_preview(c:&mut SqliteConnection,self_chat:&str,purpose:&str,id:&str,preview:&str)->Result<()>{
 let full=format!("WaCopilot — {preview}");
 sql_query("INSERT INTO v18_self_preview(self_chat,purpose,item,digest,accepted_ms,expires_ms) VALUES(?,?,?,?,0,?) ON CONFLICT(self_chat,purpose) DO UPDATE SET item=excluded.item,digest=excluded.digest,accepted_ms=0,expires_ms=excluded.expires_ms").bind::<Text,_>(self_chat).bind::<Text,_>(purpose).bind::<Text,_>(id).bind::<Text,_>(digest(&full)).bind::<BigInt,_>(now()+TTL).execute(c)?;Ok(())
}
fn preview_confirmed(c:&mut SqliteConnection,self_chat:&str,purpose:&str,id:&str,confirm_at:i64)->Result<bool>{
 Ok(sql_query("SELECT COUNT(*) AS n FROM v18_self_preview WHERE self_chat=? AND purpose=? AND item=? AND accepted_ms>0 AND accepted_ms<? AND expires_ms>?").bind::<Text,_>(self_chat).bind::<Text,_>(purpose).bind::<Text,_>(id).bind::<BigInt,_>(confirm_at).bind::<BigInt,_>(now()).get_result::<Count>(c)?.n==1)
}
fn delete_preview(c:&mut SqliteConnection,self_chat:&str,purpose:&str)->Result<()>{sql_query("DELETE FROM v18_self_preview WHERE self_chat=? AND purpose=?").bind::<Text,_>(self_chat).bind::<Text,_>(purpose).execute(c)?;Ok(())}
#[cfg(test)]mod tests{use super::*;
 #[test]fn focus_is_exact_and_confirmation_once(){let dir=tempfile::tempdir().unwrap();let path=dir.path().join("self.db");{let s=Store::open(&path).unwrap();s.set_self_focus("123@lid","456@lid").unwrap();s.stage_self_draft("123@lid","456@lid","draft-a","fp-a","fixture preview").unwrap();assert!(!s.take_self_draft("123@lid","456@lid","draft-a","fp-a",now()+1000).unwrap());s.self_preview_accepted("123@lid","WaCopilot — fixture preview").unwrap();assert!(s.self_focus("789@lid").unwrap().is_none());}let s=Store::open(&path).unwrap();assert!(!s.take_self_draft("123@lid","789@lid","draft-a","fp-a",now()+1000).unwrap());assert!(s.take_self_draft("123@lid","456@lid","draft-a","fp-a",now()+1000).unwrap());assert!(!s.take_self_draft("123@lid","456@lid","draft-a","fp-a",now()+1000).unwrap());s.clear_self_focus("123@lid",None).unwrap();assert!(s.self_focus("123@lid").unwrap().is_none());}
 #[test]fn generated_echo_guard_is_content_bound(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();s.mark_self_generated("fixture outgoing").unwrap();let mut c=s.0.lock().unwrap();assert!(generated(&mut c,"fixture outgoing").unwrap());assert!(!generated(&mut c,"different fixture").unwrap());}
}

#[cfg(test)]mod forget_tests{use super::*;#[test]fn forget_requires_matching_accepted_preview_and_new_confirmation(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let chat="123@lid";st.stage_self_forget(chat,"memory","fixture-memory-id","revision","delete preview").unwrap();assert!(st.take_self_forget(chat,"fixture-memory-id",now()+1000).unwrap().is_none());st.self_preview_accepted(chat,"WaCopilot — other preview").unwrap();assert!(st.take_self_forget(chat,"fixture-memory-id",now()+1000).unwrap().is_none());st.self_preview_accepted(chat,"WaCopilot — delete preview").unwrap();assert!(st.take_self_forget(chat,"other-memory-id",now()+1000).unwrap().is_none());assert!(st.take_self_forget(chat,"fixture-memory-id",now()-1000).unwrap().is_none());assert_eq!(st.take_self_forget(chat,"fixture-memory-id",now()+1000).unwrap(),Some(("memory".into(),"revision".into())));assert!(st.take_self_forget(chat,"fixture-memory-id",now()+1000).unwrap().is_none());}}
