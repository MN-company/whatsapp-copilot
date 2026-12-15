//! Persistent monetary reservations: each provider attempt is claimed once.
//! Unknown outcomes retain their conservative reservation. No real provider
//! billing is inferred. Configured budgets gate metered requests before transport.
use crate::{store::Store,cost_router::{Budget,Task}};
use anyhow::{Result,Context,ensure};
use serde_json::{Value,json};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection,SqliteConnection,sql_types::{Text,BigInt}};
const MAX_MICROS:i64=1_000_000_000_000;
pub fn init(c:&mut SqliteConnection)->Result<()>{
 sql_query("CREATE TABLE IF NOT EXISTS v18_cost_settings(id INTEGER PRIMARY KEY CHECK(id=1),total INTEGER NOT NULL,audio INTEGER NOT NULL,revision INTEGER NOT NULL)").execute(c)?;
 sql_query("CREATE TABLE IF NOT EXISTS v18_cost_attempts(id TEXT PRIMARY KEY,period TEXT NOT NULL,class TEXT NOT NULL,reserved INTEGER NOT NULL,charged INTEGER NOT NULL,state TEXT NOT NULL)").execute(c)?;
 sql_query("CREATE INDEX IF NOT EXISTS v18_cost_period ON v18_cost_attempts(period,class)").execute(c)?;
 sql_query("CREATE TABLE IF NOT EXISTS v18_cost_provenance(id TEXT PRIMARY KEY,kind TEXT NOT NULL,model TEXT NOT NULL,created_ms INTEGER NOT NULL,source TEXT NOT NULL DEFAULT '',receipt_digest TEXT NOT NULL DEFAULT '')").execute(c)?;
 sql_query("CREATE TABLE IF NOT EXISTS v18_price_settings(id INTEGER PRIMARY KEY CHECK(id=1),revision INTEGER NOT NULL,body TEXT NOT NULL)").execute(c)?;Ok(())
}
#[derive(QueryableByName)]struct Config{#[diesel(sql_type=BigInt)]total:i64,#[diesel(sql_type=BigInt)]audio:i64,#[diesel(sql_type=BigInt)]revision:i64}
#[derive(QueryableByName)]struct Amount{#[diesel(sql_type=BigInt)]n:i64}
#[derive(QueryableByName)]struct Attempt{#[diesel(sql_type=Text)]period:String,#[diesel(sql_type=Text)]class:String,#[diesel(sql_type=BigInt)]reserved:i64,#[diesel(sql_type=BigInt)]charged:i64,#[diesel(sql_type=Text)]state:String}
fn config(c:&mut SqliteConnection)->Result<Option<Config>>{Ok(sql_query("SELECT total,audio,revision FROM v18_cost_settings WHERE id=1").load::<Config>(c)?.pop())}
fn period()->String{chrono::Utc::now().format("%Y-%m").to_string()}
fn balance(c:&mut SqliteConnection,p:&str,cfg:&Config)->Result<Budget>{
 let mut used=|class:&str|->Result<u64>{let n=sql_query("SELECT COALESCE(SUM(charged),0) AS n FROM v18_cost_attempts WHERE period=? AND class=?").bind::<Text,_>(p).bind::<Text,_>(class).get_result::<Amount>(c)?.n;Ok(u64::try_from(n)?)};
 Ok(Budget{total:u64::try_from(cfg.total)?,audio_reserved:u64::try_from(cfg.audio)?,ordinary_spent:used("ordinary")?,audio_spent:used("audio")?})
}
// The operator supplies audited conservative per-kind ceilings (micro-USD per
// request) for the deployed model set and maximum request/session duration.
// Unknown pricing is never assumed to be free. No owner message content is used.
fn ceiling(prices:&Value,kind:&str,units:i64)->Result<i64>{
 ensure!((1..=64).contains(&units),"invalid provider units");
 let price=prices.get(kind).and_then(Value::as_i64).context("provider_price_unverified")?;
 ensure!((0..=MAX_MICROS).contains(&price),"invalid provider cost ceiling");
 price.checked_mul(units).filter(|v|*v<=MAX_MICROS).context("provider_cost_overflow")
}
fn kind_task(kind:&str)->Task{
 // Only actual transcription receives the protected audio allocation.
 if kind=="audio_transcription"{Task::Audio}else{Task::Text}
}
#[derive(QueryableByName)]struct PriceRow{#[diesel(sql_type=BigInt)]revision:i64,#[diesel(sql_type=Text)]body:String}
fn price_settings(c:&mut SqliteConnection)->Result<Option<(i64,Value)>>{
 let row=sql_query("SELECT revision,body FROM v18_price_settings WHERE id=1").load::<PriceRow>(c)?.pop();
 row.map(|r|{let v:Value=serde_json::from_str(&r.body)?;validate_prices(&v)?;Ok((r.revision,v))}).transpose()
}
fn valid_price_key(key:&str)->bool{
 let (kind,model)=key.split_once(':').map_or((key,None),|(a,b)|(a,Some(b)));
 !kind.is_empty()&&kind.len()<=64&&kind.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'_')&&model.is_none_or(|m|!m.is_empty()&&m.len()<=100&&m.bytes().all(|b|b.is_ascii_alphanumeric()||b"-._".contains(&b)))
}
fn validate_prices(v:&Value)->Result<()>{
 let fields=v.as_object().context("price table required")?;
 ensure!(fields.len()<=160&&v.to_string().len()<=16000,"price table limit");
 for (k,x) in fields{ensure!(valid_price_key(k)&&x.as_i64().is_some_and(|n|(1..=MAX_MICROS).contains(&n)),"invalid conservative price ceiling");}
 Ok(())
}
fn effective_prices(c:&mut SqliteConnection)->Result<Value>{
 if let Some((_,v))=price_settings(c)?{return Ok(v)}
 let raw=std::env::var("V18_PROVIDER_COST_CEILINGS").context("provider_price_unverified")?;
 ensure!(raw.len()<=16_000,"provider_price_unverified");
 {let v:Value=serde_json::from_str(&raw).context("provider_price_unverified")?;validate_prices(&v)?;Ok(v)}
}
fn model_ceiling(prices:&Value,kind:&str,model:Option<&str>,units:i64)->Result<i64>{
 let exact=model.map(|m|format!("{kind}:{m}"));
 if let Some(k)=exact.as_deref().filter(|k|prices.get(*k).is_some()){return ceiling(prices,k,units)}
 ceiling(prices,kind,units)
}
pub(crate) fn admit_provider(c:&mut SqliteConnection,kind:&str,model:Option<&str>,units:i64)->Result<Option<String>>{
 let Some(cfg)=config(c)?else{return Ok(None)};
 // Old/unbounded transports may not use a bounded-session tariff.
 ensure!(!matches!(kind,"live_session"|"live_session_resume"|"voice_probe"),"provider_stream_budget_unqualified");
 if matches!(kind,"live_session_bounded"|"voice_probe_bounded"){ensure!(units==1&&model.is_some(),"bounded voice reservation requires exact model");}
 // The dedicated adapter pins a reviewed :free model and provider, zero
 // price constraints, no fallback, and verifies reported cost after response.
 if matches!(kind,"openrouter_free_memory"|"openrouter_free_benchmark"|"openrouter_free_reactive"){return admit_priced(c,&cfg,kind,units,&json!({(kind):0})).map(Some);}
 let prices=effective_prices(c)?;
 let upper=if matches!(kind,"live_session_bounded"|"voice_probe_bounded"){ceiling(&prices,&format!("{kind}:{}",model.context("voice model required")?),1)?}else{model_ceiling(&prices,kind,model,units)?};
 admit_priced(c,&cfg,kind,1,&json!({(kind):upper})).map(Some)
}
fn admit_priced(c:&mut SqliteConnection,cfg:&Config,kind:&str,units:i64,prices:&Value)->Result<String>{
 let upper=ceiling(prices,kind,units)?;
 let task=kind_task(kind);let p=period();
 ensure!(balance(c,&p,cfg)?.admits(task,upper as u64),"monetary_budget_exhausted");
 // The same write transaction as request accounting reserves credit BEFORE
 // the request. Never refund a timeout or unknown billing outcome.
 let class=if task==Task::Audio{"audio"}else{"ordinary"};
 #[derive(QueryableByName)]struct Key{#[diesel(sql_type=Text)]id:String}
 let key=sql_query("SELECT lower(hex(randomblob(16))) AS id").get_result::<Key>(c)?.id;
 sql_query("INSERT INTO v18_cost_attempts(id,period,class,reserved,charged,state) VALUES(?,?,?,?,?,'reserved')").bind::<Text,_>(&key).bind::<Text,_>(&p).bind::<Text,_>(class).bind::<BigInt,_>(upper).bind::<BigInt,_>(upper).execute(c)?;
 Ok(key)
}
pub(crate) fn provenance(c:&mut SqliteConnection,id:&str,kind:&str,model:Option<&str>)->Result<()>{
 ensure!(!kind.is_empty()&&kind.len()<=128&&model.is_none_or(|m|m.len()<=300),"invalid cost metadata");
 sql_query("INSERT INTO v18_cost_provenance(id,kind,model,created_ms) VALUES(?,?,?,?)").bind::<Text,_>(id).bind::<Text,_>(kind).bind::<Text,_>(model.unwrap_or("")).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(c)?;Ok(())
}
fn valid_id(id:&str)->bool{(16..=128).contains(&id.len())&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')}
impl Store{
 pub fn v18_price_status(&self)->Result<Value>{
  let mut c=self.read()?;let stored=price_settings(&mut *c)?;
  let (revision,prices,source)=if let Some((r,v))=stored{(r,v,"dashboard")}else{(0,effective_prices(&mut *c).unwrap_or_else(|_|json!({})),"server_or_unconfigured")};
  Ok(json!({"revision":revision,"prices":prices,"source":source,"unit":"micro_usd_per_request","billing_verified":false}))
 }
 pub fn v18_price_configure(&self,prices:&Value,expected:i64)->Result<Value>{
  validate_prices(prices)?;let mut c=self.0.lock()?;let revision=c.transaction::<_,anyhow::Error,_>(|c|{
   let old=price_settings(c)?.map(|(r,_)|r).unwrap_or(0);ensure!(expected==old,"price_revision_conflict");
   let revision=old.checked_add(1).context("revision overflow")?;
   sql_query("INSERT INTO v18_price_settings(id,revision,body) VALUES(1,?,?) ON CONFLICT(id) DO UPDATE SET revision=excluded.revision,body=excluded.body").bind::<BigInt,_>(revision).bind::<Text,_>(prices.to_string()).execute(c)?;Ok(revision)
  })?;Ok(json!({"revision":revision,"prices":prices,"source":"dashboard","unit":"micro_usd_per_request","billing_verified":false}))
 }
 pub(crate) fn v18_route_snapshot(&self,kind:&str,models:&[String])->Result<Option<(Budget,Vec<Option<u64>>)>>{
  let mut c=self.read()?;let Some(cfg)=config(&mut *c)?else{return Ok(None)};
  // A budgeted route must use known ceilings; an empty table permits only the explicitly qualified free route.
  let prices=effective_prices(&mut *c).unwrap_or_else(|_|json!({}));
  let b=balance(&mut *c,&period(),&cfg)?;
  let costs=models.iter().map(|m|model_ceiling(&prices,kind,Some(m),1).ok().and_then(|n|u64::try_from(n).ok())).collect();
  Ok(Some((b,costs)))
 }
 pub fn v18_cost_configure(&self,total:i64,audio:i64,expected:i64)->Result<Value>{
  ensure!((0..=MAX_MICROS).contains(&total)&&(0..=total).contains(&audio),"invalid monetary budget");
  let mut c=self.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
   let old=config(c)?;let revision=old.as_ref().map(|x|x.revision).unwrap_or(0);ensure!(expected==revision,"budget_revision_conflict");
   let revision=revision.checked_add(1).context("revision overflow")?;
   sql_query("INSERT INTO v18_cost_settings(id,total,audio,revision) VALUES(1,?,?,?) ON CONFLICT(id) DO UPDATE SET total=excluded.total,audio=excluded.audio,revision=excluded.revision").bind::<BigInt,_>(total).bind::<BigInt,_>(audio).bind::<BigInt,_>(revision).execute(c)?;
   status(c,&period())
  })
 }
 pub fn v18_cost_status(&self)->Result<Value>{let mut c=self.read()?;status(&mut *c,&period())}
 // True is the only permission to issue a fresh provider request. A duplicate
 // attempt (even after restart) returns false, never replays.
 pub fn v18_cost_reserve(&self,id:&str,task:Task,upper:i64)->Result<bool>{
  ensure!(valid_id(id)&&(0..=MAX_MICROS).contains(&upper),"invalid reservation");
  let p=period();let class=if task==Task::Audio{"audio"}else{"ordinary"};
  let mut c=self.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
   if let Some(old)=sql_query("SELECT period,class,reserved,charged,state FROM v18_cost_attempts WHERE id=?").bind::<Text,_>(id).load::<Attempt>(c)?.pop(){ensure!(old.class==class&&old.reserved==upper,"reservation conflict");return Ok(false)}
   let cfg=config(c)?.context("monetary budget not configured")?;
   ensure!(balance(c,&p,&cfg)?.admits(task,upper as u64),"monetary_budget_exhausted");
   sql_query("INSERT INTO v18_cost_attempts(id,period,class,reserved,charged,state) VALUES(?,?,?,?,?,'reserved')").bind::<Text,_>(id).bind::<Text,_>(&p).bind::<Text,_>(class).bind::<BigInt,_>(upper).bind::<BigInt,_>(upper).execute(c)?;Ok(true)
  })
 }
 // A verified actual cost can settle once. An unknown transport or billing
 // outcome remains charged at the reservation, and can be reconciled later.
 pub fn v18_cost_settle(&self,id:&str,actual:Option<i64>)->Result<()>{
  ensure!(valid_id(id)&&actual.is_none_or(|n|(0..=MAX_MICROS).contains(&n)),"invalid settlement");
  let mut c=self.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
   let old=sql_query("SELECT period,class,reserved,charged,state FROM v18_cost_attempts WHERE id=?").bind::<Text,_>(id).get_result::<Attempt>(c)?;
   if old.state=="settled"{ensure!(actual==Some(old.charged),"settlement conflict");return Ok(())}
   let charged=actual.unwrap_or(old.reserved);
   let state=if actual.is_some(){"settled"}else{"unknown"};
   sql_query("UPDATE v18_cost_attempts SET charged=?,state=? WHERE id=?").bind::<BigInt,_>(charged).bind::<Text,_>(state).bind::<Text,_>(id).execute(c)?;
   sql_query("UPDATE v18_cost_provenance SET source=? WHERE id=?").bind::<Text,_>(if actual.is_some(){"provider_reported"}else{"unverified_reservation"}).bind::<Text,_>(id).execute(c)?;Ok(())
  })
 }
}
// Provider cost is a reported amount, not an invoice. Round positive fractions
// upward so a small unexpected paid charge cannot be treated as free.
pub fn reported_openrouter_cost(v:&Value)->Option<i64>{
 let n=v["usage"]["cost"].as_f64()?;
 if !n.is_finite()||n<0.0{return None}
 let micros=(n*1_000_000.0).ceil();
 if micros>MAX_MICROS as f64{return None}
 Some(if n>0.0{(micros as i64).max(1)}else{0})
}
pub fn reconcile(st:&Store,attempt:Option<&str>,actual:Option<i64>)->Result<()>{
 if let Some(id)=attempt{st.v18_cost_settle(id,actual)?;}Ok(())
}
fn status(c:&mut SqliteConnection,p:&str)->Result<Value>{
 let Some(cfg)=config(c)?else{return Ok(json!({"configured":false,"revision":0,"period":p,"unit":"micro_usd","live_provider_enforcement":false}))};
 let b=balance(c,p,&cfg)?;let mut count=|state:&str|->Result<i64>{Ok(sql_query("SELECT COUNT(*) AS n FROM v18_cost_attempts WHERE period=? AND state=?").bind::<Text,_>(p).bind::<Text,_>(state).get_result::<Amount>(c)?.n)};let settled=count("settled")?;let unknown=count("unknown")?;let reserved=count("reserved")?;Ok(json!({"settled_attempts":settled,"unknown_attempts":unknown,"reserved_attempts":reserved,"configured":true,"revision":cfg.revision,"period":p,"unit":"micro_usd","total":b.total,"audio_reserved":b.audio_reserved,"ordinary_charged":b.ordinary_spent,"audio_charged":b.audio_spent,"remaining":b.total.saturating_sub(b.ordinary_spent.saturating_add(b.audio_spent)),"live_provider_enforcement":true,"enforcement_scope":"metered_provider_reserve","streaming_blocked_until_qualified":true,"ceiling_source":"dashboard_or_operator_reviewed_per_kind_model","actual_billing_verified":false}))
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn persisted_reservations_protect_audio_and_never_repeat(){let dir=tempfile::tempdir().unwrap();let path=dir.path().join("v18.db");let id="fixture-text-000001";{let st=Store::open(&path).unwrap();st.v18_cost_configure(1000,300,0).unwrap();assert!(st.v18_cost_reserve(id,Task::Text,700).unwrap());assert!(!st.v18_cost_reserve(id,Task::Text,700).unwrap());assert!(st.v18_cost_reserve("fixture-text-000002",Task::Text,1).is_err());assert!(st.v18_cost_reserve("fixture-audio-00001",Task::Audio,300).unwrap());st.v18_cost_settle(id,None).unwrap();}let st=Store::open(&path).unwrap();assert!(!st.v18_cost_reserve(id,Task::Text,700).unwrap());assert_eq!(st.v18_cost_status().unwrap()["remaining"],0);st.v18_cost_settle(id,Some(500)).unwrap();assert_eq!(st.v18_cost_status().unwrap()["remaining"],200);}
 #[test]fn no_budget_no_request_and_overage_is_visible(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let id="fixture-cost-000001";assert!(st.v18_cost_reserve(id,Task::Text,0).is_err());st.v18_cost_configure(100,50,0).unwrap();assert!(st.v18_cost_configure(100,0,0).is_err());assert!(st.v18_cost_reserve(id,Task::Text,50).unwrap());st.v18_cost_settle(id,Some(101)).unwrap();assert_eq!(st.v18_cost_status().unwrap()["ordinary_charged"],101);assert!(st.v18_cost_reserve("fixture-cost-000002",Task::Audio,1).is_err());}
}

