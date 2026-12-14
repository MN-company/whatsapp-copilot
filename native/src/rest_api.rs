//! Opt-in single-owner REST gateway with separately scoped integration identities.
//! All message operations use an explicit exact-chat allowlist; sends are off by default.
use super::{App,Recent,Send,normalize_recipient,recent,send};
use axum::{Router,Json,Extension,extract::{State,Query,Request,DefaultBodyLimit},http::{header,HeaderValue,StatusCode},middleware::{self,Next},response::{IntoResponse,Response},routing::get};
use serde::{Deserialize,Serialize};
use utoipa::{OpenApi,ToSchema,Modify};
use tower::{ServiceBuilder,limit::GlobalConcurrencyLimitLayer,load_shed::LoadShedLayer};
use axum::{BoxError,error_handling::HandleErrorLayer};
use serde_json::{json,Value};
use std::{collections::HashMap,sync::{Arc,Mutex,LazyLock,atomic::Ordering},time::{Instant,Duration}};
use subtle::ConstantTimeEq;
use whatsapp_rust::prelude::*;
use crate::integrators::Principal;

// Bounded global and per-integration admission; no unbounded request queue.
struct Budget{tokens:f64,at:Instant,burst:f64,rate:f64}
impl Budget{
    fn new(burst:f64,rate:f64)->Self{Self{tokens:burst,at:Instant::now(),burst,rate}}
    fn take(&mut self,now:Instant)->bool{
        self.tokens=(self.tokens+now.saturating_duration_since(self.at).as_secs_f64()*self.rate).min(self.burst);
        self.at=now;
        if self.tokens<1.0{return false}
        self.tokens-=1.0;true
    }
}
struct Admission{global:Budget,clients:HashMap<String,Budget>}
impl Admission{
    fn new()->Self{Self{global:Budget::new(16.0,4.0),clients:HashMap::new()}}
    fn take(&mut self,id:&str,now:Instant)->bool{
        self.clients.retain(|_,b|now.saturating_duration_since(b.at)<Duration::from_secs(60));
        if !self.clients.contains_key(id)&&self.clients.len()>=101{return false}
        let local=self.clients.entry(id.to_owned()).or_insert_with(||Budget::new(10.0,1.0));
        if !local.take(now){return false}
        self.global.take(now)
    }
}
static BUDGET:LazyLock<Mutex<Admission>>=LazyLock::new(||Mutex::new(Admission::new()));
fn admit(id:&str)->bool{BUDGET.lock().ok().is_some_and(|mut b|b.take(id,Instant::now()))}

