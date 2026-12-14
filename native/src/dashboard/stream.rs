//! Authenticated dashboard invalidations. Only topic and sequence are streamed.
use super::{App,Arc,HeaderMap,State,Response,StatusCode,header,IntoResponse,json,cookie,key,response};
#[derive(serde::Deserialize)]pub(super) struct StreamQuery{origin:String}
static STREAM_LIMIT:std::sync::LazyLock<Arc<tokio::sync::Semaphore>>=std::sync::LazyLock::new(||Arc::new(tokio::sync::Semaphore::new(16)));
pub(super) async fn stream_events(State(s):State<Arc<App>>,axum::extract::Query(q):axum::extract::Query<StreamQuery>,h:HeaderMap)->Response{
    use axum::response::sse::{Sse,Event,KeepAlive};
    use std::{convert::Infallible,time::{Duration,Instant}};
    let origin=q.origin;let token=cookie(&h).map(str::to_owned);
    let allowed=std::env::var("DASHBOARD_ORIGIN").ok().is_some_and(|v|v.split(',').map(str::trim).any(|x|!x.is_empty()&&x==origin));
    let fetch_site=h.get("sec-fetch-site").and_then(|v|v.to_str().ok());
    if !allowed||fetch_site.is_some_and(|v|v!="same-origin"&&v!="none")||!key(&s).and_then(|k|s.store.dashboard_valid(&origin,&k,token.as_deref())).unwrap_or(false){return response(StatusCode::UNAUTHORIZED,json!({"error":"Accesso richiesto"}))}
    let Ok(permit)=STREAM_LIMIT.clone().try_acquire_owned()else{return response(StatusCode::TOO_MANY_REQUESTS,json!({"error":"Troppe connessioni"}))};
    let rx=crate::events::subscribe();
    let stream=futures_util::stream::unfold((s,origin,token,rx,permit,true,Instant::now()),|(s,origin,token,mut rx,permit,first,mut checked)|async move{
        if first{return Some((Ok::<_,Infallible>(Event::default().event("invalidate").data("snapshot").id(crate::events::seq().to_string())),(s,origin,token,rx,permit,false,checked)))}
        if checked.elapsed()>=Duration::from_secs(10){if !key(&s).and_then(|k|s.store.dashboard_valid(&origin,&k,token.as_deref())).unwrap_or(false){return None}checked=Instant::now();}
        let event=match tokio::time::timeout(Duration::from_secs(10),rx.recv()).await{
            Ok(Ok((seq,topic)))=>Event::default().event("invalidate").data(topic).id(seq.to_string()),
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_)))=>Event::default().event("invalidate").data("snapshot").id(crate::events::seq().to_string()),
            Ok(Err(_))=>return None,
            Err(_)=>Event::default().comment("heartbeat")
        };
        Some((Ok(event),(s,origin,token,rx,permit,false,checked)))
    });
    let mut r=Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15))).into_response();r.headers_mut().insert(header::CACHE_CONTROL,header::HeaderValue::from_static("private, no-store"));r.headers_mut().insert("x-accel-buffering",header::HeaderValue::from_static("no"));r
}
