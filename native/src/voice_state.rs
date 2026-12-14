//! Native voice proposals, budgets and owner resolution. No provider-side action execution.
use crate::{App,store::Store};
use anyhow::{Result,Context,ensure,bail};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection,SqliteConnection};
use diesel::sql_types::{Text,Integer,BigInt};
use serde_json::{Value,json};
use std::sync::Arc;
pub fn handles(n:&str)->bool{matches!(n,"list_pending_actions"|"action_history"|"action_resolve"|"update_voice_settings"|"backup_status")}
pub fn plan_read(n:&str)->bool{matches!(n,"list_pending_actions"|"action_history"|"backup_status")}
fn now()->i64{chrono::Utc::now().timestamp_millis()}
fn arg<'a>(a:&'a Value,k:&str,max:usize)->Result<&'a str>{let v=a[k].as_str().context("missing string")?;ensure!(!v.trim().is_empty()&&v.len()<=max,"invalid argument");Ok(v)}
fn range(a:&Value,k:&str,d:i64,min:i64,max:i64)->Result<i64>{let v=a[k].as_i64().unwrap_or(d);ensure!((min..=max).contains(&v),"invalid range");Ok(v)}
#[derive(QueryableByName)]struct Payload{#[diesel(sql_type=Text)]payload:String}
fn voice(c:&mut SqliteConnection)->Result<Value>{
    let rows=sql_query("SELECT value AS payload FROM settings WHERE key='voice_settings'").load::<Payload>(c)?;
    Ok(if let Some(p)=rows.first(){serde_json::from_str(&p.payload)?}else{json!({"enabled":true,"language":"it","voice":"","instructions":"","max_seconds":180,"max_daily_seconds":1800,"max_monthly_seconds":18000,"ring_seconds":30})})
}
#[derive(QueryableByName)]struct Used{#[diesel(sql_type=BigInt)]seconds:i64}
impl Store{
    pub fn voice_config(&self)->Result<Value>{let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;voice(&mut c)}
    pub fn change_voice(&self,changes:&Value)->Result<Value>{
        let fields=changes.as_object().context("changes required")?;ensure!(!fields.is_empty(),"no changes");
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<Value,anyhow::Error,_>(|c|{
            let mut v=voice(c)?;
            for(k,x)in fields{
                match k.as_str(){
                    "enabled"=>ensure!(x.is_boolean(),"invalid enabled"),
                    "language"=>ensure!(matches!(x.as_str(),Some("it"|"en"|"de"|"fr"|"es")),"invalid language"),
                    "voice"=>ensure!(x.as_str().is_some_and(|s|s.len()<=64&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')),"invalid voice"),
                    "instructions"=>ensure!(x.as_str().is_some_and(|s|s.len()<=1500),"invalid instructions"),
                    "max_seconds"=>{ensure!(x.as_i64().is_some_and(|n|(15..=600).contains(&n)),"invalid max seconds");}
                    "max_daily_seconds"=>{ensure!(x.as_i64().is_some_and(|n|(60..=7200).contains(&n)),"invalid daily limit");}
                    "max_monthly_seconds"=>{ensure!(x.as_i64().is_some_and(|n|(60..=180000).contains(&n)),"invalid monthly limit");}
                    "ring_seconds"=>{ensure!(x.as_i64().is_some_and(|n|(10..=60).contains(&n)),"invalid ring limit");}
                    _=>bail!("unknown voice setting")
                }v[k]=x.clone();
            }
            sql_query("INSERT INTO settings(key,value) VALUES('voice_settings',?) ON CONFLICT(key) DO UPDATE SET value=excluded.value").bind::<Text,_>(v.to_string()).execute(c)?;
            Ok(v)
        })
    }
    pub fn call_budget(&self,requested:u64)->Result<(u64,u64,Value)>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let cfg=voice(&mut c)?;ensure!(cfg["enabled"]==true,"voice disabled");
        // Conservative rolling windows: charge full elapsed call time, including unanswered ringing.
        let used=|c:&mut SqliteConnection,start:i64|->Result<i64>{
            Ok(sql_query("SELECT COALESCE(SUM(MAX(0,(COALESCE(ended_ms,?)-MAX(created_ms,?)+999)/1000)),0) AS seconds FROM calls WHERE ai=1 AND COALESCE(ended_ms,?)>=?").bind::<BigInt,_>(now()).bind::<BigInt,_>(start).bind::<BigInt,_>(now()).bind::<BigInt,_>(start).get_result::<Used>(c)?.seconds)
        };
        let day=used(&mut c,now()-86_400_000)?;let month=used(&mut c,now()-30*86_400_000)?;
        let d=cfg["max_daily_seconds"].as_i64().context("daily limit")?-day;let m=cfg["max_monthly_seconds"].as_i64().context("monthly limit")?-month;
        let seconds=(requested as i64).min(cfg["max_seconds"].as_i64().context("max seconds")?).min(d).min(m);
        ensure!(seconds>=15,"voice usage budget exhausted");
        Ok((seconds as u64,cfg["ring_seconds"].as_u64().unwrap_or(30),cfg))
    }
}
#[derive(QueryableByName)]struct Proposal{#[diesel(sql_type=Text)]call_id:String,#[diesel(sql_type=Text)]action_id:String,#[diesel(sql_type=Text)]payload:String,#[diesel(sql_type=Text)]state:String,#[diesel(sql_type=Text)]external_id:String,#[diesel(sql_type=BigInt)]created_ms:i64}
impl Proposal{fn value(&self)->Result<Value>{Ok(json!({"call_id":self.call_id,"action_id":self.action_id,"proposal":serde_json::from_str::<Value>(&self.payload)?,"state":self.state,"external_id":self.external_id,"created_ms":self.created_ms,"external_action_executed":self.state=="executed"}))}}
#[derive(QueryableByName)]struct Transition{#[diesel(sql_type=Text)]from_state:String,#[diesel(sql_type=Text)]to_state:String,#[diesel(sql_type=Text)]external_id:String,#[diesel(sql_type=BigInt)]created_ms:i64}
const SELECT:&str="SELECT call_id,action_id,payload,state,external_id,created_ms FROM call_proposals";
fn get(c:&mut SqliteConnection,call:&str,id:&str)->Result<Proposal>{Ok(sql_query(format!("{SELECT} WHERE call_id=? AND action_id=?")).bind::<Text,_>(call).bind::<Text,_>(id).get_result::<Proposal>(c)?)}
fn transition(c:&mut SqliteConnection,call:&str,id:&str,from:&str,to:&str,external:&str)->Result<()>{
    sql_query("INSERT INTO action_transitions(call_id,action_id,from_state,to_state,external_id,created_ms) VALUES(?,?,?,?,?,?)").bind::<Text,_>(call).bind::<Text,_>(id).bind::<Text,_>(from).bind::<Text,_>(to).bind::<Text,_>(external).bind::<BigInt,_>(now()).execute(c)?;Ok(())
}
impl Store{
    pub fn propose(&self,call:&str,id:&str,a:&Value)->Result<Value>{
        ensure!(!id.is_empty()&&id.len()<=128,"invalid proposal id");
        let k=arg(a,"kind",32)?;ensure!(["calendar","follow_up","message"].contains(&k),"invalid proposal kind");
        let summary=arg(a,"summary",1000)?;
        let evidence=a["evidence"].as_str().unwrap_or("");ensure!(evidence.len()<=1000,"evidence limit");
        let mut details=json!({});
        for (f,max) in [("recipient_hint",240usize),("message",5000),("title",512),("start",64),("end",64)]{if let Some(value)=a[f].as_str().filter(|v|!v.trim().is_empty()&&v.len()<=max){details[f]=json!(value);}}
        let payload=json!({"kind":k,"summary":summary,"evidence":evidence,"details":details,"unverified_voice_evidence":true,"owner_review_required":true}).to_string();
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<Value,anyhow::Error,_>(|c|{
            let rows=sql_query("SELECT call_id AS payload FROM calls WHERE call_id=? AND ended_ms IS NULL AND ai=1").bind::<Text,_>(call).load::<Payload>(c)?;
            ensure!(!rows.is_empty(),"active AI call required");
            let prior=sql_query("SELECT COUNT(*) AS seconds FROM call_proposals WHERE call_id=?").bind::<Text,_>(call).get_result::<Used>(c)?.seconds;
            ensure!(prior<20,"proposal quota");
            let n=sql_query("INSERT OR IGNORE INTO call_proposals(call_id,action_id,payload,state,external_id,created_ms) VALUES(?,?,?,'pending','',?)").bind::<Text,_>(call).bind::<Text,_>(id).bind::<Text,_>(&payload).bind::<BigInt,_>(now()).execute(c)?;
            if n==1{transition(c,call,id,"","pending","")?;sql_query("INSERT INTO activity(kind,record_id,state,created_ms) VALUES('bark_proposal',?,'pending',?)").bind::<Text,_>(json!({"call":call,"id":id}).to_string()).bind::<BigInt,_>(now()).execute(c)?;}
            let r=get(c,call,id)?;ensure!(r.payload==payload,"proposal ID conflict");
            Ok(json!({"action_id":id,"recorded":true,"state":r.state,"external_action_executed":false}))
        })
    }
    pub(crate) fn claim_owner_execution(&self,call:&str,id:&str,plan:&Value)->Result<Value>{
        ensure!(plan.is_object()&&plan.to_string().len()<=12_000,"invalid execution plan");
        let fingerprint=crate::store::fingerprint("owner_proposal_execution",plan);
        let mut c=self.0.lock()?;
        c.transaction::<Value,anyhow::Error,_>(|c|{
            let p=get(c,call,id)?;
            if !matches!(p.state.as_str(),"pending"|"approved"){return Ok(json!({"state":p.state,"new_claim":false,"must_not_execute":true}))}
            sql_query("INSERT INTO action_execution_payloads(call_id,action_id,fingerprint,payload,created_ms) VALUES(?,?,?,?,?)").bind::<Text,_>(call).bind::<Text,_>(id).bind::<Text,_>(&fingerprint).bind::<Text,_>(plan.to_string()).bind::<BigInt,_>(now()).execute(c)?;
            if p.state=="pending"{transition(c,call,id,"pending","approved","")?;}
            let n=sql_query("UPDATE call_proposals SET state='processing' WHERE call_id=? AND action_id=? AND state=?").bind::<Text,_>(call).bind::<Text,_>(id).bind::<Text,_>(&p.state).execute(c)?;
            ensure!(n==1,"state changed");transition(c,call,id,"approved","processing","")?;
            Ok(json!({"state":"processing","new_claim":true,"must_not_execute":false}))
        })
    }
    // Local follow-up and proposal resolution are one transaction. No provider
    // calls, no duplicate work item on replay and no misleading external receipt.
    pub(crate) fn accept_follow_up(&self,call:&str,id:&str,title:&str,due:&Value,remind:&Value)->Result<Value>{
        ensure!(!title.trim().is_empty()&&title.len()<=512,"invalid follow-up title");
        let mut c=self.0.lock()?;
        let result=c.transaction::<Value,anyhow::Error,_>(|c|{
            let p=get(c,call,id)?;
            let proposal:Value=serde_json::from_str(&p.payload)?;
            ensure!(proposal["kind"]=="follow_up","wrong proposal kind");
            if !matches!(p.state.as_str(),"pending"|"approved"){return Ok(json!({"state":p.state,"changed":false,"local_work_created":false,"provider_accepted":false}))}
            let record_id=crate::store::fingerprint("call_follow_up",&json!({"call":call,"action":id}));
            let mut data=json!({"title":title,"owner":"me","state":"open","due_at":due,"remind_at":remind,"source_call_id":call,"source_action_id":id});
            crate::workspace::normalize(c,"work",&mut data)?;
            let plan=json!({"kind":"follow_up","work":data,"work_id":record_id});
            let fp=crate::store::fingerprint("owner_proposal_execution",&plan);
            sql_query("INSERT INTO action_execution_payloads(call_id,action_id,fingerprint,payload,created_ms) VALUES(?,?,?,?,?)").bind::<Text,_>(call).bind::<Text,_>(id).bind::<Text,_>(&fp).bind::<Text,_>(plan.to_string()).bind::<BigInt,_>(now()).execute(c)?;
            if p.state=="pending"{transition(c,call,id,"pending","approved","")?;}
            transition(c,call,id,"approved","processing","")?;
            sql_query("INSERT INTO records(kind,id,chat,payload,updated_ms) VALUES('work',?,'',?,?)").bind::<Text,_>(&record_id).bind::<Text,_>(data.to_string()).bind::<BigInt,_>(now()).execute(c)?;
            sql_query("INSERT INTO activity(kind,record_id,state,created_ms) VALUES('work',?,'saved',?)").bind::<Text,_>(&record_id).bind::<BigInt,_>(now()).execute(c)?;
            let local_id=format!("local_work:{record_id}");
            let n=sql_query("UPDATE call_proposals SET state='executed',external_id=? WHERE call_id=? AND action_id=? AND state=?").bind::<Text,_>(&local_id).bind::<Text,_>(call).bind::<Text,_>(id).bind::<Text,_>(&p.state).execute(c)?;
            ensure!(n==1,"state changed");transition(c,call,id,"processing","executed",&local_id)?;
            Ok(json!({"state":"executed","changed":true,"local_work_created":true,"work_id":record_id,"provider_accepted":false,"external_action_performed":false}))
        })?;
        drop(c);
        if result["changed"]==true{crate::events::publish("work");crate::events::publish("decisions");}
        Ok(result)
    }
    fn pending(&self,limit:i32,offset:i32)->Result<Value>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query(format!("{SELECT} WHERE state IN ('pending','approved','processing','unknown') ORDER BY created_ms,call_id,action_id LIMIT ? OFFSET ?")).bind::<Integer,_>(limit+1).bind::<Integer,_>(offset).load::<Proposal>(&mut *c)?;
        let next=if rows.len()>limit as usize{Some(offset+limit)}else{None};
        Ok(json!({"actions":rows.iter().take(limit as usize).map(Proposal::value).collect::<Result<Vec<_>>>()?,"next_offset":next,"writes_performed":false}))
    }
    fn action_history(&self,call:&str,id:&str,limit:i32)->Result<Value>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query("SELECT from_state,to_state,external_id,created_ms FROM action_transitions WHERE call_id=? AND action_id=? ORDER BY seq DESC LIMIT ?").bind::<Text,_>(call).bind::<Text,_>(id).bind::<Integer,_>(limit).load::<Transition>(&mut *c)?;
        Ok(json!({"call_id":call,"action_id":id,"transitions":rows.iter().map(|r|json!({"from":r.from_state,"to":r.to_state,"external_id":r.external_id,"created_ms":r.created_ms})).collect::<Vec<_>>()}))
    }
    fn resolve_action(&self,call:&str,id:&str,expected:&str,next:&str,external:&str)->Result<Value>{
        ensure!(matches!((expected,next),("pending","approved"|"rejected")|("approved","processing"|"rejected")|("processing","executed"|"unknown")|("unknown","executed"|"rejected")),"invalid action transition");
        ensure!(next!="executed"||(!external.trim().is_empty()&&external.len()<=256),"actual external ID required");
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        c.transaction::<Value,anyhow::Error,_>(|c|{
            let p=get(c,call,id)?;
            if p.state!=expected{return Ok(json!({"state":p.state,"changed":false,"new_claim":false,"must_not_execute":true}));}
            let n=sql_query("UPDATE call_proposals SET state=?,external_id=? WHERE call_id=? AND action_id=? AND state=?").bind::<Text,_>(next).bind::<Text,_>(external).bind::<Text,_>(call).bind::<Text,_>(id).bind::<Text,_>(expected).execute(c)?;
            ensure!(n==1,"state changed");transition(c,call,id,expected,next,external)?;
            Ok(json!({"state":next,"changed":true,"new_claim":next=="processing","must_not_execute":next!="processing","external_action_performed_by_tool":false}))
        })
    }
    pub fn call_proposals(&self,call:&str)->Result<Vec<Value>>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        let rows=sql_query(format!("{SELECT} WHERE call_id=? ORDER BY created_ms LIMIT 20")).bind::<Text,_>(call).load::<Proposal>(&mut *c)?;
        rows.iter().map(Proposal::value).collect()
    }
}
pub async fn invoke(s:Arc<App>,n:&str,a:Value)->Result<Value>{
    match n{
        "update_voice_settings"=>{let v=s.store.change_voice(&a["changes"])?;Ok(json!({"settings":v,"applies_to":"new_calls","calls_started":false}))}
        "list_pending_actions"=>s.store.pending(range(&a,"limit",20,1,100)? as i32,range(&a,"offset",0,0,10000)? as i32),
        "action_history"=>s.store.action_history(arg(&a,"call_id",256)?,arg(&a,"action_id",128)?,range(&a,"limit",50,1,100)? as i32),
        "action_resolve"=>s.store.resolve_action(arg(&a,"call_id",256)?,arg(&a,"action_id",128)?,arg(&a,"expected_state",32)?,arg(&a,"new_state",32)?,a["external_id"].as_str().unwrap_or("")),
        "backup_status"=>super::backup::status(&s.root),
        _=>bail!("unsupported lifecycle tool")
    }
}
#[cfg(test)]mod tests{use super::*;
#[test]fn exclusive_action_claim(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();s.new_call("c","1@s.whatsapp.net","outbound",true).unwrap();s.propose("c","a",&json!({"kind":"calendar","summary":"Proposed time"})).unwrap();assert!(s.resolve_action("c","a","pending","processing","").is_err());s.resolve_action("c","a","pending","approved","").unwrap();assert_eq!(s.resolve_action("c","a","approved","processing","").unwrap()["new_claim"],true);assert_eq!(s.resolve_action("c","a","approved","processing","").unwrap()["new_claim"],false);assert!(s.resolve_action("c","a","processing","executed","").is_err());assert!(s.resolve_action("c","a","processing","executed","evt_123").is_ok());}
#[test]fn disabled_voice(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();s.change_voice(&json!({"enabled":false})).unwrap();assert!(s.call_budget(30).is_err());}
}

