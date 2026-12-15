//! Shared local admission and provider metering. No payloads, identifiers or secrets in telemetry.
use crate::store::Store;
use anyhow::{Result,ensure};
use serde_json::{Value,json};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection,sql_types::{Text,BigInt}};
use sha2::{Sha256,Digest};
use std::future::Future;
tokio::task_local!{static EVENT_KEY:String;}
pub async fn event_scope<F:Future>(chat:&str,mid:&str,f:F)->F::Output{
 let key=format!("{:x}",Sha256::digest(format!("{chat}\0{mid}").as_bytes()));
 EVENT_KEY.scope(key,f).await
}
#[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}
pub fn init(c:&mut diesel::SqliteConnection)->Result<()>{
 sql_query("CREATE TABLE IF NOT EXISTS v17_event_budget(event_key TEXT PRIMARY KEY,requests INTEGER NOT NULL,updated_ms INTEGER NOT NULL)").execute(c)?;
 sql_query("CREATE TABLE IF NOT EXISTS v17_provider_meter(day TEXT NOT NULL,model TEXT NOT NULL,kind TEXT NOT NULL,requests INTEGER NOT NULL,known INTEGER NOT NULL,input_tokens INTEGER NOT NULL,output_tokens INTEGER NOT NULL,thinking_tokens INTEGER NOT NULL,cached_tokens INTEGER NOT NULL,latency_ms INTEGER NOT NULL,PRIMARY KEY(day,model,kind))").execute(c)?;
 sql_query("CREATE TABLE IF NOT EXISTS v17_provider_latency(day TEXT NOT NULL,kind TEXT NOT NULL,model TEXT NOT NULL,bucket_ms INTEGER NOT NULL,n INTEGER NOT NULL,PRIMARY KEY(day,kind,model,bucket_ms))").execute(c)?;
 sql_query("DELETE FROM v17_provider_latency WHERE day<date('now','-30 days')").execute(c)?;
 sql_query("CREATE INDEX IF NOT EXISTS v17_event_budget_expiry ON v17_event_budget(updated_ms)").execute(c)?;
 sql_query("DELETE FROM v17_event_budget WHERE updated_ms<CAST(unixepoch()*1000 AS INTEGER)-604800000").execute(c)?;Ok(())
}
fn reserve_event(c:&mut diesel::SqliteConnection,units:i64)->Result<()>{
 let Ok(key)=EVENT_KEY.try_with(Clone::clone)else{return Ok(())};
 sql_query("INSERT INTO v17_event_budget(event_key,requests,updated_ms) VALUES(?,?,CAST(unixepoch()*1000 AS INTEGER)) ON CONFLICT(event_key) DO UPDATE SET requests=requests+excluded.requests,updated_ms=excluded.updated_ms").bind::<Text,_>(key).bind::<BigInt,_>(units).execute(c)?;Ok(())
}
#[derive(Default,Debug,PartialEq)]struct Tokens{input:i64,output:i64,thinking:i64,cached:i64,known:bool}
fn tokens(v:&Value)->Tokens{
 let m=&v["usageMetadata"];let d=&v["usage"];
 let read=|x:&Value|x.as_u64().unwrap_or(0).min(i64::MAX as u64)as i64;
 if d["prompt_tokens"].is_u64()&&d["completion_tokens"].is_u64(){return Tokens{input:read(&d["prompt_tokens"]),output:read(&d["completion_tokens"]),known:true,..Tokens::default()}}
 if d["total_input_tokens"].is_u64(){return Tokens{input:read(&d["total_input_tokens"]),known:true,..Tokens::default()}}
 Tokens{input:read(&m["promptTokenCount"]),output:read(&m["candidatesTokenCount"]),thinking:read(&m["thoughtsTokenCount"]),cached:read(&m["cachedContentTokenCount"]),known:m["promptTokenCount"].is_u64()&&m["totalTokenCount"].is_u64()}
}
pub fn record(st:&Store,model:&str,kind:&str,response:Option<&Value>,latency_ms:u64){
 let t=response.map(tokens).unwrap_or_default();
 let Ok(mut c)=st.0.lock()else{return};
 let _=sql_query("INSERT INTO v17_provider_meter(day,model,kind,requests,known,input_tokens,output_tokens,thinking_tokens,cached_tokens,latency_ms) VALUES(date('now'),?,?,1,?,?,?,?,?,?) ON CONFLICT(day,model,kind) DO UPDATE SET requests=requests+1,known=known+excluded.known,input_tokens=input_tokens+excluded.input_tokens,output_tokens=output_tokens+excluded.output_tokens,thinking_tokens=thinking_tokens+excluded.thinking_tokens,cached_tokens=cached_tokens+excluded.cached_tokens,latency_ms=latency_ms+excluded.latency_ms")
 .bind::<Text,_>(model).bind::<Text,_>(kind).bind::<BigInt,_>(if t.known{1i64}else{0}).bind::<BigInt,_>(t.input).bind::<BigInt,_>(t.output).bind::<BigInt,_>(t.thinking).bind::<BigInt,_>(t.cached).bind::<BigInt,_>(latency_ms.min(i64::MAX as u64)as i64).execute(&mut *c);
 let _=sql_query("INSERT INTO v17_provider_latency(day,kind,model,bucket_ms,n) VALUES(date('now'),?,?,?,1) ON CONFLICT(day,kind,model,bucket_ms) DO UPDATE SET n=n+1").bind::<Text,_>(kind).bind::<Text,_>(model).bind::<BigInt,_>(latency_bucket(latency_ms)).execute(&mut *c);

}
const LATENCY_BUCKETS:[i64;14]=[25,50,100,200,300,500,750,1000,1500,2500,5000,10000,30000,120000];
fn latency_bucket(ms:u64)->i64{LATENCY_BUCKETS.iter().copied().find(|&b|ms<=b as u64).unwrap_or(i64::MAX)}
fn quantile(rows:&[(i64,i64)],p:i64)->Option<i64>{let total=rows.iter().map(|r|r.1).sum::<i64>();if total==0{return None}let target=(total*p+99)/100;let mut seen=0;for &(bucket,n) in rows{seen+=n;if seen>=target{return (bucket!=i64::MAX).then_some(bucket)}}None}
fn latency_status(st:&Store)->Result<Value>{
 #[derive(QueryableByName)]struct Row{#[diesel(sql_type=Text)]kind:String,#[diesel(sql_type=Text)]model:String,#[diesel(sql_type=BigInt)]bucket_ms:i64,#[diesel(sql_type=BigInt)]n:i64}
 let mut c=st.read()?;let rows=sql_query("SELECT kind,model,bucket_ms,SUM(n) AS n FROM v17_provider_latency WHERE day>=date('now','-29 days') GROUP BY kind,model,bucket_ms ORDER BY kind,model,bucket_ms").load::<Row>(&mut *c)?;
 let mut groups=std::collections::BTreeMap::<(String,String),Vec<(i64,i64)>>::new();for r in rows{groups.entry((r.kind,r.model)).or_default().push((r.bucket_ms,r.n));}
 Ok(json!({"scope":"persisted_provider_http_completions_since_histogram_migration","window_days":30,"by_kind_model":groups.into_iter().map(|((kind,model),rows)|json!({"kind":kind,"model":model,"samples":rows.iter().map(|r|r.1).sum::<i64>(),"p50_ms_upper":quantile(&rows,50),"p95_ms_upper":quantile(&rows,95),"p99_ms_upper":quantile(&rows,99),"over_120s":rows.iter().filter(|r|r.0==i64::MAX).map(|r|r.1).sum::<i64>()})).collect::<Vec<_>>()}))
}
fn meter_status(st:&Store)->Result<Value>{
 #[derive(QueryableByName)]struct Row{#[diesel(sql_type=Text)]model:String,#[diesel(sql_type=Text)]kind:String,#[diesel(sql_type=BigInt)]requests:i64,#[diesel(sql_type=BigInt)]known:i64,#[diesel(sql_type=BigInt)]input_tokens:i64,#[diesel(sql_type=BigInt)]output_tokens:i64,#[diesel(sql_type=BigInt)]thinking_tokens:i64,#[diesel(sql_type=BigInt)]cached_tokens:i64,#[diesel(sql_type=BigInt)]latency_ms:i64}
 let mut c=st.read()?;
 let rows=sql_query("SELECT model,kind,SUM(requests) AS requests,SUM(known) AS known,SUM(input_tokens) AS input_tokens,SUM(output_tokens) AS output_tokens,SUM(thinking_tokens) AS thinking_tokens,SUM(cached_tokens) AS cached_tokens,SUM(latency_ms) AS latency_ms FROM v17_provider_meter WHERE day>=date('now','-29 days') GROUP BY model,kind ORDER BY model,kind").load::<Row>(&mut *c)?;
 Ok(json!({"window_days":30,"scope":"observed_http_completions_since_v17","event_request_limit":Value::Null,"billing_verified":false,"by_model_kind":rows.into_iter().map(|r|json!({"model":r.model,"kind":r.kind,"requests":r.requests,"unknown_usage":r.requests-r.known,"input_tokens":r.input_tokens,"output_tokens":r.output_tokens,"thinking_tokens":r.thinking_tokens,"cached_tokens":r.cached_tokens,"mean_latency_ms":r.latency_ms/r.requests.max(1)})).collect::<Vec<_>>()}))
}
impl Store{
    // Compatibility admission interface: no application-level request quotas.
    // The provider may still enforce its own rate limits, and callers retain
    // circuit breakers, deadlines and bounded retries.
    pub(crate) fn maintenance_available(&self,kind:&str)->Result<bool>{self.maintenance_headroom(kind,1)}
    pub(crate) fn maintenance_headroom(&self,kind:&str,units:i64)->Result<bool>{
        ensure!((1..=4).contains(&units),"invalid maintenance preflight");
        ensure!(matches!(kind,"memory_backfill"|"embedding_index"|"learning"),"invalid maintenance kind");
        Ok(true)
    }
    pub fn provider_reserve(&self,kind:&str,units:i64)->Result<()>{self.provider_reserve_tracked(kind,units).map(|_|())}
    pub(crate) fn provider_reserve_tracked(&self,kind:&str,units:i64)->Result<Option<String>>{self.provider_reserve_model(kind,None,units)}
    pub(crate) fn provider_reserve_model(&self,kind:&str,model:Option<&str>,units:i64)->Result<Option<String>>{
        ensure!((1..=64).contains(&units),"invalid provider units");
        let day=chrono::Utc::now().format("%Y-%m-%d").to_string();let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<Option<String>,anyhow::Error,_>(|c|{
            sql_query("DELETE FROM v17_event_budget WHERE updated_ms<CAST(unixepoch()*1000 AS INTEGER)-604800000").execute(c)?;
            let attempt=crate::cost_ledger::admit_provider(c,kind,model,units)?;
            if let Some(id)=attempt.as_deref(){crate::cost_ledger::provenance(c,id,kind,model)?;}
            reserve_event(c,units)?;
            sql_query("INSERT INTO provider_usage(day,kind,requests) VALUES(?,?,?) ON CONFLICT(day,kind) DO UPDATE SET requests=requests+excluded.requests").bind::<Text,_>(&day).bind::<Text,_>(kind).bind::<BigInt,_>(units).execute(c)?;
            Ok(attempt)
        })
    }
    pub fn provider_usage(&self)->Result<Value>{
        let day=chrono::Utc::now().format("%Y-%m-%d").to_string();let mut c=self.read()?;
        let requests=sql_query("SELECT COALESCE(SUM(requests),0) AS n FROM provider_usage WHERE day=?").bind::<Text,_>(&day).get_result::<Count>(&mut *c)?.n;
        let vectors=sql_query("SELECT COUNT(*) AS n FROM memory_vectors").get_result::<Count>(&mut *c)?.n;
        #[derive(QueryableByName)]struct Usage{#[diesel(sql_type=Text)]kind:String,#[diesel(sql_type=BigInt)]requests:i64}
        let by_kind=sql_query("SELECT kind,requests FROM provider_usage WHERE day=? ORDER BY kind").bind::<Text,_>(&day).load::<Usage>(&mut *c)?.into_iter().map(|r|json!({"kind":r.kind,"requests":r.requests})).collect::<Vec<_>>();
        drop(c);
        let decisions=crate::gemini_decisions::usage(self).unwrap_or(Value::Null);
        let metering=meter_status(self).unwrap_or(Value::Null);
        Ok(json!({"day_utc":day,"reserved_provider_requests":requests,"daily_limit":Value::Null,"interactive_reserve_requests":Value::Null,"maintenance_admission_remaining":Value::Null,"application_request_limits_enabled":false,"requests_by_kind":by_kind,"decision_api":decisions,"provider_meter":metering,"provider_latency":latency_status(self).unwrap_or(Value::Null),"cached_memory_vectors":vectors,"vector_bytes":vectors*768*4,"actual_billing_verified":false}))
    }
}
#[cfg(test)]mod v17_tests{use super::*;
 #[test]fn usage_distinguishes_thinking_cache_and_unknown(){let t=tokens(&json!({"usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":20,"thoughtsTokenCount":30,"cachedContentTokenCount":5,"totalTokenCount":150}}));assert_eq!(t,Tokens{input:100,output:20,thinking:30,cached:5,known:true});assert!(!tokens(&json!({})).known);}
 #[tokio::test]async fn event_reservation_survives_multiple_stages(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();event_scope("fixture","id",async{let mut c=s.0.lock().unwrap();reserve_event(&mut c,128).unwrap();assert!(reserve_event(&mut c,1).is_ok());}).await;event_scope("fixture","id",async{let mut c=s.0.lock().unwrap();assert!(reserve_event(&mut c,1).is_ok());}).await;event_scope("fixture","new",async{let mut c=s.0.lock().unwrap();assert!(reserve_event(&mut c,1).is_ok());}).await;}
}

