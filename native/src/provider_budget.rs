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
fn event_limit()->i64{std::env::var("V17_EVENT_REQUESTS").ok().and_then(|v|v.parse().ok()).unwrap_or(18i64).clamp(8,128)}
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
 let n=sql_query("SELECT COALESCE(SUM(requests),0) AS n FROM v17_event_budget WHERE event_key=?").bind::<Text,_>(&key).get_result::<Count>(c)?.n;
 ensure!(n+units<=event_limit(),"event provider budget exhausted");
 sql_query("INSERT INTO v17_event_budget(event_key,requests,updated_ms) VALUES(?,?,CAST(unixepoch()*1000 AS INTEGER)) ON CONFLICT(event_key) DO UPDATE SET requests=requests+excluded.requests,updated_ms=excluded.updated_ms").bind::<Text,_>(key).bind::<BigInt,_>(units).execute(c)?;Ok(())
}
#[derive(Default,Debug,PartialEq)]struct Tokens{input:i64,output:i64,thinking:i64,cached:i64,known:bool}
fn tokens(v:&Value)->Tokens{
 let m=&v["usageMetadata"];let d=&v["usage"];
 let read=|x:&Value|x.as_u64().unwrap_or(0).min(i64::MAX as u64)as i64;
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
 Ok(json!({"window_days":30,"scope":"observed_http_completions_since_v17","event_request_limit":event_limit(),"billing_verified":false,"by_model_kind":rows.into_iter().map(|r|json!({"model":r.model,"kind":r.kind,"requests":r.requests,"unknown_usage":r.requests-r.known,"input_tokens":r.input_tokens,"output_tokens":r.output_tokens,"thinking_tokens":r.thinking_tokens,"cached_tokens":r.cached_tokens,"mean_latency_ms":r.latency_ms/r.requests.max(1)})).collect::<Vec<_>>()}))
}
fn daily_limit()->i64{std::env::var("V12_GEMINI_DAILY_REQUESTS").ok().and_then(|v|v.parse::<i64>().ok()).unwrap_or(200).clamp(1,10000)}
fn maintenance_limit(max:i64)->i64{max-((max+4)/5)}
fn budget_limit(kind:&str,max:i64)->i64{if matches!(kind,"memory_backfill"|"embedding_index"|"learning"){maintenance_limit(max)}else{max}}
impl Store{
    // Cheap preflight for maintenance only. Atomic reserve remains authoritative.
    pub(crate) fn maintenance_available(&self,kind:&str)->Result<bool>{
        ensure!(matches!(kind,"memory_backfill"|"embedding_index"|"learning"),"invalid maintenance kind");
        let day=chrono::Utc::now().format("%Y-%m-%d").to_string();let mut c=self.read()?;
        let n=sql_query("SELECT COALESCE(SUM(requests),0) AS n FROM provider_usage WHERE day=?").bind::<Text,_>(&day).get_result::<Count>(&mut *c)?.n;
        if n>=maintenance_limit(daily_limit()){return Ok(false)}
        if kind=="memory_backfill"{let n=sql_query("SELECT COALESCE(SUM(requests),0) AS n FROM provider_usage WHERE day=? AND kind='memory_backfill'").bind::<Text,_>(&day).get_result::<Count>(&mut *c)?.n;return Ok(n<crate::memory_backfill::daily_request_limit())}
        Ok(true)
    }
    pub fn provider_reserve(&self,kind:&str,units:i64)->Result<()>{
        ensure!((1..=64).contains(&units),"invalid provider units");
        let max=daily_limit();
        let day=chrono::Utc::now().format("%Y-%m-%d").to_string();let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<(),anyhow::Error,_>(|c|{
            sql_query("DELETE FROM v17_event_budget WHERE updated_ms<CAST(unixepoch()*1000 AS INTEGER)-604800000").execute(c)?;
            reserve_event(c,units)?;
            let used=sql_query("SELECT COALESCE(SUM(requests),0) AS n FROM provider_usage WHERE day=?").bind::<Text,_>(&day).get_result::<Count>(c)?.n;
            ensure!(used+units<=budget_limit(kind,max),"daily provider budget exhausted");
            if kind=="memory_backfill"{
                let n=sql_query("SELECT COALESCE(SUM(requests),0) AS n FROM provider_usage WHERE day=? AND kind='memory_backfill'").bind::<Text,_>(&day).get_result::<Count>(c)?.n;
                ensure!(n+units<=crate::memory_backfill::daily_request_limit(),"daily provider budget exhausted");
            }
            sql_query("INSERT INTO provider_usage(day,kind,requests) VALUES(?,?,?) ON CONFLICT(day,kind) DO UPDATE SET requests=requests+excluded.requests").bind::<Text,_>(&day).bind::<Text,_>(kind).bind::<BigInt,_>(units).execute(c)?;
            Ok(())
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
        Ok(json!({"day_utc":day,"reserved_provider_requests":requests,"daily_limit":daily_limit(),"interactive_reserve_requests":daily_limit()-maintenance_limit(daily_limit()),"maintenance_admission_remaining":(maintenance_limit(daily_limit())-requests).max(0),"requests_by_kind":by_kind,"decision_api":decisions,"provider_meter":metering,"provider_latency":latency_status(self).unwrap_or(Value::Null),"cached_memory_vectors":vectors,"vector_bytes":vectors*768*4,"actual_billing_verified":false}))
    }
}
#[cfg(test)]mod interactive_budget_tests{use super::*;
#[test]fn maintenance_cannot_consume_reserved_interactive_capacity(){for kind in ["memory_backfill","embedding_index","learning"]{assert_eq!(budget_limit(kind,200),160);assert_eq!(budget_limit(kind,1),0);}for kind in ["autopilot","voice_reasoning","voice_probe","call_summary","embedding_query"]{assert_eq!(budget_limit(kind,200),200);}assert_eq!(maintenance_limit(21),16);}}

#[cfg(test)]mod v17_tests{use super::*;
 #[test]fn usage_distinguishes_thinking_cache_and_unknown(){let t=tokens(&json!({"usageMetadata":{"promptTokenCount":100,"candidatesTokenCount":20,"thoughtsTokenCount":30,"cachedContentTokenCount":5,"totalTokenCount":150}}));assert_eq!(t,Tokens{input:100,output:20,thinking:30,cached:5,known:true});assert!(!tokens(&json!({})).known);}
 #[tokio::test]async fn event_reservation_survives_multiple_stages(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();event_scope("fixture","id",async{let mut c=s.0.lock().unwrap();reserve_event(&mut c,event_limit()).unwrap();assert!(reserve_event(&mut c,1).is_err());}).await;event_scope("fixture","id",async{let mut c=s.0.lock().unwrap();assert!(reserve_event(&mut c,1).is_err());}).await;event_scope("fixture","new",async{let mut c=s.0.lock().unwrap();assert!(reserve_event(&mut c,1).is_ok());}).await;}
}

#[cfg(test)]mod v17_latency_tests{use super::*;
 #[test]fn persisted_percentiles_survive_reopen(){let dir=tempfile::tempdir().unwrap();let path=dir.path().join("meter.sqlite");{let st=Store::open(&path).unwrap();for i in 0..100{record(&st,"fixture","autopilot",None,if i<95{300}else{2000});}}let st=Store::open(&path).unwrap();let r=latency_status(&st).unwrap();assert_eq!(r["by_kind_model"][0]["samples"],100);assert_eq!(r["by_kind_model"][0]["p50_ms_upper"],300);assert_eq!(r["by_kind_model"][0]["p95_ms_upper"],300);assert_eq!(r["by_kind_model"][0]["p99_ms_upper"],2500);assert!(quantile(&[(i64::MAX,1)],99).is_none());}
}

#[cfg(test)]mod v17_maintenance_preflight_tests{
 use super::*;
 #[test]fn preflight_preserves_interactive_reserve_without_charging(){
  let st=Store::open(std::path::Path::new(":memory:")).unwrap();
  let day=chrono::Utc::now().format("%Y-%m-%d").to_string();
  {let mut c=st.0.lock().unwrap();sql_query("INSERT INTO provider_usage(day,kind,requests) VALUES(?,'fixture',?)").bind::<Text,_>(&day).bind::<BigInt,_>(maintenance_limit(daily_limit())).execute(&mut *c).unwrap();}
  for k in ["learning","memory_backfill","embedding_index"]{assert!(!st.maintenance_available(k).unwrap());}
  assert!(st.maintenance_available("autopilot").is_err());
  assert_eq!(st.provider_usage().unwrap()["reserved_provider_requests"],maintenance_limit(daily_limit()));
  assert!(st.provider_reserve("learning",1).is_err());
  if daily_limit()>maintenance_limit(daily_limit()){st.provider_reserve("autopilot",1).unwrap();}
 }
}
