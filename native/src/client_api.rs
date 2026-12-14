//! Narrow first-party client API; never exposes the operator or MCP token.
//! Disabled unless a dedicated client token, owner identity and HTTPS origin
//! are explicitly provisioned. Writes require a second server-side opt-in.
use super::{App, mcp};
use axum::{Router, Json, extract::{State, DefaultBodyLimit}, http::{HeaderMap, HeaderValue, StatusCode, header}, response::{IntoResponse,Response}, routing::post};
use serde::Deserialize;
use serde_json::{Value,json};
use std::sync::{Arc,atomic::Ordering};
use subtle::ConstantTimeEq;
use whatsapp_rust::prelude::*;
use whatsapp_rust::wacore_binary::JidExt;

struct Config { token:String, owner:Jid, origin:String, writes:bool }
fn config(s:&App)->Option<Config>{
    let token=std::env::var("V12_CLIENT_TOKEN").ok()?;
    if !(32..=512).contains(&token.len())||!token.bytes().all(|b|b.is_ascii_graphic())
        ||bool::from(token.as_bytes().ct_eq(s.token.as_bytes()))
        ||bool::from(token.as_bytes().ct_eq(s.mcp_token.as_bytes())) {return None}
    let owner:Jid=std::env::var("V12_CLIENT_OWNER_JID").ok()?.parse().ok()?;
    let origin=std::env::var("V12_CLIENT_ORIGIN").ok()?;
    let url=reqwest::Url::parse(&origin).ok()?;
    if url.scheme()!="https"||url.host_str().is_none()||url.origin().ascii_serialization()!=origin {return None}
    Some(Config{token,owner,origin,writes:std::env::var("V12_CLIENT_WRITES").as_deref()==Ok("1")})
}
fn valid_origin(headers:&HeaderMap,config:&Config)->bool{
    headers.get(header::ORIGIN).map_or(true,|v|v.to_str().ok()==Some(config.origin.as_str()))
}
fn reply(status:StatusCode,data:Value,origin:Option<&str>)->Response{
    let mut res=(status,Json(data)).into_response();
    let headers=res.headers_mut();
    headers.insert(header::CACHE_CONTROL,HeaderValue::from_static("no-store"));
    headers.insert(header::VARY,HeaderValue::from_static("Origin"));
    if let Some(origin)=origin.and_then(|x|HeaderValue::from_str(x).ok()){
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN,origin);
        headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS,HeaderValue::from_static("POST, OPTIONS"));
        headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS,HeaderValue::from_static("authorization, content-type"));
    }
    res
}
fn denied(status:StatusCode,origin:Option<&str>)->Response{reply(status,json!({"ok":false,"error":"CLIENT_REQUEST_REJECTED","retry_unknown":false}),origin)}
async fn preflight(State(s):State<Arc<App>>,headers:HeaderMap)->Response{
    let Some(c)=config(&s) else{return denied(StatusCode::NOT_FOUND,None)};
    if headers.get(header::ORIGIN).is_none()||!valid_origin(&headers,&c){return denied(StatusCode::FORBIDDEN,None)}
    reply(StatusCode::OK,json!({"ok":true}),Some(&c.origin))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ClientRequest { owner_jid:String, operation:String, #[serde(default="empty")] arguments:Value, #[serde(default)] confirmed:bool }
fn empty()->Value{json!({})}
// Only these operations can be reached from the client. Never dispatch an
// arbitrary method, send messages, download files or export credentials.
fn allowed(operation:&str)->Option<(&'static str,bool)>{
    Some(match operation{
        "runtime"=>("copilot_runtime",false),
        "voice"=>("voice_settings",false),
        "outbound"=>("outbound_status",false),
        "apple_calendar"=>("icloud_calendar_status",false),
        "google_calendar"=>("google_calendar_status",false),
        "activity"=>("copilot_activity",false),
        "memory"=>("memory_retrieve",false),
        "stickers"=>("copilot_records",false),
        "draft"=>("gemini_draft_reply",false),
        "policy"=>("conversation_settings",false),
        "reply_events"=>("reply_event_log",false),
        "call_status"=>("call_status",false),
        "call_request"=>("operation_status",false),
        "call_result"=>("call_result",false),
        "list_calls"=>("list_calls",false),
        "start_call"=>("start_call",true),
        "end_call"=>("end_call",true),
        "policy_update"=>("update_conversation_settings",true),
        "google_connect"=>("google_calendar_connect",true),
        "apple_probe"=>("icloud_calendar_probe",true),
        _=>return None,
    })
}
fn private_chat(v:&Value)->bool{
    v.as_str().is_some_and(|s|s.len()<=128&&s.rsplit_once('@').is_some_and(|(u,d)|
        !u.is_empty()&&u.bytes().all(|b|b.is_ascii_digit())&&d=="s.whatsapp.net"))
}
fn constrained(operation:&str,args:&Value)->bool{
    if !args.is_object(){return false}
    match operation{
        "memory"=>private_chat(&args["chat_jid"])&&args["query"].as_str().is_some_and(|s|!s.trim().is_empty()&&s.len()<=256),
        "stickers"=>args["kind"]=="sticker"&&args.get("chat_jid").is_none_or(private_chat)&&args.get("query").is_none_or(|v|v.as_str().is_some_and(|s|s.len()<=256)),
        "draft"=>private_chat(&args["recipient"])&&args.get("instruction").is_none_or(|v|v.as_str().is_some_and(|s|s.len()<=2000)),
        "call_request"=>args["kind"]=="call"&&args["id"].as_str().is_some_and(|id|id.len()==36&&id.bytes().all(|b|b.is_ascii_hexdigit()||b==b'-')),
        "start_call"=>private_chat(&args["recipient"])&&args.get("read_context").is_none()
            &&args["objective"].as_str().is_some_and(|s|!s.trim().is_empty()&&s.len()<=1000),
        "policy_update"=>{
            if !private_chat(&args["chat_jid"]){return false}
            let Some(changes)=args["changes"].as_object() else{return false};
            if changes.is_empty()||changes.keys().any(|k|!matches!(k.as_str(),"mode"|"paused"|"scope"|"expires_at"|"approved_replies"|"allow_freeform"|"confirmed_by_user"|"active_window")){return false}
            // A broad freeform automatic policy is not available in this alpha.
            if changes.get("allow_freeform")==Some(&Value::Bool(true)){return false}
            if changes.get("active_window").is_some_and(|v|!super::policy_window::valid(v)){return false}
            if changes.get("mode").and_then(Value::as_str)==Some("automatic"){
                return changes.get("confirmed_by_user")==Some(&Value::Bool(true))
                    &&changes.get("allow_freeform")==Some(&Value::Bool(false))
                    &&changes.get("approved_reactions").is_none()
                    &&changes.get("scope").and_then(Value::as_str).is_some_and(|s|!s.trim().is_empty())
                    &&changes.get("approved_replies").and_then(Value::as_array).is_some_and(|r|!r.is_empty())
                    &&changes.get("expires_at").and_then(Value::as_str)
                        .and_then(|s|chrono::DateTime::parse_from_rfc3339(s).ok())
                        .is_some_and(|t|t.timestamp_millis()>chrono::Utc::now().timestamp_millis());
            }
            // Pause or reduce privileges without implicitly re-enabling a
            // pre-existing automatic/freeform policy.
            if changes.get("paused")==Some(&Value::Bool(false)) && !matches!(changes.get("mode").and_then(Value::as_str),Some("on_request"|"draft")){return false}
            if changes.get("mode").and_then(Value::as_str)==Some("draft") && (changes.get("confirmed_by_user")!=Some(&Value::Bool(true))||!changes.get("scope").and_then(Value::as_str).is_some_and(|s|!s.trim().is_empty())){return false}
            if !matches!(changes.get("mode").and_then(Value::as_str),None|Some("on_request"|"draft")){return false}
            if changes.get("mode").is_none() {return changes.len()==1 && changes.get("paused")==Some(&Value::Bool(true))}
            true
        },
        "policy"|"reply_events"=>private_chat(&args["chat_jid"]),
        _=>true,
    }
}
async fn handle(State(s):State<Arc<App>>,headers:HeaderMap,Json(q):Json<ClientRequest>)->Response{
    let Some(c)=config(&s) else{return denied(StatusCode::NOT_FOUND,None)};
    if !valid_origin(&headers,&c){return denied(StatusCode::FORBIDDEN,None)}
    let origin=Some(c.origin.as_str());
    let valid=headers.get(header::AUTHORIZATION).and_then(|v|v.to_str().ok()).and_then(|v|v.strip_prefix("Bearer "))
        .is_some_and(|v|bool::from(v.as_bytes().ct_eq(c.token.as_bytes())));
    if !valid{return denied(StatusCode::UNAUTHORIZED,origin)}
    let Ok(owner)=q.owner_jid.parse::<Jid>() else{return denied(StatusCode::FORBIDDEN,origin)};
    // Both the configured owner and the caller's linked identity must match
    // the actual backend session. Never trust a client-supplied identity alone.
    let snap=s.client.persistence_manager().get_device_snapshot();
    let live_owner=[snap.pn.as_ref(),snap.lid.as_ref()].into_iter().flatten().any(|j|j.is_same_user_as(&c.owner));
    let caller=[snap.pn.as_ref(),snap.lid.as_ref()].into_iter().flatten().any(|j|j.is_same_user_as(&owner));
    if !live_owner||!caller{return denied(StatusCode::FORBIDDEN,origin)}
    if q.operation=="session" {
        return reply(StatusCode::OK,json!({"ok":true,"data":{"contract":1,"identity_verified":true,"connected":s.connected.load(Ordering::Acquire),"writes_enabled":c.writes&&s.writes}}),origin)
    }
    if q.operation=="provider_status"&&q.arguments==json!({}){
        let key=std::env::var("GEMINI_API_KEY").ok().is_some_and(|s|!s.is_empty());
        let model=std::env::var("GEMINI_MODEL").ok().filter(|s|s.starts_with("gemini-")&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'.'));
        return reply(StatusCode::OK,json!({"ok":true,"data":{"configured":key&&model.is_some(),"text_enabled":std::env::var("V12_ENABLE_GEMINI_DRAFT").as_deref()==Ok("1"),"model":model,"semantic_enabled":std::env::var("V12_ENABLE_SEMANTIC").as_deref()==Ok("1"),"usage":s.store.provider_usage().ok(),"provider_verified":false}}),origin)
    }
    if q.operation=="incoming_offers"&&private_chat(&q.arguments["chat_jid"]){
        let Ok(peer)=q.arguments["chat_jid"].as_str().unwrap_or("").parse::<Jid>() else{return denied(StatusCode::BAD_REQUEST,origin)};
        let offers=match s.offers.lock(){
            Ok(mut rows)=>{rows.retain(|_,(_,t)|t.elapsed()<std::time::Duration::from_secs(30));rows.iter().filter(|(_, (call,_))|call.from.is_same_user_as(&peer)).map(|(id,(_,t))|json!({"id":id,"remaining_seconds":30u64.saturating_sub(t.elapsed().as_secs())})).collect::<Vec<_>>()},
            Err(_)=>return denied(StatusCode::INTERNAL_SERVER_ERROR,origin),
        };
        return reply(StatusCode::OK,json!({"ok":true,"data":{"offers":offers}}),origin)
    }
    if q.operation=="answer_ai"{
        if !q.confirmed||!c.writes||!s.writes||!s.connected.load(Ordering::Acquire)||!private_chat(&q.arguments["chat_jid"]){return denied(StatusCode::FORBIDDEN,origin)}
        let Ok(peer)=q.arguments["chat_jid"].as_str().unwrap_or("").parse::<Jid>() else{return denied(StatusCode::BAD_REQUEST,origin)};
        let Some(id)=q.arguments["offer_id"].as_str().filter(|s|!s.is_empty()&&s.len()<=256) else{return denied(StatusCode::BAD_REQUEST,origin)};
        let Some(objective)=q.arguments["objective"].as_str().filter(|s|!s.trim().is_empty()&&s.len()<=1000) else{return denied(StatusCode::BAD_REQUEST,origin)};
        let exact=s.offers.lock().ok().is_some_and(|rows|rows.get(id).is_some_and(|(call,t)|call.from.is_same_user_as(&peer)&&t.elapsed()<std::time::Duration::from_secs(30)));
        if !exact{return denied(StatusCode::GONE,origin)}
        return match super::answer_impl(s,id.to_owned(),Some(objective.to_owned())).await{
            Ok(Json(data))=>reply(StatusCode::OK,json!({"ok":true,"data":data}),origin),
            Err(_)=>denied(StatusCode::UNPROCESSABLE_ENTITY,origin),
        }
    }
    let Some((tool,write))=allowed(&q.operation) else{return denied(StatusCode::FORBIDDEN,origin)};
    if !constrained(&q.operation,&q.arguments)||write&&(!q.confirmed||!c.writes||!s.writes||!s.connected.load(Ordering::Acquire)){
        return denied(StatusCode::FORBIDDEN,origin)
    }
    // A client rule replaces approved reactions/media consent rather than silently
    // inheriting a more permissive rule created by another interface.
    let mut args=q.arguments;
    if q.operation=="policy_update"&&args["changes"]["mode"].is_string(){
        args["changes"]["approved_reactions"]=json!([]);
        args["changes"]["media_enabled"]=json!(false);
    }
    match mcp::invoke(s,tool,args).await{
        Ok(data)=>reply(StatusCode::OK,json!({"ok":true,"data":data}),origin),
        Err(_)=>denied(StatusCode::UNPROCESSABLE_ENTITY,origin),
    }
}
pub(super) fn routes(s:Arc<App>)->Router{
    Router::new().route("/v12/client",post(handle).options(preflight))
        .layer(DefaultBodyLimit::max(16*1024)).with_state(s)
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn no_generic_execution(){for n in ["extended_send_message","tools/call","download_media","read_plan","set_outbound_pause","memory_retrieve","copilot_save","copilot_records","gemini_draft_reply"]{assert!(allowed(n).is_none());}}
    #[test]fn bounded_reads(){assert!(constrained("memory",&json!({"chat_jid":"1@s.whatsapp.net","query":"hello"})));assert!(!constrained("memory",&json!({"query":"hello"})));assert!(!constrained("stickers",&json!({"kind":"memory"})));assert!(!constrained("draft",&json!({"recipient":"1@g.us"})));}
    #[test]fn explicit_call_only(){assert_eq!(allowed("start_call"),Some(("start_call",true)));assert!(!constrained("start_call",&json!({"recipient":"1@g.us","objective":"hello"})));assert!(!constrained("start_call",&json!({"recipient":"1@s.whatsapp.net","objective":"hello","read_context":{}})));assert!(constrained("start_call",&json!({"recipient":"1@s.whatsapp.net","objective":"hello"})));}
    #[test]fn no_implicit_automatic_activation(){let j="1@s.whatsapp.net";for changes in [json!({"paused":false}),json!({"mode":"automatic"}),json!({"mode":"automatic","allow_freeform":true}),json!({"scope":"all"})]{assert!(!constrained("policy_update",&json!({"chat_jid":j,"changes":changes})));}assert!(constrained("policy_update",&json!({"chat_jid":j,"changes":{"paused":true}})));}
    #[test]fn safe_automation_requires_exact_replies_and_expiry(){let args=json!({"chat_jid":"1@s.whatsapp.net","changes":{"mode":"automatic","allow_freeform":false,"confirmed_by_user":true,"scope":"office hours question","approved_replies":["Tomorrow"],"expires_at":"2099-12-01T10:00:00Z"}});assert!(constrained("policy_update",&args));}
}