fn valid_token(token:&str)->bool{
    (32..=512).contains(&token.len())&&token.bytes().all(|b|b.is_ascii_graphic())
}
fn equal(a:&str,b:&str)->bool{bool::from(a.as_bytes().ct_eq(b.as_bytes()))}
fn configured_token(s:&App)->Option<String>{
    let token=std::env::var("V15_REST_TOKEN").ok()?;
    if !valid_token(&token)||equal(&token,&s.token)||equal(&token,&s.mcp_token)
        ||std::env::var("V12_CLIENT_TOKEN").ok().is_some_and(|v|equal(&token,&v)){
        return None
    }
    Some(token)
}
pub(crate) fn canonical_chat(raw:&str)->Option<String>{
    let normalized=normalize_recipient(raw).ok()?;
    let jid:Jid=normalized.parse().ok()?;
    let value=jid.to_string();
    (value==normalized).then_some(value)
}
fn allowed_chat(raw:&str,allowlist:&str)->Option<String>{
    let chat=canonical_chat(raw)?;
    // Config entries must already be canonical, no wildcards or implicit aliases.
    allowlist.split(',').map(str::trim).any(|entry|entry==chat.as_str()).then_some(chat)
}
fn authorize_chat(p:&Principal,raw:&str)->Result<String,StatusCode>{
    let chat=canonical_chat(raw).ok_or(StatusCode::FORBIDDEN)?;
    if p.chat(&chat){Ok(chat)}else{Err(StatusCode::FORBIDDEN)}
}
fn scope_for(method:&axum::http::Method,path:&str)->Option<&'static str>{
    match (method.as_str(),path){
        ("GET","/api/v1/status")|("GET","/api/v1/openapi.json")=>Some("status"),
        ("GET","/api/v1/messages")=>Some("messages:read"),
        ("POST","/api/v1/messages")=>Some("messages:send"),
        ("GET","/api/v1/media")=>Some("media:read"),
        ("POST","/api/v1/media")=>Some("media:send"),
        ("GET","/api/v1/webhooks/status")=>Some("webhooks:status"),
        ("GET","/api/v1/usage")=>Some("usage"),
        _=>None,
    }
}
fn utc_day()->i64{chrono::Utc::now().timestamp().div_euclid(86400)}
async fn authorize(s:&Arc<App>,raw:String,scope:&'static str)->Result<Principal,StatusCode>{
    if raw.starts_with("bea_"){
        if std::env::var("V15_REST_INTEGRATORS").as_deref()!=Ok("1"){return Err(StatusCode::UNAUTHORIZED)}
        if equal(&raw,&s.token)||equal(&raw,&s.mcp_token)||std::env::var("V12_CLIENT_TOKEN").ok().is_some_and(|v|equal(&raw,&v)){return Err(StatusCode::UNAUTHORIZED)}
        let root=s.root.clone();
        let p=tokio::task::spawn_blocking(move||crate::integrators::authenticate(&root,&raw,chrono::Utc::now().timestamp())).await
            .map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.ok_or(StatusCode::UNAUTHORIZED)?;
        if !p.allows(scope){return Err(StatusCode::FORBIDDEN)}
        if !admit(&p.id){return Err(StatusCode::TOO_MANY_REQUESTS)}
        // Usage remains readable after the daily quota is exhausted; it is not billed.
        if scope=="usage"{return Ok(p)}
        let st=s.store.clone();let meter=p.clone();
        if !tokio::task::spawn_blocking(move||crate::integrators::reserve(&st,&meter,scope,utc_day())).await
            .map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?{return Err(StatusCode::TOO_MANY_REQUESTS)}
        return Ok(p)
    }
    let token=configured_token(s).ok_or(StatusCode::UNAUTHORIZED)?;
    if !equal(&raw,&token){return Err(StatusCode::UNAUTHORIZED)}
    if scope=="usage"{return Err(StatusCode::FORBIDDEN)}
    if !admit("legacy"){return Err(StatusCode::TOO_MANY_REQUESTS)}
    let grants=std::env::var("V15_REST_ALLOWED_CHATS").unwrap_or_default().split(',').map(str::trim).filter(|s|!s.is_empty()).map(str::to_owned).collect();
    Ok(Principal{id:"legacy".into(),grants,scopes:vec![scope.into()],daily_limit:0,managed:false})
}
async fn auth(State(s):State<Arc<App>>,mut req:Request,next:Next)->Response{
    let started=Instant::now();
    let enabled=configured_token(&s).is_some()||std::env::var("V15_REST_INTEGRATORS").as_deref()==Ok("1");
    let raw=req.headers().get(header::AUTHORIZATION).and_then(|v|v.to_str().ok())
        .and_then(|v|v.strip_prefix("Bearer ")).filter(|v|valid_token(v)).map(str::to_owned);
    let response=if !enabled{StatusCode::NOT_FOUND.into_response()}
    else if let (Some(raw),Some(scope))=(raw,scope_for(req.method(),req.uri().path())){
        match authorize(&s,raw,scope).await{
            Ok(p)=>{req.extensions_mut().insert(p);next.run(req).await},
            Err(e)=>e.into_response()
        }
    }else{StatusCode::UNAUTHORIZED.into_response()};
    let mut response=api_error(response);
    crate::profiling::record_rest(response.status().as_u16(),started.elapsed());
    response.headers_mut().insert(header::CACHE_CONTROL,HeaderValue::from_static("no-store"));
    response
}
// Never expose raw extractor errors or provider/SQL diagnostics through the REST contract.
fn api_error(response:Response)->Response{
    let status=response.status();
    if !status.is_client_error()&&!status.is_server_error(){return response}
    let code=match status.as_u16(){
        400|422=>"invalid_request",401=>"invalid_credentials",403=>"forbidden",404=>"not_found",
        408=>"request_timeout",409=>"request_conflict",413=>"payload_too_large",415=>"unsupported_media_type",
        429=>"quota_or_capacity",502=>"upstream_failure",503=>"unavailable",_=>"internal_error"
    };
    (status,Json(json!({"error":{"code":code,"status":status.as_u16(),"retry_write_automatically":false}}))).into_response()
}
#[derive(Serialize,ToSchema)]
struct StatusResponse{api_version:&'static str,connected:bool,client_running:bool,send_configured:bool,session_count:u8}
#[utoipa::path(get,path="/api/v1/status",responses((status=200,description="Connectivity and configured send capability; pause and connection gates still apply",body=StatusResponse),(status=401,description="Invalid token"),(status=404,description="REST disabled"),(status=429,description="Capacity exceeded")),security(("bearerAuth"=[])))]
async fn status(State(s):State<Arc<App>>)->Json<StatusResponse>{
    Json(StatusResponse{api_version:"1",connected:s.connected.load(Ordering::Acquire),
        client_running:s.client_running.load(Ordering::Acquire),
        send_configured:s.writes&&std::env::var("V15_REST_ALLOW_SEND").as_deref()==Ok("1"),session_count:1})
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadMessages{chat:String,limit:Option<i32>}
#[derive(ToSchema)]
#[allow(dead_code)]
struct MessagesResponse{messages:Vec<crate::store::Message>,history_complete:bool}
#[utoipa::path(get,path="/api/v1/messages",params(("chat"=String,Query,description="Exact authorized chat"),("limit"=Option<i32>,Query,description="1–100, default 30")),responses((status=200,description="Recent messages, not complete history",body=MessagesResponse),(status=400,description="Invalid query"),(status=401,description="Invalid token"),(status=403,description="Chat not granted"),(status=404,description="REST disabled"),(status=429,description="Capacity exceeded"),(status=500,description="Store unavailable")),security(("bearerAuth"=[])))]
async fn messages(State(s):State<Arc<App>>,Extension(p):Extension<Principal>,Query(q):Query<ReadMessages>)->Result<Json<Value>,StatusCode>{
    let chat=authorize_chat(&p,&q.chat)?;
    let limit=q.limit.unwrap_or(30);
    if !(1..=100).contains(&limit){return Err(StatusCode::BAD_REQUEST)}
    recent(State(s),Query(Recent{chat,limit:Some(limit)})).await
}
#[derive(Deserialize,ToSchema)]
#[serde(deny_unknown_fields)]
struct TextMessage{
    #[schema(max_length=128)] recipient:String,
    #[schema(min_length=1,max_length=5000)] text:String,
    #[schema(min_length=16,max_length=100,pattern="^[A-Za-z0-9_-]+$")] request_id:String
}
fn scoped_request_id(p:&Principal,raw:&str)->Option<String>{
    if !(16..=100).contains(&raw.len())||!raw.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_'){return None}
    Some(if p.managed{format!("rest-v1-{}-{raw}",p.id)}else{format!("rest-v1-{raw}")})
}
#[utoipa::path(post,path="/api/v1/messages",request_body=TextMessage,responses((status=200,description="Dispatch journal result; accepted does not prove delivery, never retry uncertain delivery",body=Object),(status=400,description="Invalid message"),(status=401,description="Invalid token"),(status=403,description="Write gate or chat grant denied"),(status=404,description="REST disabled"),(status=409,description="Request ID conflict"),(status=413,description="Body too large"),(status=415,description="Unsupported content type"),(status=422,description="Invalid JSON fields"),(status=429,description="Capacity exceeded"),(status=500,description="Internal error"),(status=503,description="Disconnected")),security(("bearerAuth"=[])))]
async fn send_text(State(s):State<Arc<App>>,Extension(p):Extension<Principal>,Json(q):Json<TextMessage>)->Result<Json<Value>,StatusCode>{
    if std::env::var("V15_REST_ALLOW_SEND").as_deref()!=Ok("1"){return Err(StatusCode::FORBIDDEN)}
    let recipient=authorize_chat(&p,&q.recipient)?;
    let request_id=scoped_request_id(&p,&q.request_id).ok_or(StatusCode::BAD_REQUEST)?;
    // Reuse the existing write gate, persistent dispatch journal, fingerprint and
    // unknown-delivery policy. Never automatically retry an ambiguous send.
    send(State(s),Json(Send{request_id,recipient,text:q.text,mentioned_jids:None,quoted_message_id:None})).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadMedia{chat:String,message_id:String}
static MEDIA_SLOTS:LazyLock<Arc<tokio::sync::Semaphore>>=LazyLock::new(||Arc::new(tokio::sync::Semaphore::new(2)));
#[utoipa::path(get,path="/api/v1/media",params(("chat"=String,Query,description="Exact authorized chat"),("message_id"=String,Query,description="Stored message ID")),responses((status=200,description="Authenticated binary attachment; no base64",body=String,content_type="application/octet-stream"),(status=400,description="Invalid message ID"),(status=401,description="Invalid token"),(status=403,description="Media access disabled or chat denied"),(status=404,description="REST disabled"),(status=429,description="Capacity exceeded"),(status=502,description="Media unavailable or integrity checks failed"),(status=503,description="Disconnected")),security(("bearerAuth"=[])))]
async fn download_media(State(s):State<Arc<App>>,Extension(p):Extension<Principal>,Query(q):Query<ReadMedia>)->Result<Response,StatusCode>{
    use futures_util::StreamExt;
    if std::env::var("V15_REST_ALLOW_MEDIA").as_deref()!=Ok("1"){return Err(StatusCode::FORBIDDEN)}
    let chat=authorize_chat(&p,&q.chat)?;
    if q.message_id.is_empty()||q.message_id.len()>256||q.message_id.chars().any(char::is_control){return Err(StatusCode::BAD_REQUEST)}
    if !s.connected.load(Ordering::Acquire){return Err(StatusCode::SERVICE_UNAVAILABLE)}
    let permit=MEDIA_SLOTS.clone().try_acquire_owned().map_err(|_|StatusCode::TOO_MANY_REQUESTS)?;
    let (file,len)=crate::media::download_file(&s,chat,q.message_id).await.map_err(|_|StatusCode::BAD_GATEWAY)?;
    // Keep the separate media permit until the entire body is consumed or dropped.
    let stream=tokio_util::io::ReaderStream::with_capacity(tokio::fs::File::from_std(file),64*1024)
        .map(move|chunk|{let _=&permit;chunk});
    Response::builder().header(header::CONTENT_TYPE,"application/octet-stream")
        .header(header::CONTENT_DISPOSITION,"attachment")
        .header(header::CONTENT_LENGTH,len.to_string())
        .header("x-content-type-options","nosniff")
        .body(axum::body::Body::from_stream(stream)).map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendDocument{recipient:String,filename:String,request_id:String}
#[utoipa::path(post,path="/api/v1/media",params(("recipient"=String,Query,description="Exact authorized chat"),("filename"=String,Query,description="Document filename"),("request_id"=String,Query,description="Unique idempotency ID")),request_body(content=String,content_type="application/octet-stream"),responses((status=200,description="Document dispatch result, not proof of delivery",body=Object),(status=400,description="Invalid input"),(status=401,description="Invalid token"),(status=403,description="Not authorized or writes paused"),(status=404,description="REST disabled"),(status=408,description="Upload timed out"),(status=413,description="Maximum 5000000 bytes"),(status=415,description="Expected application/octet-stream"),(status=429,description="Capacity exceeded"),(status=500,description="Local staging failed"),(status=502,description="Document operation failed; reconcile before retry"),(status=503,description="Disconnected")),security(("bearerAuth"=[])))]
async fn send_document(State(s):State<Arc<App>>,Extension(p):Extension<Principal>,Query(q):Query<SendDocument>,headers:axum::http::HeaderMap,body:axum::body::Body)->Result<Json<Value>,StatusCode>{
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    if std::env::var("V15_REST_ALLOW_SEND").as_deref()!=Ok("1")||std::env::var("V15_REST_ALLOW_MEDIA_SEND").as_deref()!=Ok("1"){return Err(StatusCode::FORBIDDEN)}
    super::allow_write(&s)?;
    let chat=authorize_chat(&p,&q.recipient)?;
    let name=crate::media::filename(&q.filename).map_err(|_|StatusCode::BAD_REQUEST)?;
    let id=scoped_request_id(&p,&q.request_id).ok_or(StatusCode::BAD_REQUEST)?;
    if headers.get(header::CONTENT_TYPE).and_then(|v|v.to_str().ok())!=Some("application/octet-stream"){return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE)}
    let permit=MEDIA_SLOTS.clone().try_acquire_owned().map_err(|_|StatusCode::TOO_MANY_REQUESTS)?;
    let root=s.root.clone();
    let file=tokio::task::spawn_blocking(move||tempfile::tempfile_in(root)).await
        .map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    let file=tokio::time::timeout(std::time::Duration::from_secs(30),async move{
        let mut file=tokio::fs::File::from_std(file);
        let mut stream=body.into_data_stream();let mut size=0usize;
        while let Some(chunk)=stream.next().await{
            let chunk=chunk.map_err(|_|StatusCode::BAD_REQUEST)?;
            size=size.checked_add(chunk.len()).ok_or(StatusCode::PAYLOAD_TOO_LARGE)?;
            if size>5_000_000{return Err(StatusCode::PAYLOAD_TOO_LARGE)}
            file.write_all(&chunk).await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
        }
        if size==0{return Err(StatusCode::BAD_REQUEST)}
        file.flush().await.map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
        Ok::<_,StatusCode>(file.into_std().await)
    }).await.map_err(|_|StatusCode::REQUEST_TIMEOUT)??;
    crate::media::send_document_file(s,chat,name,id,file,permit).await.map(Json).map_err(|_|StatusCode::BAD_GATEWAY)
}
#[utoipa::path(get,path="/api/v1/webhooks/status",responses((status=200,description="Own integration outbox counts for managed keys, aggregate owner-only counters otherwise",body=Object),(status=401,description="Invalid token"),(status=404,description="REST disabled"),(status=429,description="Capacity exceeded"),(status=500,description="Store unavailable")),security(("bearerAuth"=[])))]
async fn webhook_status(State(s):State<Arc<App>>,Extension(p):Extension<Principal>)->Result<Json<Value>,StatusCode>{
    let st=s.store.clone();
    tokio::task::spawn_blocking(move||if p.managed{crate::webhook::integrator_status(&st,&p.id)}else{crate::webhook::status(&st)}).await
        .map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.map(Json).map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)
}
#[utoipa::path(get,path="/api/v1/usage",responses((status=200,description="Own UTC-day admitted request counts, not a billing invoice",body=Object),(status=401,description="Invalid token"),(status=403,description="Scope denied"),(status=404,description="REST disabled"),(status=429,description="Quota exceeded")),security(("bearerAuth"=[])))]
async fn usage(State(s):State<Arc<App>>,Extension(p):Extension<Principal>)->Result<Json<Value>,StatusCode>{
    if !p.managed{return Err(StatusCode::FORBIDDEN)}
    let st=s.store.clone();
    tokio::task::spawn_blocking(move||crate::integrators::usage(&st,&p,utc_day())).await
        .map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?.map(Json).map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)
}
struct Security;
impl Modify for Security{
    fn modify(&self,api:&mut utoipa::openapi::OpenApi){
        use utoipa::openapi::security::{SecurityScheme,HttpAuthScheme,HttpBuilder};
        api.components.get_or_insert_with(Default::default).add_security_scheme("bearerAuth",SecurityScheme::Http(HttpBuilder::new().scheme(HttpAuthScheme::Bearer).build()));
    }
}
#[derive(OpenApi)]
#[openapi(info(title="Bea Gateway REST API",version="1.0.0-alpha.3"),paths(status,messages,send_text,download_media,send_document,webhook_status,usage,openapi),components(schemas(StatusResponse,MessagesResponse,crate::store::Message,TextMessage)),modifiers(&Security))]
struct ApiDoc;
#[utoipa::path(get,path="/api/v1/openapi.json",responses((status=200,description="Generated OpenAPI 3.1 document",body=Object),(status=401,description="Invalid token"),(status=404,description="REST disabled"),(status=429,description="Capacity exceeded")),security(("bearerAuth"=[])))]
async fn openapi()->Json<utoipa::openapi::OpenApi>{Json(ApiDoc::openapi())}
pub(super) fn routes(s:Arc<App>)->Router{
    Router::new().route("/api/v1/status",get(status))
        .route("/api/v1/messages",get(messages).post(send_text))
        .route("/api/v1/media",get(download_media).post(send_document))
        .route("/api/v1/webhooks/status",get(webhook_status))
        .route("/api/v1/usage",get(usage))
        .route("/api/v1/openapi.json",get(openapi))
        .layer(DefaultBodyLimit::max(32*1024))
        .layer(middleware::from_fn_with_state(s.clone(),auth))
        .layer(ServiceBuilder::new().layer(HandleErrorLayer::new(|_:BoxError|async{let mut r=api_error(StatusCode::TOO_MANY_REQUESTS.into_response());r.headers_mut().insert(header::CACHE_CONTROL,HeaderValue::from_static("no-store"));r})).layer(LoadShedLayer::new()).layer(GlobalConcurrencyLimitLayer::new(4)))
        .with_state(s)
}

#[cfg(test)]mod tests{
    use super::*;
    #[test]fn openapi_contract_contains_routes(){
        let v=serde_json::to_value(ApiDoc::openapi()).unwrap();
        assert!(v["openapi"].as_str().unwrap_or("").starts_with("3.1."));
        for (path,method) in [("/api/v1/status","get"),("/api/v1/messages","get"),("/api/v1/messages","post"),("/api/v1/openapi.json","get"),("/api/v1/media","get"),("/api/v1/media","post"),("/api/v1/webhooks/status","get"),("/api/v1/usage","get")]{
            assert!(v["paths"][path][method].is_object());
        }
        assert_eq!(v["components"]["securitySchemes"]["bearerAuth"]["scheme"],"bearer");
    }
    #[test]fn budget_refills_without_queueing(){
        let mut b=Budget::new(10.0,1.0);let now=b.at;
        for _ in 0..10{assert!(b.take(now));}
        assert!(!b.take(now));
        assert!(b.take(now+std::time::Duration::from_secs(1)));
        assert!(!b.take(now+std::time::Duration::from_secs(1)));
    }
    #[test]fn per_client_and_global_budgets_are_bounded(){
        let mut a=Admission::new();let now=a.global.at;
        for _ in 0..10{assert!(a.take("a",now));}
        assert!(!a.take("a",now));
        for _ in 0..6{assert!(a.take("b",now));}
        assert!(!a.take("b",now));
        assert!(a.take("c",now+Duration::from_secs(1)));
    }
    #[test]fn route_scope_is_exact(){
        use axum::http::Method;
        assert_eq!(scope_for(&Method::GET,"/api/v1/messages"),Some("messages:read"));
        assert_eq!(scope_for(&Method::POST,"/api/v1/messages"),Some("messages:send"));
        assert_eq!(scope_for(&Method::GET,"/mcp"),None);
        assert_eq!(scope_for(&Method::DELETE,"/api/v1/messages"),None);
    }
    #[test]fn token_validation(){
        assert!(!valid_token("short"));
        assert!(!valid_token(&" ".repeat(32)));
        assert!(valid_token(&"a".repeat(32)));
        assert!(!valid_token(&"a".repeat(513)));
    }
    #[test]fn exact_chat_grants(){
        let list="123@s.whatsapp.net, 456@g.us";
        assert_eq!(allowed_chat("123",list).as_deref(),Some("123@s.whatsapp.net"));
        assert!(allowed_chat("456@g.us",list).is_some());
        assert!(allowed_chat("123@lid",list).is_none());
        assert!(allowed_chat("123","*").is_none());
        assert!(allowed_chat("123","").is_none());
    }
    #[test]fn request_ids_are_bounded_and_namespaced(){
        let mut p=Principal{id:"legacy".into(),grants:vec![],scopes:vec![],daily_limit:0,managed:false};
        assert_eq!(scoped_request_id(&p,"1234567890123456").as_deref(),Some("rest-v1-1234567890123456"));
        assert!(scoped_request_id(&p,"short").is_none());
        assert!(scoped_request_id(&p,&"a".repeat(101)).is_none());
        assert!(scoped_request_id(&p,"123456789012345/").is_none());
        p.managed=true;p.id="a".repeat(16);
        let id=scoped_request_id(&p,&"b".repeat(100)).unwrap();
        assert!(super::super::valid_id(&id));
        p.id="c".repeat(16);assert_ne!(scoped_request_id(&p,&"b".repeat(100)).unwrap(),id);
    }
    #[test]fn strict_send_contract(){
        assert!(serde_json::from_value::<TextMessage>(json!({"recipient":"123","text":"hello","request_id":"1234567890123456"})).is_ok());
        assert!(serde_json::from_value::<TextMessage>(json!({"recipient":"123","text":"hello","request_id":"1234567890123456","mentioned_jids":[]})).is_err());
    }
}
