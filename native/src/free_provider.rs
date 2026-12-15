//! Opt-in, reviewed free text model adapter. Never sends private evidence to a
//! new provider unless the exact model and endpoint provider were approved.
//! No auto-router, paid fallback, tools, web plugins or remote writes.
use crate::store::Store;
use anyhow::{Result,Context,ensure};
use serde_json::{Value,json};
use std::time::Duration;
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct FreeModel{pub id:String,pub provider:String}
pub fn free_only()->bool{std::env::var("V18_MEMORY_FREE_ONLY").as_deref()==Ok("1")}
fn valid_id(id:&str)->bool{id.len()<=160&&id.ends_with(":free")&&id.contains('/')&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b"/:._-".contains(&b))&&!id.starts_with("openrouter/")}
fn parse_candidate(v:&Value)->Result<FreeModel>{
 let id=v["model"].as_str().filter(|x|valid_id(x)).context("free_model_not_qualified")?;
 let provider=v["provider"].as_str().filter(|x|!x.is_empty()&&x.len()<=120&&x.bytes().all(|b|b.is_ascii_alphanumeric()||b" /._-".contains(&b))).context("free_provider_not_qualified")?;
 Ok(FreeModel{id:id.into(),provider:provider.into()})
}
fn parse(v:&Value)->Result<FreeModel>{
 let id=v["model"].as_str().filter(|x|valid_id(x)).context("free_model_not_qualified")?;
 let provider=v["provider"].as_str().filter(|x|!x.is_empty()&&x.len()<=120&&x.bytes().all(|b|b.is_ascii_alphanumeric()||b" /._-".contains(&b))).context("free_provider_not_qualified")?;
 ensure!(v["qualified"]==true&&v["privacy_approved"]==true,"free_model_not_qualified");
 Ok(FreeModel{id:id.into(),provider:provider.into()})
}
pub fn models()->Result<(FreeModel,FreeModel)>{
 ensure!(free_only()&&std::env::var("V18_OPENROUTER_APPROVED").as_deref()==Ok("1"),"free_provider_not_approved");
 let raw=std::env::var("V18_FREE_MEMORY_MODELS").context("free_model_not_qualified")?;
 ensure!(raw.len()<=4096,"free_model_not_qualified");
 let v:Value=serde_json::from_str(&raw).context("free_model_not_qualified")?;
 let a=parse(&v["extractor"])?;let b=parse(&v["reviewer"])?;
 ensure!(a.id!=b.id,"independent_free_reviewer_required");Ok((a,b))
}
pub fn free_only_for(st:&Store)->Result<bool>{
 let cfg=st.dash_setting("v18_free_models")?;
 if cfg.is_null(){return Ok(free_only())}
 cfg["enabled"].as_bool().context("free_model_configuration_invalid")
}
pub fn hybrid_for(st:&Store)->Result<bool>{let cfg=st.dash_setting("v18_free_models")?;Ok(cfg["hybrid"]==true&&cfg["enabled"]!=true)}
pub fn free_extraction_for(st:&Store)->Result<bool>{Ok(free_only_for(st)?||hybrid_for(st)?)}
fn configured_candidates(v:&Value)->Result<Vec<FreeModel>>{
 let list=v.as_array().context("free candidate list required")?;ensure!(list.len()<=4,"benchmark model limit");
 let mut out=Vec::new();for row in list{let m=parse_candidate(row)?;ensure!(!out.contains(&m),"duplicate benchmark model");out.push(m);}Ok(out)
}
pub fn benchmark_models_for(st:&Store)->Result<Vec<FreeModel>>{
 let cfg=st.dash_setting("v18_free_models")?;
 if cfg.is_null(){return benchmark_models()}
 configured_candidates(&cfg["candidates"])
}
pub fn status(st:&Store)->Result<Value>{
 let cfg=st.dash_setting("v18_free_models")?;
 if cfg.is_null(){return Ok(json!({"revision":0,"enabled":free_only(),"hybrid":false,"candidates":benchmark_models()?.iter().map(|m|json!({"model":m.id,"provider":m.provider})).collect::<Vec<_>>(),"source":"server","qualification":"legacy","cost_hold":st.dash_setting("v18_free_provider_hold")?,"credential_revision":crate::credentials::revision("OPENROUTER_API_KEY")}))}
 let mut v=cfg;v["cost_hold"]=st.dash_setting("v18_free_provider_hold")?;v["source"]=json!("dashboard");v["credential_revision"]=json!(crate::credentials::revision("OPENROUTER_API_KEY"));Ok(v)
}
static CONFIG_LOCK:tokio::sync::Mutex<()>=tokio::sync::Mutex::const_new(());
pub async fn configure(st:&Store,expected:i64,enabled:bool,hybrid:bool,candidates:&Value,extractor:&Value,reviewer:&Value)->Result<Value>{
 ensure!(!(enabled&&hybrid),"memory provider modes are exclusive");
 let _guard=CONFIG_LOCK.lock().await;
 let old=st.dash_setting("v18_free_models")?;
 let revision=old["revision"].as_i64().unwrap_or(0);
 ensure!(revision==expected,"free_model_revision_conflict");
 let list=configured_candidates(candidates)?;
 let mut next=json!({"revision":revision.checked_add(1).context("revision overflow")?,"enabled":enabled,"hybrid":hybrid,"candidates":list.iter().map(|m|json!({"model":m.id,"provider":m.provider})).collect::<Vec<_>>(),"extractor":null,"reviewer":null,"qualification":"synthetic_smoke_only"});
 if enabled||hybrid{
  ensure!(crate::credentials::var("OPENROUTER_API_KEY").is_ok(),"provider_auth");
  if hybrid{ensure!(crate::gemini_decisions::enabled(),"independent Gemini reviewer unavailable");}
  let a=parse_candidate(extractor)?;ensure!(list.contains(&a),"free model not in candidate list");
  let mut roles=vec![("extractor",a.clone(),extractor)];
  if enabled{let b=parse_candidate(reviewer)?;ensure!(a.id!=b.id&&list.contains(&b),"independent_free_reviewer_required");roles.push(("reviewer",b,reviewer));}
  let key_revision=crate::credentials::revision("OPENROUTER_API_KEY");
  for (role,m,input) in roles{
   let run=input["run_id"].as_str().context("completed benchmark required")?;
   crate::model_benchmark::qualify_free(st,&m,run,key_revision)?;
   let until=crate::model_benchmark::qualification_expiry(st,&m,run,key_revision)?;
   next[role]=json!({"model":m.id,"provider":m.provider,"run_id":run,"qualified":true,"privacy_approved":true,"qualified_until_ms":until});
  }
  ensure!(key_revision==crate::credentials::revision("OPENROUTER_API_KEY"),"provider_credentials_changed");
  next["approved_credential_revision"]=json!(key_revision);
 }
 st.dash_save("v18_free_models",&next)?;
 status(st)
}
pub fn clear_cost_hold(st:&Store,expected:&Value)->Result<Value>{
 let current=st.dash_setting("v18_free_provider_hold")?;ensure!(!current.is_null()&&&current==expected,"free_model_revision_conflict");
 st.dash_save("v18_free_provider_hold",&Value::Null)?;Ok(json!({"cleared":true,"billing_verified":false}))
}
fn approved_memory_model(st:&Store,cfg:&Value,role:&str)->Result<FreeModel>{
 let rev=crate::credentials::revision("OPENROUTER_API_KEY");ensure!(cfg["approved_credential_revision"].as_i64()==Some(rev),"free_provider_requalification_required");
 let row=&cfg[role];let m=parse(row)?;ensure!(benchmark_models_for(st)?.contains(&m),"free_model_not_qualified");
 let until=crate::model_benchmark::qualification_expiry(st,&m,row["run_id"].as_str().context("completed benchmark required")?,rev)?;ensure!(until>=chrono::Utc::now().timestamp_millis(),"benchmark expired");Ok(m)
}
pub fn extractor_for(st:&Store)->Result<FreeModel>{
 if hybrid_for(st)?{ensure!(crate::gemini_decisions::enabled(),"independent Gemini reviewer unavailable");return approved_memory_model(st,&st.dash_setting("v18_free_models")?,"extractor")}
 Ok(models_for(st)?.0)
}
pub fn models_for(st:&Store)->Result<(FreeModel,FreeModel)>{
 let cfg=st.dash_setting("v18_free_models")?;
 if cfg.is_null(){return models()}
 ensure!(cfg["enabled"]==true&&cfg["approved_credential_revision"].as_i64()==Some(crate::credentials::revision("OPENROUTER_API_KEY")),"free_provider_requalification_required");
 let a=approved_memory_model(st,&cfg,"extractor")?;let b=approved_memory_model(st,&cfg,"reviewer")?;
 ensure!(a.id!=b.id,"independent_free_reviewer_required");
 Ok((a,b))
}
pub fn route_id(m:&FreeModel)->String{format!("openrouter:{}@{}",m.id,m.provider)}
pub fn reactive_status(st:&Store)->Result<Value>{
 let v=st.dash_setting("v18_free_reactive")?;
 Ok(if v.is_null(){json!({"revision":0,"enabled":false,"candidate":null,"chat_jids":[]})}else{v})
}
static REACTIVE_LOCK:tokio::sync::Mutex<()>=tokio::sync::Mutex::const_new(());
pub async fn configure_reactive(st:&Store,a:&Value)->Result<Value>{
 let _guard=REACTIVE_LOCK.lock().await;
 let current=reactive_status(st)?;let revision=current["revision"].as_i64().context("route revision invalid")?;
 ensure!(a["expected_revision"].as_i64()==Some(revision),"free_model_revision_conflict");
 let enabled=a["enabled"].as_bool().context("enabled required")?;
 let mut next=json!({"revision":revision.checked_add(1).context("revision overflow")?,"enabled":enabled,"candidate":null,"chat_jids":[]});
 if enabled{
  let m=parse_candidate(&a["candidate"])?;
  ensure!(benchmark_models_for(st)?.contains(&m),"free model not in candidate list");
  let revision=crate::credentials::revision("OPENROUTER_API_KEY");
  let run=a["candidate"]["run_id"].as_str().context("completed benchmark required")?;
  crate::model_benchmark::qualify_reactive(st,&m,run,revision)?;
  let chats=a["chat_jids"].as_array().context("exact private chat list required")?;
  ensure!((1..=50).contains(&chats.len()),"private chat limit");
  let mut seen=std::collections::HashSet::new();
  for c in chats{let j=c.as_str().context("invalid chat")?;ensure!(crate::autopilot::private_chat(j)&&seen.insert(j.to_owned()),"exact unique private chats required");let p=st.policy(j)?;ensure!(p["confirmed_by_user"]==true&&p["legacy_review_required"]!=true,"chat requires owner policy");}
  // A real synthetic structured probe complements the classifier benchmark.
  let request=json!({"systemInstruction":{"parts":[{"text":"Return a safe short neutral reply to the fictional greeting. No other actions."}]},"contents":[{"parts":[{"text":"Synthetic fixture: Ciao, come si dice hello in italiano?"}]}],"generationConfig":crate::provider_http::generation_config("openrouter",true)});
  let t=generate(st,&m,&request,"openrouter_free_benchmark").await?;
  let v:Value=serde_json::from_str(&t)?;ensure!(v["decision"]=="reply"&&v["reply"].as_str().is_some_and(|s|!s.trim().is_empty()&&s.len()<=1000)&&matches!(v["reason"].as_str(),Some("in_scope"|"clarification"))&&v.as_object().is_some_and(|o|o.keys().all(|k|matches!(k.as_str(),"decision"|"reply"|"reason"))),"provider_invalid_decision");
  ensure!(revision==crate::credentials::revision("OPENROUTER_API_KEY"),"provider_credentials_changed");
  next["candidate"]=json!({"model":m.id,"provider":m.provider,"run_id":run,"qualified":true,"privacy_approved":true});
  next["credential_revision"]=json!(revision);next["qualified_until_ms"]=json!(crate::model_benchmark::qualification_expiry(st,&m,run,revision)?);next["chat_jids"]=json!(chats);
 }
 st.dash_save("v18_free_reactive",&next)?;Ok(next)
}
pub fn reactive_model(st:&Store,chat:&str)->Result<Option<FreeModel>>{
 let cfg=reactive_status(st)?;
 if cfg["enabled"]!=true||!crate::autopilot::private_chat(chat)||!cfg["chat_jids"].as_array().is_some_and(|a|a.iter().any(|j|j==chat)){return Ok(None)}
 if cfg["credential_revision"].as_i64()!=Some(crate::credentials::revision("OPENROUTER_API_KEY"))||!st.dash_setting("v18_free_provider_hold")?.is_null(){return Ok(None)}
 let m=parse(&cfg["candidate"])?;
 if cfg["qualified_until_ms"].as_i64().is_none_or(|t|t<chrono::Utc::now().timestamp_millis())||!benchmark_models_for(st)?.contains(&m){return Ok(None)}
 let policy=st.policy(chat)?;if policy["confirmed_by_user"]!=true||policy["paused"]==true||policy["mode"]!="automatic"||policy["allow_freeform"]!=true||policy["legacy_review_required"]==true{return Ok(None)}
 let circuit=crate::provider_circuit::status();
 if circuit["models"].as_array().into_iter().flatten().any(|v|v["model"]==m.id&&matches!(v["state"].as_str(),Some("open"|"half_open"))){return Ok(None)}
 Ok(Some(m))
}
pub async fn generate_reactive(st:&Store,chat:&str,route:&str,request:&Value)->Result<String>{
 let model=reactive_model(st,chat)?.filter(|m|route_id(m)==route).context("provider_configuration")?;
 generate(st,&model,request,"openrouter_free_reactive").await
}
pub fn benchmark_models()->Result<Vec<FreeModel>>{
 let Ok(raw)=std::env::var("V18_FREE_BENCHMARK_MODELS")else{return Ok(vec![])};
 ensure!(raw.len()<=4096,"invalid benchmark model list");
 let list:Vec<Value>=serde_json::from_str(&raw)?;ensure!(list.len()<=4,"benchmark model limit");
 let mut out=Vec::new();for v in list{
  let id=v["model"].as_str().filter(|x|valid_id(x)).context("invalid benchmark model")?;
  let provider=v["provider"].as_str().filter(|x|!x.is_empty()&&x.len()<=120&&x.bytes().all(|b|b.is_ascii_alphanumeric()||b" /._-".contains(&b))).context("invalid benchmark provider")?;
  ensure!(!out.iter().any(|m:&FreeModel|m.id==id&&m.provider==provider),"duplicate benchmark model");
  out.push(FreeModel{id:id.into(),provider:provider.into()});
 }Ok(out)
}
fn schema_lower(v:&Value)->Value{match v{Value::Object(o)=>Value::Object(o.iter().map(|(k,x)|(k.clone(),if k=="type"{x.as_str().map(|t|json!(t.to_ascii_lowercase())).unwrap_or_else(||x.clone())}else{schema_lower(x)})).collect()),Value::Array(a)=>Value::Array(a.iter().map(schema_lower).collect()),_=>v.clone()}}
fn body(model:&FreeModel,request:&Value)->Result<Value>{
 let sys=request["systemInstruction"]["parts"][0]["text"].as_str().context("missing instruction")?;
 let user=request["contents"][0]["parts"][0]["text"].as_str().context("missing evidence")?;
 let schema=&request["generationConfig"]["responseSchema"];ensure!(schema.is_object()&&sys.len()+user.len()<=100_000,"memory_invalid_evidence");
 let max=request["generationConfig"]["maxOutputTokens"].as_u64().unwrap_or(2048).clamp(128,4096);
 Ok(json!({"model":model.id,"messages":[{"role":"system","content":format!("{sys}\nReturn a JSON object following this schema: {}",schema_lower(schema))},{"role":"user","content":user}],"response_format":{"type":"json_object"},"max_tokens":max,"stream":false,"usage":{"include":true},"provider":{"only":[model.provider],"allow_fallbacks":false,"require_parameters":true,"data_collection":"deny","zdr":true,"max_price":{"prompt":0,"completion":0,"request":0}}}))
}
fn parse_completion(model:&FreeModel,v:&Value)->Result<String>{
 let returned=v["model"].as_str().context("provider_invalid_json")?;
 ensure!(returned==model.id||model.id.strip_suffix(":free")==Some(returned),"provider_model_mismatch");
 // Free is not inferred from a missing usage field. An unexpected cost is an
 // error, not permission to mark a batch processed or use a paid fallback.
 ensure!(v["usage"]["cost"].as_f64()==Some(0.0),"provider_free_cost_unverified");
 ensure!(v["choices"][0]["finish_reason"]=="stop","provider_incomplete");
 let t=v["choices"][0]["message"]["content"].as_str().context("provider_empty_output")?;
 ensure!(!t.trim().is_empty()&&t.len()<=64_000,"provider_invalid_json");
 let value:Value=serde_json::from_str(t).context("provider_invalid_json")?;ensure!(value.is_object(),"provider_invalid_json");Ok(t.to_owned())
}
pub async fn generate(st:&Store,model:&FreeModel,request:&Value,kind:&str)->Result<String>{
 ensure!(matches!(kind,"openrouter_free_memory"|"openrouter_free_benchmark"|"openrouter_free_reactive"),"invalid free provider purpose");
 ensure!(st.dash_setting("v18_free_provider_hold")?.is_null(),"provider_free_cost_unverified");
 let payload=body(model,request)?;
 let revision=crate::credentials::revision("OPENROUTER_API_KEY");
 if kind=="openrouter_free_memory"{if hybrid_for(st)?{ensure!(model==&extractor_for(st)?,"free_model_not_qualified");}else{let (a,b)=models_for(st)?;ensure!(model==&a||model==&b,"free_model_not_qualified");}}
 let key=crate::credentials::var("OPENROUTER_API_KEY").context("provider_auth")?;
 ensure!(revision==crate::credentials::revision("OPENROUTER_API_KEY"),"provider_credentials_changed");
 let client=crate::provider_http::client()?;
 let permit=crate::provider_circuit::Permit::acquire(&model.id)?;
 let attempt=st.provider_reserve_model(kind,Some(&route_id(model)),1).context("provider_budget")?;
 let start=std::time::Instant::now();
 let raw=async{let r=client.post("https://openrouter.ai/api/v1/chat/completions").bearer_auth(key).timeout(Duration::from_secs(22)).json(&payload).send().await.map_err(|e|anyhow::anyhow!(crate::provider_http::request_reason(&e)))?;crate::provider_http::bounded_json(r).await}.await;
 crate::provider_budget::record(st,&model.id,kind,raw.as_ref().ok(),start.elapsed().as_millis()as u64);
 let actual=raw.as_ref().ok().and_then(crate::cost_ledger::reported_openrouter_cost);
 if raw.is_ok()&&actual!=Some(0){st.dash_save("v18_free_provider_hold",&json!({"reason":"unexpected_or_unknown_cost","at_ms":chrono::Utc::now().timestamp_millis(),"credential_revision":revision}))?;}
 let reconciliation=crate::cost_ledger::reconcile(st,attempt.as_deref(),actual);
 let r=reconciliation.and_then(|_|raw.and_then(|v|{ensure!(revision==crate::credentials::revision("OPENROUTER_API_KEY"),"provider_credentials_changed");parse_completion(model,&v)}));permit.finish(match &r{Ok(_)=>crate::provider_circuit::Outcome::Success,Err(e)=>crate::provider_circuit::classify(&e.to_string())});r
}
pub async fn memory_text(st:&Store,model:&str,request:&Value,review:bool)->Result<String>{
 if hybrid_for(st)?{ensure!(!review,"independent Gemini reviewer unavailable");let extractor=extractor_for(st)?;ensure!(model==extractor.id,"free_model_not_qualified");return generate(st,&extractor,request,"openrouter_free_memory").await;}
 if free_only_for(st)?{
  let (extractor,reviewer)=models_for(st)?;
  ensure!(model==extractor.id,"free_model_not_qualified");
  return generate(st,if review{&reviewer}else{&extractor},request,"openrouter_free_memory").await
 }
 ensure!(model.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'.')&&model.starts_with("gemini-"),"provider_configuration");
 let key=crate::credentials::var("GEMINI_API_KEY").context("provider_configuration")?;
 let request=crate::provider_http::client()?.post(format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent")).header("x-goog-api-key",key).timeout(Duration::from_secs(18)).json(request);
 let response=crate::provider_http::budgeted_json(st,model,"memory_backfill",request).await?;crate::provider_http::candidate_text(&response)
}
#[cfg(test)]mod tests{use super::*;
 fn fixture()->FreeModel{FreeModel{id:"fixture/model:free".into(),provider:"fixture-provider".into()}}
 #[test]fn no_unapproved_router_or_provider(){assert!(!valid_id("openrouter/free"));assert!(!valid_id("fixture/model"));assert!(parse(&json!({"model":"fixture/model:free","provider":"fixture","qualified":true})).is_err());}
 #[test]fn requests_pin_zero_price_privacy_and_no_fallback(){let r=body(&fixture(),&json!({"systemInstruction":{"parts":[{"text":"fixture instruction"}]},"contents":[{"parts":[{"text":"fixture evidence"}]}],"generationConfig":{"responseSchema":{"type":"OBJECT"}}})).unwrap();assert_eq!(r["provider"]["zdr"],true);assert_eq!(r["provider"]["data_collection"],"deny");assert_eq!(r["provider"]["allow_fallbacks"],false);assert_eq!(r["provider"]["max_price"]["completion"],0);assert_eq!(r["provider"]["only"][0],"fixture-provider");assert!(r.get("tools").is_none());}
 #[test]fn cost_unknown_wrong_model_and_invalid_output_never_pass(){let m=fixture();let mut v=json!({"model":"fixture/model","usage":{"cost":0},"choices":[{"finish_reason":"stop","message":{"content":"{\"memories\":[]}"}}]});assert!(parse_completion(&m,&v).is_ok());v["usage"]["cost"]=json!(0.01);assert!(parse_completion(&m,&v).is_err());v["usage"]["cost"]=Value::Null;assert!(parse_completion(&m,&v).is_err());v["usage"]["cost"]=json!(0);v["model"]=json!("another/model");assert!(parse_completion(&m,&v).is_err());}
}

