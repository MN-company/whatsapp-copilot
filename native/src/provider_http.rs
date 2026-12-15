//! Shared Gemini HTTPS transport: reuse connections, not credentials or payloads.
use anyhow::Result;
use reqwest::Client;
use std::{sync::OnceLock,time::Duration};
static HTTP:OnceLock<Client>=OnceLock::new();
// A temporary construction error must not poison the transport forever.
fn cached<T:Clone>(slot:&OnceLock<T>,build:impl FnOnce()->Result<T>)->Result<T>{
    if let Some(value)=slot.get(){return Ok(value.clone())}
    let value=build()?;
    Ok(slot.get_or_init(||value).clone())
}
pub fn client()->Result<Client>{
    cached(&HTTP,||Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(25)).pool_max_idle_per_host(4).pool_idle_timeout(Duration::from_secs(90)).build().map_err(|_|anyhow::anyhow!("provider client unavailable")))
}
#[cfg(test)]mod cache_tests{
    use super::*;
    #[test]fn transient_initialization_failure_can_recover(){
        let slot=OnceLock::<u32>::new();
        assert!(cached(&slot,||Err(anyhow::anyhow!("temporary"))).is_err());
        assert!(slot.get().is_none());
        assert_eq!(cached(&slot,||Ok(7)).unwrap(),7);
        assert_eq!(cached(&slot,||panic!("must reuse successful client")).unwrap(),7);
    }
}

