//! Structured operational telemetry. Never accept message content, identifiers, URLs or provider errors.
use serde_json::{json,Value};
use std::{collections::VecDeque,sync::{LazyLock,Mutex}};
use std::sync::atomic::{AtomicU64,Ordering};
static SEQ:AtomicU64=AtomicU64::new(0);
const CAPACITY:usize=2048;
static RECENT:LazyLock<Mutex<VecDeque<Value>>>=LazyLock::new(||Mutex::new(VecDeque::with_capacity(CAPACITY)));
static OUTPUT_ERRORS:AtomicU64=AtomicU64::new(0);
static COMMITTED_NEXT:AtomicU64=AtomicU64::new(0);
static FLUSH_LOCK:Mutex<()>=Mutex::new(());
static INSTANCE:LazyLock<String>=LazyLock::new(||format!("{:016x}",rand::random::<u64>()));
fn severity(event:&str,code:&str)->&'static str{
 if matches!(event,"media_setup_failed"|"fault_open")||matches!(code,"failed"|"failed_no_retry"|"unknown_no_retry"|"blocked_before_dispatch"|"unavailable"|"provider_error"|"provider_timeout"|"provider_invalid_json"|"provider_invalid_decision"){"warn"}else{"info"}
}
pub(crate) fn emit(component:&'static str,event:&'static str,code:&'static str,n:u64,elapsed_ms:u64){
 let severity=severity(event,code);
 let Ok(mut rows)=RECENT.lock()else{OUTPUT_ERRORS.fetch_add(1,Ordering::Relaxed);return};
 let row=json!({"schema":"bea.ops.v1","instance":INSTANCE.as_str(),"level":severity,"at":chrono::Utc::now().to_rfc3339(),"seq":SEQ.fetch_add(1,Ordering::Relaxed),"component":component,"event":event,"code":code,"count":n,"elapsed_ms":elapsed_ms,"version":env!("CARGO_PKG_VERSION")});
 if rows.len()>=CAPACITY{rows.pop_front();}rows.push_back(row.clone());drop(rows);
 use std::io::Write;
 if writeln!(std::io::stdout().lock(),"{row}").is_err(){OUTPUT_ERRORS.fetch_add(1,Ordering::Relaxed);}
}
pub(crate) fn snapshot()->Value{
 let rows=RECENT.lock().map(|r|r.iter().rev().take(8).cloned().collect::<Vec<_>>()).unwrap_or_default();
 json!({"schema":"bea.ops.v1","instance":INSTANCE.as_str(),"recent":rows,"scope":"process_local","capacity":CAPACITY,"output_errors":OUTPUT_ERRORS.load(Ordering::Relaxed),"private_payloads":false})
}
pub(crate) fn outcome(s:&str)->&'static str{match s{"accepted"=>"accepted","draft_ready"=>"draft_ready","needs_owner"=>"needs_owner","skipped"=>"skipped","unknown_no_retry"=>"unknown_no_retry","failed_no_retry"=>"failed_no_retry","blocked_before_dispatch"=>"blocked_before_dispatch","superseded"=>"superseded","handled_outgoing"=>"handled_outgoing",_=>"other"}}
pub(crate) fn reason(s:&str)->&'static str{match s{"review_support_unverified"=>"review_support_unverified","routing_safety"=>"routing_safety","owner_active"=>"owner_active","global_pause"=>"global_pause","provider_timeout"=>"provider_timeout","provider_budget"=>"provider_budget","generation_abstained"=>"generation_abstained","route_uncertain"=>"route_uncertain","in_scope"=>"in_scope","clarification"=>"clarification","no_response_needed"=>"no_response_needed","media_unavailable"=>"media_unavailable","stale_context"=>"stale_context","ok"=>"ok","provider_error"=>"provider_error","provider_invalid_json"=>"provider_invalid_json","provider_invalid_decision"=>"provider_invalid_decision",_=>"other"}}
#[cfg(test)]mod tests{use super::*;#[test]fn voice_failure_is_warning_regardless_of_redacted_cause(){assert_eq!(severity("media_setup_failed","media_backend_failure"),"warn");assert_eq!(severity("fault_open","outbound_voice_media_failed"),"warn");assert_eq!(severity("fault_recovered","outbound_voice_media_failed"),"info");assert_eq!(severity("runtime_check","healthy"),"info");assert_eq!(severity("runtime_check","failed"),"warn");}#[test]fn arbitrary_input_is_never_logged_as_code(){assert_eq!(reason("private-message-or-token"),"other");assert_eq!(outcome("private-id"),"other");assert_eq!(reason("review_support_unverified"),"review_support_unverified");}}

