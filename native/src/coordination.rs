//! Read-only, owner-visible coordination candidates. Never grant cross-chat access.
use anyhow::{Result,Context,ensure};
use serde_json::{json,Value};
pub fn snapshot(st:&crate::store::Store,project:&Value,now:i64)->Result<Value>{
 let id=project["record_id"].as_str().context("project id required")?;let mut seen=std::collections::HashSet::new();let mut linked=Vec::new();let mut unlinked=0usize;let mut chats=0;let mut candidates=Vec::new();
 for j in project["data"]["chat_jids"].as_array().into_iter().flatten().filter_map(Value::as_str).take(20){
  if !seen.insert(j){continue}chats+=1;
  for w in st.records("work",None,Some(j),50)?{
   if !matches!(w["data"]["state"].as_str(),Some("open"|"waiting"|"snoozed")){continue}
   if w["data"]["project_id"].as_str()!=Some(id){unlinked+=1;if w["data"]["project_id"].is_null(){candidates.push(w.clone());}continue}
   let due=w["data"]["due_at"].as_str().and_then(|s|chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d|d.timestamp_millis());
   linked.push(json!({"record_id":w["record_id"],"updated_ms":w["updated_ms"],"data":w["data"],"title":w["data"]["title"],"owner":w["data"]["owner"],"chat_jid":j,"state":w["data"]["state"],"due_at":w["data"]["due_at"],"overdue":due.is_some_and(|t|t<=now),"follow_up_candidate":w["data"]["state"]=="waiting"&&due.is_some_and(|t|t<=now),"dispatch_authorized":false}));
  }
 }
 for w in st.records("work",None,Some(""),100)?{
  if !matches!(w["data"]["state"].as_str(),Some("open"|"waiting"|"snoozed")){continue}
  if w["data"]["project_id"].as_str()!=Some(id){if w["data"]["project_id"].is_null(){candidates.push(w);}continue}
  let due=w["data"]["due_at"].as_str().and_then(|s|chrono::DateTime::parse_from_rfc3339(s).ok()).map(|d|d.timestamp_millis());
  linked.push(json!({"record_id":w["record_id"],"updated_ms":w["updated_ms"],"data":w["data"],"title":w["data"]["title"],"owner":w["data"]["owner"],"chat_jid":"","state":w["data"]["state"],"due_at":w["data"]["due_at"],"overdue":due.is_some_and(|t|t<=now),"follow_up_candidate":false,"dispatch_authorized":false}));
 }
 candidates.truncate(100);
 Ok(json!({"scope":"owner_only_explicit_project_links","linked_work":linked,"link_candidates":candidates,"unlinked_open_work_count":unlinked,"chats_checked":chats,"cross_chat_disclosure":false,"external_actions_executed":false,"history_complete":false,"planning_enabled":true,"planning_scope":"local_owner_review"}))
}
#[cfg(test)]mod tests{use super::*;#[test]fn unrelated_work_is_not_linked(){let st=crate::store::Store::open(std::path::Path::new(":memory:")).unwrap();let p=st.save_record("project",None,json!({"name":"p","chat_jids":["123@lid","123@lid"]})).unwrap();let id=p["record_id"].as_str().unwrap();st.save_record("work",None,json!({"title":"linked","owner":"me","state":"waiting","chat_jid":"123@lid","project_id":id})).unwrap();st.save_record("work",None,json!({"title":"unlinked","owner":"me","state":"open","chat_jid":"123@lid"})).unwrap();let v=snapshot(&st,&p,0).unwrap();assert_eq!(v["linked_work"].as_array().unwrap().len(),1);assert_eq!(v["unlinked_open_work_count"],1);assert_eq!(v["chats_checked"],1);assert_eq!(v["external_actions_executed"],false);}}

pub fn list(st:&crate::store::Store)->Result<Value>{Ok(json!({"projects":st.records("project",None,None,100)?,"owner_only":true,"history_complete":false}))}
pub fn detail(st:&crate::store::Store,id:&str)->Result<Value>{
 ensure!(!id.is_empty()&&id.len()<=128,"invalid project id");
 let project=st.record("project",id)?;
 let coordination=snapshot(st,&project,chrono::Utc::now().timestamp_millis())?;
 Ok(json!({"project":project,"coordination":coordination}))
}
pub fn save(st:&crate::store::Store,a:&Value)->Result<Value>{
 ensure!(a["confirmed"]==true,"explicit owner project confirmation required");
 let id=a["record_id"].as_str().filter(|x|!x.is_empty()&&x.len()<=128);
 ensure!(a["record_id"].is_null()||id.is_some(),"invalid project id");
 let name=a["name"].as_str().map(str::trim).filter(|x|!x.is_empty()&&x.len()<=512).context("project name required")?;
 let chats=a["chat_jids"].as_array().context("project chat list required")?;
 ensure!(chats.len()<=20&&chats.iter().all(|v|v.as_str().is_some_and(|j|crate::autopilot::private_chat(j)||crate::autopilot::group_chat(j))),"invalid project chat list");
 let mut seen=std::collections::HashSet::new();let chats=chats.iter().filter(|v|seen.insert(v.as_str().unwrap_or("").to_owned())).cloned().collect::<Vec<_>>();
 let expected=if id.is_some(){Some((a["expected_updated_ms"].as_i64().context("project revision required")?,a.get("expected_data").context("project snapshot required")?))}else{None};
 let r=st.save_record_checked("project",id,json!({"name":name,"chat_jids":chats}),expected)?;
 crate::events::publish("work");Ok(r)
}
pub fn link_work(st:&crate::store::Store,a:&Value)->Result<Value>{
 ensure!(a["confirmed"]==true,"explicit owner project link required");
 let id=a["work_id"].as_str().filter(|x|!x.is_empty()&&x.len()<=128).context("work id required")?;
 let project=a.get("project_id").context("project id or null required")?;
 ensure!(project.is_null()||project.as_str().is_some_and(|v|!v.is_empty()&&v.len()<=128),"invalid project id");
 let expected=(a["expected_updated_ms"].as_i64().context("work revision required")?,a.get("expected_data").context("work snapshot required")?);
 let r=st.save_record_checked("work",Some(id),json!({"project_id":project}),Some(expected))?;
 crate::events::publish("work");Ok(r)
}
#[cfg(test)]mod project_tests{use super::*;#[test]fn local_project_link_is_exact_and_revision_bound(){
 let st=crate::store::Store::open(std::path::Path::new(":memory:")).unwrap();
 let p=save(&st,&json!({"confirmed":true,"name":"Fixture","chat_jids":["123@lid"]})).unwrap();
 let w=st.save_record("work",None,json!({"title":"local","owner":"me","state":"open"})).unwrap();
 let id=p["record_id"].as_str().unwrap();
 let a=json!({"confirmed":true,"work_id":w["record_id"],"project_id":id,"expected_updated_ms":w["updated_ms"],"expected_data":w["data"]});
 assert!(link_work(&st,&a).is_ok());assert!(link_work(&st,&a).is_err());
 assert_eq!(detail(&st,id).unwrap()["coordination"]["linked_work"].as_array().unwrap().len(),1);
 assert!(st.save_record("work",None,json!({"title":"wrong chat","owner":"me","state":"open","chat_jid":"456@lid","project_id":id})).is_err());
}}