#[cfg(test)]mod v17_latency_tests{use super::*;
 #[test]fn persisted_percentiles_survive_reopen(){let dir=tempfile::tempdir().unwrap();let path=dir.path().join("meter.sqlite");{let st=Store::open(&path).unwrap();for i in 0..100{record(&st,"fixture","autopilot",None,if i<95{300}else{2000});}}let st=Store::open(&path).unwrap();let r=latency_status(&st).unwrap();assert_eq!(r["by_kind_model"][0]["samples"],100);assert_eq!(r["by_kind_model"][0]["p50_ms_upper"],300);assert_eq!(r["by_kind_model"][0]["p95_ms_upper"],300);assert_eq!(r["by_kind_model"][0]["p99_ms_upper"],2500);assert!(quantile(&[(i64::MAX,1)],99).is_none());}
}


#[cfg(test)]mod v17_unmetered_tests{use super::*;
 #[test]fn usage_is_counted_but_daily_and_memory_quotas_do_not_block(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  let day=chrono::Utc::now().format("%Y-%m-%d").to_string();
  {let mut c=st.0.lock().unwrap();sql_query("INSERT INTO provider_usage(day,kind,requests) VALUES(?,'memory_backfill',100000)").bind::<Text,_>(&day).execute(&mut *c).unwrap();}
  assert!(st.maintenance_headroom("memory_backfill",2).unwrap());
  assert!(st.maintenance_available("learning").unwrap());
  assert!(st.maintenance_available("autopilot").is_err());
  st.provider_reserve("memory_backfill",2).unwrap();st.provider_reserve("autopilot",1).unwrap();
  let u=st.provider_usage().unwrap();assert_eq!(u["reserved_provider_requests"],100003);assert_eq!(u["daily_limit"],Value::Null);assert_eq!(u["application_request_limits_enabled"],false);
 }
}