#[cfg(test)]mod execution_claim_tests{use super::*;#[test]fn complete_plan_claimed_once(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();st.new_call("call","123@lid","inbound",true).unwrap();st.propose("call","a",&json!({"kind":"message","summary":"fixture","message":"fixture text"})).unwrap();let p=json!({"recipient":"123@lid","message":"fixture text"});let x=st.claim_owner_execution("call","a",&p).unwrap();assert_eq!(x["new_claim"],true);assert_eq!(st.claim_owner_execution("call","a",&p).unwrap()["new_claim"],false);assert_eq!(st.call_proposals("call").unwrap()[0]["state"],"processing");}}

#[cfg(test)]mod follow_up_tests{use super::*;
 #[test]fn local_follow_up_is_atomic_and_idempotent(){
    let st=Store::open(std::path::Path::new(":memory:")).unwrap();
    st.new_call("call","123@lid","inbound",true).unwrap();
    st.propose("call","a",&json!({"kind":"follow_up","summary":"fixture"})).unwrap();
    assert_eq!(st.accept_follow_up("call","a","Richiamare",&Value::Null,&Value::Null).unwrap()["local_work_created"],true);
    assert_eq!(st.accept_follow_up("call","a","Duplicato",&Value::Null,&Value::Null).unwrap()["local_work_created"],false);
    assert_eq!(st.records("work",None,None,100).unwrap().len(),1);
    assert_eq!(st.call_proposals("call").unwrap()[0]["state"],"executed");
 }
}
