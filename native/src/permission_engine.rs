//! V18 capability grants extend the existing exact-chat policy. No AI authorization.
use serde::{Deserialize,Serialize};
use serde_json::{Value,json};
use anyhow::{Result,ensure};
#[derive(Clone,Copy,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="snake_case")]
pub enum GroupMode{#[default]Contextual,Directed,Collaborative,Proactive}
#[derive(Clone,Debug,Default,PartialEq,Eq,Serialize,Deserialize)]
#[serde(default,deny_unknown_fields)]
pub struct Delegations{pub spontaneous:bool,pub follow_up:bool,pub calendar_create:bool,pub calendar_update:bool,pub document_share:bool,pub group_mode:GroupMode}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Capability{Spontaneous,FollowUp,CalendarCreate,CalendarUpdate,DocumentShare,NewCommitment,PrivateDisclosure,Location}
pub fn parse(v:&Value)->Result<Delegations>{if v.is_null(){Ok(Delegations::default())}else{Ok(serde_json::from_value(v.clone())?)}}
pub fn normalize(v:&Value,group:bool)->Result<Value>{ensure!(v.is_object(),"delegations object required");let g=parse(v)?;ensure!(group||g.group_mode==GroupMode::Contextual,"group mode requires group");Ok(serde_json::to_value(g)?)}
pub fn expands(old:&Value,new:&Value)->Result<bool>{let a=parse(old)?;let b=parse(new)?;Ok((!a.spontaneous&&b.spontaneous)||(!a.follow_up&&b.follow_up)||(!a.calendar_create&&b.calendar_create)||(!a.calendar_update&&b.calendar_update)||(!a.document_share&&b.document_share)||a.group_mode!=b.group_mode)}
pub fn allowed(policy:&Value,action:Capability,at_ms:i64,group:bool,group_verified:bool)->bool{
 if policy["delegations_confirmed"]!=true||policy["paused"]==true||policy["legacy_review_required"]==true||group&&!group_verified{return false}
 if !policy["expires_at"].is_null()&&!policy["expires_at"].as_str().is_some_and(|s|chrono::DateTime::parse_from_rfc3339(s).is_ok_and(|t|t.timestamp_millis()>at_ms)){return false}
 if !crate::policy_window::allows(&policy["active_window"],at_ms){return false}
 let Ok(g)=parse(&policy["delegations"])else{return false};
 match action{Capability::Spontaneous=>g.spontaneous&&(!group||g.group_mode==GroupMode::Proactive),Capability::FollowUp=>g.follow_up,Capability::CalendarCreate=>g.calendar_create,Capability::CalendarUpdate=>g.calendar_update,Capability::DocumentShare=>g.document_share,Capability::NewCommitment|Capability::PrivateDisclosure|Capability::Location=>false}
}
pub fn summary(p:&Value)->Value{json!({"delegations":parse(&p["delegations"]).unwrap_or_default(),"delegations_confirmed":p["delegations_confirmed"]==true,"new_commitment":"approval_required","private_disclosure":"separate_approval_required","location":"separate_approval_required","execution_enabled":false})}
#[cfg(test)]mod tests{use super::*;
 #[test]fn defaults_deny(){let p=json!({"confirmed_by_user":true});for a in [Capability::Spontaneous,Capability::FollowUp,Capability::CalendarCreate,Capability::CalendarUpdate,Capability::DocumentShare,Capability::NewCommitment,Capability::PrivateDisclosure,Capability::Location]{assert!(!allowed(&p,a,0,false,false));}}
 #[test]fn exact_capability(){let p=json!({"delegations_confirmed":true,"delegations":{"calendar_create":true,"spontaneous":true}});assert!(allowed(&p,Capability::CalendarCreate,0,false,false));assert!(!allowed(&p,Capability::CalendarUpdate,0,false,false));assert!(!allowed(&p,Capability::CalendarCreate,0,true,false));assert!(!allowed(&p,Capability::Spontaneous,0,true,true));}
 #[test]fn pause_expiry(){let mut p=json!({"delegations_confirmed":true,"delegations":{"follow_up":true}});assert!(allowed(&p,Capability::FollowUp,0,false,false));p["paused"]=json!(true);assert!(!allowed(&p,Capability::FollowUp,0,false,false));p["paused"]=json!(false);p["expires_at"]=json!("invalid");assert!(!allowed(&p,Capability::FollowUp,0,false,false));}
 #[test]fn expansion_unknown(){assert!(expands(&Value::Null,&json!({"follow_up":true})).unwrap());assert!(!expands(&json!({"follow_up":true}),&json!({"follow_up":false})).unwrap());assert!(normalize(&json!({"private_disclosure":true}),false).is_err());assert!(normalize(&json!({"group_mode":"proactive"}),false).is_err());}
}