use serde_json::{Value,json};
pub fn generation_config(model:&str,structured:bool)->Value{
    // Thinking tokens count against the output cap. Keep sufficient room
    // for the actual reply; constrain thought separately on supported models.
    let mut cfg=json!({"maxOutputTokens":4096});
    if model.starts_with("gemini-2.5-flash")||model.starts_with("gemini-2.5-pro"){cfg["thinkingConfig"]=json!({"thinkingBudget":512});if model.starts_with("gemini-2.5-pro"){cfg["thinkingConfig"]["thinkingBudget"]=json!(1024);}}
    if model.starts_with("gemini-3")&&!model.contains("image")&&!model.contains("tts"){cfg["thinkingConfig"]=json!({"thinkingLevel":if model=="gemini-3.5-flash-lite"{"MINIMAL"}else{"LOW"}});}
    if structured{cfg["responseMimeType"]=json!("application/json");cfg["responseSchema"]=json!({"type":"OBJECT","properties":{"decision":{"type":"STRING","enum":["reply","skip","react","sticker","needs_owner"]},"reply":{"type":"STRING"},"reason":{"type":"STRING","enum":["in_scope","clarification","outside_scope","no_response_needed","sensitive_or_action","uncertain","media_unavailable"]}},"required":["decision","reply","reason"]});}
    cfg
}
pub fn http_reason(code:u16)->&'static str{match code{401|403=>"provider_auth",429=>"provider_rate_limit",400|404|422=>"provider_configuration",500..=599=>"provider_unavailable",_=>"provider_http_error"}}
pub fn candidate_text(v:&Value)->Result<String>{
    use anyhow::{ensure,bail};
    if v["promptFeedback"]["blockReason"].is_string(){bail!("provider_safety_block")}
    let c=&v["candidates"][0];
    match c["finishReason"].as_str(){
        Some("MAX_TOKENS")=>bail!("provider_output_limit"),
        Some("STOP")|None=>{},
        Some("SAFETY"|"BLOCKLIST"|"PROHIBITED_CONTENT"|"SPII"|"RECITATION")=>bail!("provider_safety_block"),
        _=>bail!("provider_incomplete"),
    }
    let text=c["content"]["parts"].as_array().into_iter().flatten().filter(|p|p["thought"]!=true).filter_map(|p|p["text"].as_str()).collect::<Vec<_>>().join("");
    ensure!(!text.trim().is_empty(),"provider_empty_output");Ok(text)
}
// Bound all buffered provider JSON responses, including chunked responses.
// The limit is for decoded HTTP bytes, not generated tokens or billing.
pub const JSON_RESPONSE_LIMIT:usize=256_000;
pub async fn bounded_json(mut r:reqwest::Response)->Result<Value>{
    use anyhow::ensure;
    ensure!(r.status().is_success(),http_reason(r.status().as_u16()));
    ensure!(r.content_length().is_none_or(|n|n<=JSON_RESPONSE_LIMIT as u64),"provider_response_too_large");
    let mut body=Vec::new();
    while let Some(chunk)=r.chunk().await.map_err(|e|anyhow::anyhow!(request_reason(&e)))?{
        append_bounded(&mut body,&chunk)?;
    }
    serde_json::from_slice(&body).map_err(|_|anyhow::anyhow!("provider_invalid_json"))
}
pub async fn budgeted_json(st:&crate::store::Store,model:&str,kind:&str,request:reqwest::RequestBuilder)->Result<Value>{
    use anyhow::Context;
    let permit=super::provider_circuit::Permit::acquire(model)?;
    let attempt=st.provider_reserve_model(kind,Some(model),1).context("provider_budget")?;
    let started=std::time::Instant::now();
    let result=async{
        let r=request.send().await.map_err(|e|anyhow::anyhow!(request_reason(&e)))?;
        bounded_json(r).await
    }.await;
    crate::provider_budget::record(st,model,kind,result.as_ref().ok(),started.elapsed().as_millis() as u64);
    permit.finish(match &result{Ok(_)=>super::provider_circuit::Outcome::Success,Err(e)=>super::provider_circuit::classify(&e.to_string())});
    // Gemini does not return invoice amounts. Keep the reservation until verified reconciliation.
    crate::cost_ledger::reconcile(st,attempt.as_deref(),None)?;
    result
}
fn append_bounded(body:&mut Vec<u8>,chunk:&[u8])->Result<()>{
    anyhow::ensure!(body.len().saturating_add(chunk.len())<=JSON_RESPONSE_LIMIT,"provider_response_too_large");
    body.extend_from_slice(chunk);Ok(())
}
#[cfg(test)]mod bounded_tests{
    use super::*;
    #[test]fn rejects_oversized_chunks_without_extending_buffer(){
        let mut b=vec![0;JSON_RESPONSE_LIMIT-1];
        append_bounded(&mut b,b"x").unwrap();
        assert_eq!(b.len(),JSON_RESPONSE_LIMIT);
        assert!(append_bounded(&mut b,b"x").is_err());
        assert_eq!(b.len(),JSON_RESPONSE_LIMIT);
    }
}
pub fn retryable(reason:&str)->bool{matches!(reason,"provider_timeout"|"provider_transport"|"provider_rate_limit"|"provider_unavailable"|"provider_output_limit"|"provider_empty_output"|"provider_invalid_json"|"provider_invalid_decision"|"provider_incomplete")}
#[cfg(test)]mod response_tests{use super::*;
 #[test]fn thought_parts_and_truncation_are_not_replies(){
    assert_eq!(candidate_text(&json!({"candidates":[{"finishReason":"STOP","content":{"parts":[{"thought":true,"text":"hidden"},{"text":"Ciao"}]}}]})).unwrap(),"Ciao");
    assert_eq!(candidate_text(&json!({"candidates":[{"finishReason":"MAX_TOKENS","content":{"parts":[{"text":"partial"}]}}]})).unwrap_err().to_string(),"provider_output_limit");
    assert_eq!(candidate_text(&json!({"promptFeedback":{"blockReason":"SAFETY"}})).unwrap_err().to_string(),"provider_safety_block");
    assert!(!retryable("provider_auth"));assert!(retryable("provider_output_limit"));
    assert_eq!(generation_config("gemini-2.5-flash",true)["responseSchema"]["type"],"OBJECT");
 }
}