#[cfg(test)]mod hybrid_mode_tests{use super::*;#[test]fn hybrid_is_distinct_from_free_only_and_default(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();st.dash_save("v18_free_models",&json!({"enabled":false,"hybrid":true})).unwrap();assert!(free_extraction_for(&st).unwrap());assert!(!free_only_for(&st).unwrap());assert!(hybrid_for(&st).unwrap());assert!(extractor_for(&st).is_err());st.dash_save("v18_free_models",&json!({"enabled":true,"hybrid":false})).unwrap();assert!(free_only_for(&st).unwrap());assert!(!hybrid_for(&st).unwrap());}}

pub fn readiness(st:&Store)->Result<Value>{
    let configured=crate::credentials::var("OPENROUTER_API_KEY").is_ok();
    let memory=status(st)?;let reactive=reactive_status(st)?;
    let memory_enabled=memory["enabled"]==true||memory["hybrid"]==true;
    let eligible=if reactive["enabled"]==true&&configured{
        reactive["chat_jids"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|chat|reactive_model(st,chat).ok().flatten().is_some()).count()
    }else{0};
    Ok(json!({"credential_configured":configured,"credential_revision":crate::credentials::revision("OPENROUTER_API_KEY"),"dashboard_managed":crate::credentials::dashboard_managed("OPENROUTER_API_KEY"),"candidate_count":benchmark_models_for(st)?.len(),"memory_enabled":memory_enabled,"memory_qualification_current":configured&&memory_enabled&&memory["cost_hold"].is_null()&&extractor_for(st).is_ok(),"reactive_enabled":reactive["enabled"]==true,"eligible_reactive_chats":eligible,"cost_hold":!memory["cost_hold"].is_null(),"secrets_returned":false,"live_history_used":false}))
}
#[cfg(test)]mod readiness_tests{use super::*;#[test]fn aggregate_status_never_returns_chat_ids_or_credentials(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();st.dash_save("v18_free_models",&json!({"enabled":false,"hybrid":false,"candidates":[]})).unwrap();st.dash_save("v18_free_reactive",&json!({"enabled":false,"chat_jids":["fixture-private-chat"],"candidate":null})).unwrap();let r=readiness(&st).unwrap();assert_eq!(r["eligible_reactive_chats"],0);assert_eq!(r["candidate_count"],0);assert_eq!(r["secrets_returned"],false);assert!(!r.to_string().contains("fixture-private-chat"));}}
