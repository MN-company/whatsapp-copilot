//! Global modes restrict existing grants, never broaden them.
use crate::store::Store;
use anyhow::{Result,ensure,Context};
use serde_json::{Value,json};
fn now()->i64{chrono::Utc::now().timestamp()}
fn effective(v:&Value,t:i64)->Value{
    let mode=v["mode"].as_str().unwrap_or("normal");
    if mode=="normal"||v["until"].as_i64().is_none_or(|u|u<=t){return json!({"mode":"normal","until":null,"messages":true,"calls":true})}
    let (messages,calls)=match mode{"studio"|"meeting"=>(false,true),"night"|"manual"=>(false,false),"vacation"=>(true,true),_=>(false,false)};
    json!({"mode":mode,"until":v["until"],"messages":messages,"calls":calls})
}
fn configurable(mode:&str)->bool{matches!(mode,"studio"|"meeting"|"night"|"vacation")}
pub fn profile(st:&Store,mode:&str)->Result<Value>{
    ensure!(configurable(mode),"mode profile unavailable");
    let stored=st.dash_setting(&format!("mode_profile:{mode}"))?;
    if stored.is_object(){return Ok(stored)}
    let base=effective(&json!({"mode":mode,"until":i64::MAX}),now());
    Ok(json!({"mode":mode,"messages":if base["messages"]==true{"authorized"}else{"none"},"calls":if base["calls"]==true{"authorized"}else{"none"},"message_jids":[],"call_jids":[]}))
}
pub fn save_profile(st:&Store,a:&Value)->Result<Value>{
    ensure!(a["confirmed_by_user"]==true,"explicit owner confirmation required");
    let mode=a["mode"].as_str().filter(|m|configurable(m)).context("mode required")?;
    let mut result=json!({"mode":mode});
    for (field,ids) in [("messages","message_jids"),("calls","call_jids")]{
        let rule=a[field].as_str().filter(|v|matches!(*v,"authorized"|"none"|"selected")).context("invalid mode rule")?;
        let jids=a[ids].as_array().context("contact list required")?;
        ensure!(jids.len()<=50&&jids.iter().all(|j|j.as_str().is_some_and(crate::autopilot::private_chat)),"invalid exact-chat exception");
        ensure!(rule!="selected"||!jids.is_empty(),"select at least one exact chat");
        result[field]=json!(rule);result[ids]=if rule=="selected"{json!(jids)}else{json!([])};
    }
    st.dash_save(&format!("mode_profile:{mode}"),&result)?;Ok(result)
}
pub fn status(st:&Store)->Result<Value>{
    let mut v=effective(&st.dash_setting("global_mode")?,now());let mode=v["mode"].as_str().unwrap_or("normal");
    if configurable(mode){let p=profile(st,mode)?;v["messages"]=json!(p["messages"]=="authorized");v["calls"]=json!(p["calls"]=="authorized");v["profile"]=p;}
    Ok(v)
}
pub fn permits_chat(st:&Store,kind:&str,chat:&str)->bool{
    status(st).is_ok_and(|v|v[kind]==true||(v["profile"][kind]=="selected"&&v["profile"][if kind=="messages"{"message_jids"}else{"call_jids"}].as_array().is_some_and(|ids|ids.iter().any(|id|id.as_str()==Some(chat)))))
}
pub fn save(st:&Store,a:&Value)->Result<Value>{
    let mode=a["mode"].as_str().context("mode required")?;
    ensure!(matches!(mode,"normal"|"studio"|"meeting"|"night"|"manual"|"vacation"),"invalid mode");
    let v=if mode=="normal"{json!({"mode":mode,"until":null})}else{
        let min=a["minutes"].as_i64().filter(|n|(5..=10080).contains(n)).context("duration must be 5–10080 minutes")?;
        json!({"mode":mode,"until":now()+60*min})
    };
    st.dash_save("global_mode",&v)?;status(st)
}
pub fn permits(st:&Store,kind:&str)->bool{status(st).is_ok_and(|v|v[kind]==true)}
#[cfg(test)]mod tests{use super::*;#[test]fn modes_only_restrict(){for mode in ["studio","meeting","night","manual","vacation"]{let v=effective(&json!({"mode":mode,"until":100}),10);assert_eq!(v["messages"],mode=="vacation");assert_eq!(v["calls"],matches!(mode,"studio"|"meeting"|"vacation"));assert_eq!(effective(&json!({"mode":mode,"until":100}),100)["mode"],"normal");}assert_eq!(effective(&Value::Null,0)["messages"],true);}}

#[cfg(test)]mod custom_tests{use super::*;#[test]fn selected_mode_restricts_exact_chat(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();save_profile(&st,&json!({"mode":"studio","messages":"selected","calls":"none","message_jids":["111@lid"],"call_jids":[],"confirmed_by_user":true})).unwrap();save(&st,&json!({"mode":"studio","minutes":30})).unwrap();assert!(permits_chat(&st,"messages","111@lid"));assert!(!permits_chat(&st,"messages","222@lid"));assert!(!permits_chat(&st,"calls","111@lid"));}}