// Expose model identifiers only, never provider credentials or arbitrary env values.
fn safe_model_name(raw:&str)->Option<&str>{let v=raw.strip_prefix("models/").unwrap_or(raw);if v.starts_with("gemini-")&&v.len()<=100&&v.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'.'||b==b'_'){Some(v)}else{None}}
fn model_name(key:&str,fallback:Option<&str>)->Option<String>{match std::env::var(key){Ok(v)=>safe_model_name(&v).map(str::to_owned),Err(_)=>fallback.and_then(safe_model_name).map(str::to_owned)}}
fn migrate_model(name:&str)->&str{match name{"gemini-2.5-flash"=>"gemini-3.5-flash-lite","gemini-2.5-pro"=>"gemini-3.8-flash",other=>other}}
fn configured_model(key:&str,default:&str)->Result<String>{let raw=std::env::var(key).unwrap_or_else(|_|default.into());let name=safe_model_name(&raw).ok_or_else(||anyhow::anyhow!("provider_configuration"))?;Ok(migrate_model(name).to_owned())}
const ROLES:[&str;7]=["text","fallback","media","learning","reasoning","search","live"];
const TEXT_MODELS:[&str;5]=["gemini-3.5-flash-lite","gemini-3.5-flash","gemini-3.6-flash","gemini-3.8-flash","gemini-3.1-pro-preview"];
fn defaults()->Result<Value>{
    let primary=configured_model("GEMINI_MODEL","gemini-3.5-flash-lite")?;
    let fallback=configured_model("GEMINI_FALLBACK_MODEL",if primary=="gemini-3.5-flash-lite"{"gemini-3.5-flash"}else{"gemini-3.5-flash-lite"})?;
    Ok(json!({"text":primary,"fallback":fallback,"media":primary,"learning":primary,"reasoning":configured_model("GEMINI_VOICE_REASONING_MODEL","gemini-3.8-flash")?,"search":configured_model("GEMINI_VOICE_SEARCH_MODEL","gemini-3.5-flash-lite")?,"live":configured_model("GEMINI_LIVE_MODEL","gemini-3.8-live")?}))
}
fn compatible(role:&str,model:&str)->bool{
    safe_model_name(model)==Some(model)&&if role=="live"{model.starts_with("gemini-")&&model.contains("live")&&!model.contains("tts")}else{TEXT_MODELS.contains(&model)}
}
fn merge_settings(mut current:Value,changes:&Value)->Result<Value>{
    use anyhow::ensure;
    let fields=changes.as_object().ok_or_else(||anyhow::anyhow!("model_selection_invalid"))?;
    ensure!(!fields.is_empty()&&fields.len()<=ROLES.len(),"model_selection_invalid");
    for(role,model)in fields{
        let name=model.as_str().ok_or_else(||anyhow::anyhow!("model_selection_invalid"))?;
        ensure!(ROLES.contains(&role.as_str())&&compatible(role,name),"model_selection_invalid");
        current[role]=json!(name);
    }
    ensure!(current["text"]!=current["fallback"],"model_fallback_same");Ok(current)
}
fn selected(st:&crate::store::Store)->Result<Value>{
    let saved=st.dash_setting("gemini_model_selection")?;
    let mut v=defaults()?;
    if let Some(obj)=saved.as_object(){for role in ROLES{if let Some(name)=obj.get(role).and_then(Value::as_str).filter(|m|compatible(role,m)){v[role]=json!(name);}}}
    Ok(v)
}
pub fn selected_model(st:&crate::store::Store,role:&str)->Result<String>{selected(st)?[role].as_str().map(str::to_owned).ok_or_else(||anyhow::anyhow!("provider_configuration"))}
pub fn text_model(st:&crate::store::Store)->Result<String>{selected_model(st,"text")}
pub fn expert_model(st:&crate::store::Store,search:bool)->Result<String>{selected_model(st,if search{"search"}else{"reasoning"})}
pub fn text_attempt_models(st:&crate::store::Store)->Result<Vec<String>>{let v=selected(st)?;let mut result=vec![v["text"].as_str().ok_or_else(||anyhow::anyhow!("provider_configuration"))?.to_owned()];let fallback=v["fallback"].as_str().ok_or_else(||anyhow::anyhow!("provider_configuration"))?;if !result.iter().any(|m|m==fallback){result.push(fallback.to_owned())}Ok(result)}
// Preserve the reviewed list, but never let a cost-table tie, latency, or
// subjective complexity label promote a stronger Gemini model over Lite.
fn economy_order(mut names:Vec<String>)->Vec<String>{
    names.sort_by_key(|m|if m.starts_with("openrouter:"){0}else{match m.as_str(){"gemini-3.5-flash-lite"=>1,"gemini-3.5-flash"=>2,"gemini-3.6-flash"=>3,_=>4}});
    names
}
pub fn routed_text_models(st:&crate::store::Store,kind:&str,alternate:Option<&str>)->Result<Vec<String>>{
    use crate::cost_router::{Model,Provider,Task};
    let names=text_attempt_models(st)?;
    let Some((budget,costs))=st.v18_route_snapshot(kind,&names)?else{let mut all=names;if let Some(id)=alternate{all.push(id.to_owned());}return Ok(economy_order(all))};
    let tests=st.dash_setting("gemini_model_tests")?;
    let circuit=crate::provider_circuit::status();
    let now=chrono::Utc::now().timestamp();
    let candidates=names.iter().zip(costs).map(|(name,cost)|{
        let record=["text","fallback"].iter().filter_map(|role|tests.get(*role)).find(|v|v["model"]==name.as_str()&&v["ok"]==true&&v["credential_revision"].as_i64()==Some(crate::credentials::revision("GEMINI_API_KEY"))&&v["at"].as_i64().is_some_and(|t|t<=now&&now-t<=30*86400));
        let available=!circuit["models"].as_array().into_iter().flatten().any(|v|v["model"]==name.as_str()&&matches!(v["state"].as_str(),Some("open"|"half_open")));
        Model{provider:Provider::Gemini,id:name.as_str(),tasks:&[Task::Text],qualified:record.is_some(),available,privacy_approved:true,max_cost_micros:cost,latency_ms:record.and_then(|v|v["latency_ms"].as_u64()).unwrap_or(u64::MAX)}
    }).collect::<Vec<_>>();
    let mut remaining=candidates;let mut ordered=Vec::new();
    // Alternate was already exact-chat, credential, policy and synthetic-qualified by its adapter.
    if let Some(id)=alternate{remaining.push(Model{provider:Provider::OpenRouter,id,tasks:&[Task::Text],qualified:true,available:true,privacy_approved:true,max_cost_micros:Some(0),latency_ms:u64::MAX});}
    while let Some(m)=crate::cost_router::route(Task::Text,&remaining,budget,false){let id=m.id.to_owned();ordered.push(id.clone());remaining.retain(|v|v.id!=id.as_str());}
    Ok(economy_order(ordered))
}
pub fn model_status(st:&crate::store::Store)->Value{let v=selected(st).unwrap_or(Value::Null);json!({"configured_text":model_name("GEMINI_MODEL",None),"text":v["text"],"text_attempt_models":text_attempt_models(st).ok(),"media":v["media"],"learning":v["learning"],"voice_reasoning":v["reasoning"],"voice_search":v["search"],"live":v["live"],"embedding":"gemini-embedding-2","text_request_timeout_ms":12000,"generation_routing":"economy_first","complexity_promotes_model":false,"same_model_repair":true,"memory_interactive_fallback":false,"configuration_only":true,"decisions":crate::gemini_decisions::status()})}
pub fn model_settings(st:&crate::store::Store)->Result<Value>{
    let config=selected(st)?;let catalog=st.dash_setting("gemini_model_catalog")?;
    let mut options=json!({});
    for role in ROLES{
        let mut list=if role=="live"{vec!["gemini-3.8-live".to_owned()]}else{TEXT_MODELS.iter().map(|s|s.to_string()).collect::<Vec<_>>()};
        if let Some(a)=catalog["models"].as_array(){list.retain(|m|a.iter().any(|v|v["name"]==*m&&if role=="live"{v["live"]==true}else{v["text"]==true}));if role=="live"{for v in a.iter().filter(|v|v["live"]==true){if let Some(m)=v["name"].as_str().filter(|m|compatible(role,m)){if !list.iter().any(|s|s==m){list.push(m.to_owned())}}}}}
        if let Some(m)=config[role].as_str(){if !list.iter().any(|v|v==m){list.push(m.to_owned())}}
        options[role]=json!(list);
    }
    Ok(json!({"selection":config,"options":options,"catalog_checked_at":catalog["checked_at"],"last_test":st.dash_setting("gemini_model_tests")?,"embedding":"gemini-embedding-2","applies_to":"next_request","credentials_exposed":false}))
}
pub async fn refresh_model_catalog(st:&crate::store::Store)->Result<Value>{
    use anyhow::{Context,ensure};
    let key=crate::credentials::var("GEMINI_API_KEY").context("provider_auth")?;let client=client()?;
    let mut token=String::new();let mut result=Vec::new();
    for _ in 0..5{
        let attempt=st.provider_reserve_tracked("model_catalog",1)?;
        let mut request=client.get("https://generativelanguage.googleapis.com/v1beta/models").header("x-goog-api-key",&key).query(&[("pageSize","100")]).timeout(Duration::from_secs(8));
        if !token.is_empty(){request=request.query(&[("pageToken",&token)]);}
        let started=std::time::Instant::now();let response=async{bounded_json(request.send().await.map_err(|e|anyhow::anyhow!(request_reason(&e)))?).await}.await;
        crate::provider_budget::record(st,"catalog","model_catalog",response.as_ref().ok(),started.elapsed().as_millis() as u64);crate::cost_ledger::reconcile(st,attempt.as_deref(),None)?;let v=response?;
        for entry in v["models"].as_array().into_iter().flatten(){
            let Some(name)=entry["name"].as_str().and_then(safe_model_name)else{continue};
            let methods=entry["supportedGenerationMethods"].as_array();let text=methods.is_some_and(|a|a.iter().any(|v|v=="generateContent"))&&TEXT_MODELS.contains(&name);
            let live=compatible("live",name)&&methods.is_some_and(|a|a.iter().any(|v|v=="bidiGenerateContent"));
            if text||live{result.push(json!({"name":name,"text":text,"live":live}));}
        }
        token=v["nextPageToken"].as_str().unwrap_or("").to_owned();if token.is_empty(){break}
    }
    ensure!(token.is_empty(),"provider_catalog_incomplete");
    st.dash_save("gemini_model_catalog",&json!({"models":result,"checked_at":chrono::Utc::now().timestamp()}))?;model_settings(st)
}
async fn probe_text(st:&crate::store::Store,role:&str,model:&str,kind:&str)->Result<Value>{
    use anyhow::{Context,ensure};
    let key=crate::credentials::var("GEMINI_API_KEY").context("provider_auth")?;
    let structured=matches!(role,"text"|"fallback");
    let mut cfg=generation_config(model,structured);cfg["maxOutputTokens"]=json!(1024);
    let prompt=if structured{"Return exactly a valid decision object: decision reply, reply OK, reason in_scope."}else{"Reply only OK."};
    let mut body=json!({"contents":[{"parts":[{"text":prompt}]}],"generationConfig":cfg});
    if role=="search"{body["tools"]=json!([{"googleSearch":{}}]);body["contents"][0]["parts"][0]["text"]=json!("Use Google Search to identify the official European Space Agency website. Return a short answer with grounding.");}
    let attempt=st.provider_reserve_model(kind,Some(model),1)?;let started=std::time::Instant::now();
    let response=async{bounded_json(client()?.post(format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent")).header("x-goog-api-key",key).timeout(Duration::from_secs(12)).json(&body).send().await.map_err(|e|anyhow::anyhow!(request_reason(&e)))?).await}.await;
    crate::provider_budget::record(st,model,kind,response.as_ref().ok(),started.elapsed().as_millis() as u64);crate::cost_ledger::reconcile(st,attempt.as_deref(),None)?;let v=response?;let t=candidate_text(&v)?;
    if structured{let d:Value=serde_json::from_str(&t).context("provider_invalid_json")?;ensure!(d["decision"]=="reply"&&d["reply"]=="OK"&&d["reason"]=="in_scope","provider_invalid_decision");}
    else if role=="search"{ensure!(v["candidates"][0]["groundingMetadata"]["groundingChunks"].as_array().is_some_and(|a|!a.is_empty()),"provider_grounding_missing");}
    else{ensure!(t.trim().trim_end_matches('.')=="OK","provider_invalid_decision");}
    Ok(json!({"model":model,"role":role,"ok":true,"latency_ms":started.elapsed().as_millis() as u64,"at":chrono::Utc::now().timestamp(),"synthetic":true}))
}

pub(crate) fn guardian_probe_models(st:&crate::store::Store)->Result<Vec<String>>{
    let mut models=text_attempt_models(st)?;
    for role in ["media","learning","reasoning","search"]{
        let model=selected_model(st,role)?;
        if !models.contains(&model){models.push(model);}
    }
    Ok(models)
}
pub async fn guardian_probe(st:&crate::store::Store,model:&str)->Result<Value>{
    use anyhow::ensure;
    if model==crate::gemini_decisions::MODEL{return crate::gemini_decisions::recovery_probe(st).await}
    if model==crate::semantic::MODEL{return crate::semantic::guardian_probe(st).await}
    ensure!(guardian_probe_models(st)?.iter().any(|m|m==model),"provider_configuration");
    let permit=super::provider_circuit::Permit::acquire_recovery(model)?;
    let result=probe_text(st,"text",model,"guardian_provider_probe").await;
    permit.finish(match &result{Ok(_)=>super::provider_circuit::Outcome::Success,Err(e)=>super::provider_circuit::classify(&e.to_string())});
    result
}
async fn test_selection_inner(st:&crate::store::Store,role:&str,model:&str)->Result<Value>{
    use anyhow::ensure;ensure!(ROLES.contains(&role)&&compatible(role,model),"model_selection_invalid");
    if role=="live"{
        let mut cfg=st.voice_config()?;cfg["live_model"]=json!(model);
        let r=crate::gemini::preflight(st,&cfg).await;
        return Ok(json!({"model":model,"role":role,"ok":r["duplex_provider_verified"]==true,"output_verified":r["provider_verified"],"duplex_verified":r["duplex_provider_verified"],"latency_ms":r["first_audio_ms"],"reason":if r["duplex_provider_verified"]==true{Value::Null}else if r["provider_verified"]==true{r["input_probe"]["failure_reason"].clone()}else{r["failure_reason"].clone()},"at":chrono::Utc::now().timestamp(),"synthetic":true}));
    }
    let result=probe_text(st,role,model,"model_selection_probe").await;
    Ok(result.unwrap_or_else(|e|{let s=e.to_string();let reason=match s.as_str(){"provider_auth"|"provider_configuration"|"provider_timeout"|"provider_transport"|"provider_invalid_json"|"provider_invalid_decision"|"provider_empty_output"|"provider_output_limit"|"provider_rate_limit"|"provider_unavailable"|"provider_safety_block"|"provider_grounding_missing"=>s,_=>"provider_probe_failed".into()};json!({"model":model,"role":role,"ok":false,"reason":reason,"at":chrono::Utc::now().timestamp(),"synthetic":true})}))
}
pub async fn test_selection(st:&crate::store::Store,role:&str,model:&str)->Result<Value>{
 let revision=crate::credentials::revision("GEMINI_API_KEY");let mut result=test_selection_inner(st,role,model).await?;anyhow::ensure!(revision==crate::credentials::revision("GEMINI_API_KEY"),"provider_credentials_changed");result["credential_revision"]=json!(revision);
 let _guard=SAVE_LOCK.lock().await;let mut history=st.dash_setting("gemini_model_tests")?;if !history.is_object(){history=json!({});}history[role]=result.clone();st.dash_save("gemini_model_tests",&history)?;Ok(result)
}
static SAVE_LOCK:tokio::sync::Mutex<()>=tokio::sync::Mutex::const_new(());
pub async fn save_selection(st:&crate::store::Store,changes:&Value)->Result<Value>{
    let _guard=SAVE_LOCK.lock().await;let before=selected(st)?;let next=merge_settings(before.clone(),changes)?;
    let roles=ROLES.into_iter().filter(|r|before[*r]!=next[*r]).collect::<Vec<_>>();
    let revision=crate::credentials::revision("GEMINI_API_KEY");
    let tests=futures_util::future::join_all(roles.iter().map(|r|test_selection_inner(st,r,next[*r].as_str().unwrap_or("")))).await;
    let mut results=tests.into_iter().collect::<Result<Vec<_>>>()?;anyhow::ensure!(revision==crate::credentials::revision("GEMINI_API_KEY"),"provider_credentials_changed");for v in &mut results{v["credential_revision"]=json!(revision);}
    let mut history=st.dash_setting("gemini_model_tests")?;if !history.is_object(){history=json!({});}
    for v in &results{if let Some(r)=v["role"].as_str(){history[r]=v.clone();}}
    st.dash_save("gemini_model_tests",&history)?;
    if results.iter().any(|r|r["ok"]!=true){return Ok(json!({"saved":false,"tests":results,"settings":model_settings(st)?}));}
    st.dash_save("gemini_model_selection",&next)?;
    Ok(json!({"saved":true,"tests":results,"settings":model_settings(st)?}))
}
#[cfg(test)]mod selector_tests{use super::*;#[test]fn selection_persists_and_rejects_cross_role_and_same_fallback(){
    let st=crate::store::Store::open(std::path::Path::new(":memory:")).unwrap();
    let current=json!({"text":"gemini-3.5-flash-lite","fallback":"gemini-3.8-flash","media":"gemini-3.5-flash-lite","learning":"gemini-3.5-flash-lite","reasoning":"gemini-3.8-flash","search":"gemini-3.5-flash-lite","live":"gemini-3.8-live"});
    let next=merge_settings(current.clone(),&json!({"text":"gemini-3.6-flash"})).unwrap();st.dash_save("gemini_model_selection",&next).unwrap();
    assert_eq!(text_model(&st).unwrap(),"gemini-3.6-flash");assert_eq!(selected_model(&st,"media").unwrap(),"gemini-3.5-flash-lite");
    assert!(merge_settings(current.clone(),&json!({"text":"gemini-3.8-flash"})).is_err());assert!(merge_settings(current.clone(),&json!({"text":"gemini-3.8-live"})).is_err());assert!(merge_settings(current,&json!({"embedding":"gemini-3.8-flash"})).is_err());
}}
pub fn text_retryable(reason:&str)->bool{retryable(reason)||matches!(reason,"provider_configuration"|"provider_circuit_open"|"provider_free_cost_unverified"|"provider_model_mismatch"|"provider_credentials_changed")}
pub fn request_reason(e:&reqwest::Error)->&'static str{if e.is_timeout(){"provider_timeout"}else{"provider_transport"}}
#[cfg(test)]mod migration_tests{use super::*;#[test]fn retired_ids_and_thinking_are_migrated(){assert_eq!(migrate_model("gemini-2.5-flash"),"gemini-3.5-flash-lite");assert_eq!(migrate_model("gemini-2.5-pro"),"gemini-3.8-flash");assert_eq!(generation_config("gemini-3.5-flash-lite",true)["thinkingConfig"]["thinkingLevel"],"MINIMAL");assert_eq!(generation_config("gemini-3.8-flash",true)["thinkingConfig"]["thinkingLevel"],"LOW");assert!(!text_retryable("provider_auth"));assert!(!text_retryable("provider_safety_block"));}}
#[cfg(test)]mod model_status_tests{use super::*;#[test]fn only_model_identifiers_are_exposed(){assert_eq!(safe_model_name("models/gemini-2.5-flash"),Some("gemini-2.5-flash"));assert_eq!(safe_model_name("not a model"),None);assert_eq!(safe_model_name("gemini-test?secret=fixture"),None);}}

#[cfg(test)]mod economy_routing_tests{use super::*;#[test]fn no_premature_expensive_model_or_unqualified_insertion(){let names=vec!["gemini-3.8-flash".into(),"gemini-3.5-flash".into(),"gemini-3.5-flash-lite".into(),"openrouter:fixture/model:free@fixture".into()];let v=economy_order(names);assert_eq!(v[0],"openrouter:fixture/model:free@fixture");assert_eq!(v[1],"gemini-3.5-flash-lite");assert_eq!(v[2],"gemini-3.5-flash");assert_eq!(v[3],"gemini-3.8-flash");assert_eq!(economy_order(vec!["gemini-3.8-flash".into()]),vec!["gemini-3.8-flash"]);}}