#[cfg(test)]mod admission_tests{use super::*;#[test]fn same_transaction_preserves_audio_and_unknown_price(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();s.v18_cost_configure(1000,300,0).unwrap();{let mut c=s.0.lock().unwrap();let cfg=config(&mut c).unwrap().unwrap();let prices=json!({"autopilot":700,"audio_transcription":100});admit_priced(&mut c,&cfg,"autopilot",1,&prices).unwrap();assert!(admit_priced(&mut c,&cfg,"autopilot",1,&prices).is_err());assert!(admit_priced(&mut c,&cfg,"unknown",1,&prices).is_err());admit_priced(&mut c,&cfg,"audio_transcription",3,&prices).unwrap();assert!(admit_priced(&mut c,&cfg,"audio_transcription",1,&prices).is_err());}assert_eq!(s.v18_cost_status().unwrap()["remaining"],0);}#[test]fn no_budget_preserves_v17_and_configured_unknown_fails(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();s.provider_reserve("fixture_unknown",1).unwrap();s.v18_cost_configure(1000,200,0).unwrap();assert!(s.provider_reserve("fixture_unknown",1).is_err());assert!(s.provider_reserve("live_session",1).is_err());}}

#[cfg(test)]mod v18_reported_cost_tests{use super::*;
 #[test]fn tracked_attempt_keeps_unknown_or_charges_reported_overage(){
 let s=Store::open(std::path::Path::new(":memory:")).unwrap();s.v18_cost_configure(1000,300,0).unwrap();
 let id=s.provider_reserve_tracked("openrouter_free_memory",1).unwrap().unwrap();
 reconcile(&s,Some(&id),reported_openrouter_cost(&json!({"usage":{"cost":0.0000011}}))).unwrap();
 let v=s.v18_cost_status().unwrap();assert_eq!(v["ordinary_charged"],2);assert_eq!(v["settled_attempts"],1);
 let id=s.provider_reserve_tracked("openrouter_free_memory",1).unwrap().unwrap();reconcile(&s,Some(&id),None).unwrap();
 assert_eq!(s.v18_cost_status().unwrap()["unknown_attempts"],1);
 assert_eq!(reported_openrouter_cost(&json!({"usage":{"cost":0}})),Some(0));assert_eq!(reported_openrouter_cost(&json!({"usage":{"cost":-1}})),None);assert_eq!(reported_openrouter_cost(&json!({})),None);
 }}