pub fn preview(st:&crate::store::Store,chat:&str,proposed:&Value,revision:&str,now:i64)->Result<Value>{
 use diesel::{RunQueryDsl,sql_query,QueryableByName,sql_types::{Text,BigInt}};
 #[derive(QueryableByName)]struct Membership{#[diesel(sql_type=BigInt)]n:i64}
 let group=chat.ends_with("@g.us");let mut c=st.read()?;
 let baseline=crate::assistant::policy(&mut *c,chat)?;
 ensure!(crate::assistant::hash(&baseline)==revision,"policy revision changed");
 let mut next=baseline.clone();next["delegations"]=normalize(proposed,group)?;next["delegations_confirmed"]=json!(true);
 let group_verified=if group{sql_query("SELECT COUNT(*) AS n FROM group_directory g JOIN group_directory_state s ON s.id=1 WHERE g.jid=? AND s.last_success_ms>=? AND s.last_success_ms<=?").bind::<Text,_>(chat).bind::<BigInt,_>(now-900_000).bind::<BigInt,_>(now).get_result::<Membership>(&mut *c)?.n==1}else{true};
 let held=crate::live_queue::owner_hold_until(&mut *c,chat,now)?>now;drop(c);let paused=st.pause()?;
 let gates=!held&&!paused;
 let actions=[("spontaneous",Capability::Spontaneous),("follow_up",Capability::FollowUp),("calendar_create",Capability::CalendarCreate),("calendar_update",Capability::CalendarUpdate),("document_share",Capability::DocumentShare),("new_commitment",Capability::NewCommitment),("private_disclosure",Capability::PrivateDisclosure),("location",Capability::Location)];
 Ok(json!({"simulation":true,"external_actions_executed":false,"historical_replay":false,"execution_enabled":false,"revision":revision,"at_ms":now,"global_pause":paused,"owner_hold":held,"group_membership_fresh":group_verified,"actions":actions.iter().map(|(name,cap)|json!({"capability":name,"current":gates&&allowed(&baseline,*cap,now,group,group_verified),"proposed":gates&&allowed(&next,*cap,now,group,group_verified)})).collect::<Vec<_>>()}))
}
#[cfg(test)]mod preview_tests{use super::*;#[test]fn preview_is_read_only(){let st=crate::store::Store::open(std::path::Path::new(":memory:")).unwrap();let jid="123@lid";let original=st.policy(jid).unwrap();let rev=crate::assistant::hash(&original);let p=preview(&st,jid,&json!({"follow_up":true}),&rev,chrono::Utc::now().timestamp_millis()).unwrap();assert_eq!(p["external_actions_executed"],false);assert_eq!(p["actions"][1]["proposed"],true);assert_eq!(st.policy(jid).unwrap(),original);assert!(preview(&st,jid,&json!({}),"bad",0).is_err());st.set_pause(true).unwrap();let p=preview(&st,jid,&json!({"follow_up":true}),&rev,chrono::Utc::now().timestamp_millis()).unwrap();assert_eq!(p["actions"][1]["proposed"],false);}}