use diesel::{Connection,RunQueryDsl,sql_query,QueryableByName,SqliteConnection,sql_types::{Text,BigInt}};
use anyhow::{Result,Context,ensure};
pub(crate) fn init(c:&mut SqliteConnection)->Result<()>{
 sql_query("CREATE TABLE IF NOT EXISTS bea_ops_events(id INTEGER PRIMARY KEY AUTOINCREMENT,instance TEXT NOT NULL,seq INTEGER NOT NULL,at_ms INTEGER NOT NULL,payload TEXT NOT NULL,UNIQUE(instance,seq))").execute(c)?;
 sql_query("CREATE TABLE IF NOT EXISTS bea_ops_checkpoint(instance TEXT PRIMARY KEY,next_seq INTEGER NOT NULL,missing INTEGER NOT NULL,updated_ms INTEGER NOT NULL)").execute(c)?;
 Ok(())
}
#[derive(QueryableByName)]struct Checkpoint{#[diesel(sql_type=BigInt)]next_seq:i64,#[diesel(sql_type=BigInt)]missing:i64}
fn persist_batch(c:&mut SqliteConnection,instance:&str,events:&[Value],at:i64)->Result<Value>{
 let mut cp=sql_query("SELECT next_seq,missing FROM bea_ops_checkpoint WHERE instance=?").bind::<Text,_>(instance).load::<Checkpoint>(c)?.pop().unwrap_or(Checkpoint{next_seq:0,missing:0});
 let mut inserted=0;let previous_missing=cp.missing;
 for row in events{
  let seq=row["seq"].as_i64().context("log sequence invalid")?;
  ensure!(row["schema"]=="bea.ops.v1"&&row["instance"]==instance&&seq>=0,"log schema mismatch");
  if seq<cp.next_seq{continue}
  cp.missing=cp.missing.saturating_add(seq-cp.next_seq);
  inserted+=sql_query("INSERT OR IGNORE INTO bea_ops_events(instance,seq,at_ms,payload) VALUES(?,?,?,?)").bind::<Text,_>(instance).bind::<BigInt,_>(seq).bind::<BigInt,_>(at).bind::<Text,_>(row.to_string()).execute(c)?;
  cp.next_seq=seq.saturating_add(1);
 }
 sql_query("INSERT INTO bea_ops_checkpoint(instance,next_seq,missing,updated_ms) VALUES(?,?,?,?) ON CONFLICT(instance) DO UPDATE SET next_seq=excluded.next_seq,missing=excluded.missing,updated_ms=excluded.updated_ms").bind::<Text,_>(instance).bind::<BigInt,_>(cp.next_seq).bind::<BigInt,_>(cp.missing).bind::<BigInt,_>(at).execute(c)?;
 if inserted>0{
  // Locate the retention boundary by the indexed row ID, rather than a full NOT IN scan.
  sql_query("DELETE FROM bea_ops_events WHERE id < (SELECT id FROM bea_ops_events ORDER BY id DESC LIMIT 1 OFFSET 4095)").execute(c)?;
  sql_query("DELETE FROM bea_ops_checkpoint WHERE instance NOT IN (SELECT instance FROM bea_ops_checkpoint ORDER BY updated_ms DESC LIMIT 32)").execute(c)?;
 }
 Ok(json!({"persisted":inserted,"new_missing":cp.missing-previous_missing,"missing_current_instance":cp.missing,"next_seq":cp.next_seq,"output_errors":OUTPUT_ERRORS.load(Ordering::Relaxed),"retention":4096,"crash_tail_not_guaranteed":true}))
}
pub(crate) fn flush(st:&crate::store::Store)->Result<Value>{
 let _guard=FLUSH_LOCK.lock().map_err(|_|anyhow::anyhow!("log flush unavailable"))?;
 let next=COMMITTED_NEXT.load(Ordering::Acquire);
 let rows=RECENT.lock().map_err(|_|anyhow::anyhow!("log ring unavailable"))?.iter().filter(|row|row["seq"].as_u64().is_some_and(|seq|seq>=next)).cloned().collect::<Vec<_>>();
 let mut c=st.0.lock()?;
 let v=c.transaction::<_,anyhow::Error,_>(|c|persist_batch(c,INSTANCE.as_str(),&rows,chrono::Utc::now().timestamp_millis()))?;
 // Move the process cursor only after a successful durable commit.
 if let Some(n)=v["next_seq"].as_u64(){COMMITTED_NEXT.store(n,Ordering::Release);}
 Ok(v)
}
pub(crate) fn history(st:&crate::store::Store,limit:i64)->Result<Value>{
 #[derive(QueryableByName)]struct Row{#[diesel(sql_type=Text)]payload:String}
 let mut c=st.read()?;
 let rows=sql_query("SELECT payload FROM bea_ops_events ORDER BY id DESC LIMIT ?").bind::<BigInt,_>(limit.clamp(1,100)).load::<Row>(&mut *c)?;
 Ok(json!({"persistent":true,"events":rows.into_iter().map(|r|serde_json::from_str::<Value>(&r.payload)).collect::<std::result::Result<Vec<_>,_>>()?,"retention":4096,"private_payloads":false,"crash_tail_not_guaranteed":true}))
}
#[cfg(test)]mod durable_tests{use super::*;#[test]fn gap_and_duplicate_are_distinct(){
 let st=crate::store::Store::open(std::path::Path::new(":memory:")).unwrap();let mut c=st.0.lock().unwrap();
 let events=vec![json!({"schema":"bea.ops.v1","instance":"fixture","seq":2}),json!({"schema":"bea.ops.v1","instance":"fixture","seq":3})];
 let v=persist_batch(&mut c,"fixture",&events,1).unwrap();assert_eq!(v["persisted"],2);assert_eq!(v["new_missing"],2);
 let v=persist_batch(&mut c,"fixture",&events,2).unwrap();assert_eq!(v["persisted"],0);assert_eq!(v["new_missing"],0);assert_eq!(v["missing_current_instance"],2);
}}