#[cfg(test)]mod v18_model_price_tests{use super::*;
 #[test]fn model_specific_price_is_reserved_and_no_unknown_cost(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();
 st.v18_price_configure(&json!({"autopilot:gemini-fixture":50,"autopilot":100}),0).unwrap();
 assert!(st.v18_price_configure(&json!({"autopilot":0}),1).is_err());
 assert!(st.v18_price_configure(&json!({"autopilot":200}),0).is_err());
 st.v18_cost_configure(1000,300,0).unwrap();
 assert!(st.provider_reserve_model("autopilot",Some("gemini-fixture"),1).unwrap().is_some());
 assert_eq!(st.v18_cost_status().unwrap()["ordinary_charged"],50);
 assert!(st.provider_reserve_model("autopilot",Some("gemini-other"),1).unwrap().is_some());
 assert_eq!(st.v18_cost_status().unwrap()["ordinary_charged"],150);
 assert!(st.provider_reserve_model("unpriced",Some("gemini-other"),1).is_err());
 }
}

#[derive(QueryableByName)]struct ListedAttempt{#[diesel(sql_type=Text)]id:String,#[diesel(sql_type=Text)]period:String,#[diesel(sql_type=Text)]class:String,#[diesel(sql_type=BigInt)]reserved:i64,#[diesel(sql_type=BigInt)]charged:i64,#[diesel(sql_type=Text)]state:String,#[diesel(sql_type=Text)]kind:String,#[diesel(sql_type=Text)]model:String,#[diesel(sql_type=BigInt)]created_ms:i64,#[diesel(sql_type=Text)]source:String}
impl Store{
 pub fn v18_cost_attempts(&self,offset:i64)->Result<Value>{
  ensure!((0..=100_000).contains(&offset),"invalid cost page");
  let mut c=self.read()?;let rows=sql_query("SELECT a.id,a.period,a.class,a.reserved,a.charged,a.state,COALESCE(p.kind,'') AS kind,COALESCE(p.model,'') AS model,COALESCE(p.created_ms,0) AS created_ms,COALESCE(p.source,'') AS source FROM v18_cost_attempts a LEFT JOIN v18_cost_provenance p ON a.id=p.id WHERE a.period=? ORDER BY CASE WHEN a.state='unknown' THEN 0 WHEN a.state='reserved' THEN 1 ELSE 2 END,p.created_ms DESC,a.id LIMIT 51 OFFSET ?").bind::<Text,_>(period()).bind::<BigInt,_>(offset).load::<ListedAttempt>(&mut *c)?;
  let more=rows.len()>50;Ok(json!({"period":period(),"offset":offset,"has_more":more,"attempts":rows.into_iter().take(50).map(|r|json!({"id":r.id,"period":r.period,"class":r.class,"reserved":r.reserved,"charged":r.charged,"state":r.state,"kind":r.kind,"model":r.model,"created_ms":r.created_ms,"source":r.source,"manual_reconciliation_allowed":r.state=="unknown"&&!r.kind.is_empty()})).collect::<Vec<_>>(),"actual_billing_verified":false}))
 }
 pub fn v18_cost_owner_reconcile(&self,id:&str,actual:i64,expected:i64,receipt:&str)->Result<Value>{
  ensure!(valid_id(id)&&(0..=MAX_MICROS).contains(&actual)&&(8..=200).contains(&receipt.len())&&receipt.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_./:".contains(&b)),"invalid external receipt reference");
  let digest=crate::store::fingerprint("owner_cost_receipt",&json!({"reference":receipt}));
  let mut c=self.0.lock()?;c.transaction::<_,anyhow::Error,_>(|c|{
   let old=sql_query("SELECT period,class,reserved,charged,state FROM v18_cost_attempts WHERE id=?").bind::<Text,_>(id).get_result::<Attempt>(c)?;
   ensure!(old.state=="unknown"&&old.charged==expected,"cost_revision_conflict");
   let n=sql_query("UPDATE v18_cost_provenance SET source='owner_external_receipt',receipt_digest=? WHERE id=? AND source='unverified_reservation'").bind::<Text,_>(&digest).bind::<Text,_>(id).execute(c)?;
   ensure!(n==1,"cost provenance unavailable");
   // A receipt reference represents one request, not a whole monthly invoice.
   let duplicates=sql_query("SELECT COUNT(*) AS n FROM v18_cost_provenance WHERE receipt_digest=?").bind::<Text,_>(&digest).get_result::<Amount>(c)?.n;
   ensure!(duplicates==1,"receipt already used");
   sql_query("UPDATE v18_cost_attempts SET charged=?,state='settled' WHERE id=? AND state='unknown'").bind::<BigInt,_>(actual).bind::<Text,_>(id).execute(c)?;
   Ok(json!({"id":id,"charged":actual,"source":"owner_external_receipt","actual_billing_verified":false}))
  })
 }
}
#[cfg(test)]mod v18_receipt_tests{use super::*;#[test]fn owner_receipt_is_one_time_and_cannot_settle_inflight(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();st.v18_cost_configure(1000,300,0).unwrap();st.v18_price_configure(&json!({"autopilot":100}),0).unwrap();let id=st.provider_reserve_model("autopilot",Some("gemini-fixture"),1).unwrap().unwrap();assert!(st.v18_cost_owner_reconcile(&id,20,100,"fixture-receipt-1").is_err());reconcile(&st,Some(&id),None).unwrap();assert!(st.v18_cost_owner_reconcile(&id,20,99,"fixture-receipt-1").is_err());st.v18_cost_owner_reconcile(&id,20,100,"fixture-receipt-1").unwrap();assert_eq!(st.v18_cost_status().unwrap()["ordinary_charged"],20);assert!(st.v18_cost_owner_reconcile(&id,20,20,"fixture-receipt-1").is_err());let id2=st.provider_reserve_model("autopilot",Some("gemini-fixture"),1).unwrap().unwrap();reconcile(&st,Some(&id2),None).unwrap();assert!(st.v18_cost_owner_reconcile(&id2,20,100,"fixture-receipt-1").is_err());assert_eq!(st.v18_cost_status().unwrap()["ordinary_charged"],120);}}

#[cfg(test)]mod bounded_voice_budget_tests{use super::*;#[test]fn exact_bounded_voice_tariff_is_required_and_reserved(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();s.v18_cost_configure(1000,200,0).unwrap();s.v18_price_configure(&json!({"live_session_bounded":100,"live_session_bounded:gemini-live-fixture":500,"voice_probe_bounded:gemini-live-fixture":100}),0).unwrap();assert!(s.provider_reserve_model("live_session_bounded",Some("other"),1).is_err());assert!(s.provider_reserve_model("live_session_bounded",Some("gemini-live-fixture"),2).is_err());let id=s.provider_reserve_model("live_session_bounded",Some("gemini-live-fixture"),1).unwrap().unwrap();reconcile(&s,Some(&id),None).unwrap();assert_eq!(s.v18_cost_status().unwrap()["ordinary_charged"],500);assert!(s.provider_reserve_model("live_session_bounded",Some("gemini-live-fixture"),1).is_err());assert!(s.provider_reserve_model("voice_probe_bounded",Some("gemini-live-fixture"),1).is_ok());assert!(s.provider_reserve("live_session_resume",1).is_err());}}
