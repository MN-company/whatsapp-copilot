//! Public page contains no session data. Every account endpoint needs a bearer token.
use super::{App,ApiResult};
use axum::{Router,extract::State,response::{Html,IntoResponse,Response},routing::get,http::{StatusCode,header}};
use std::{sync::Arc,time::Instant};
use qrcode::{QrCode,render::svg};

pub async fn qr_svg(State(s):State<Arc<App>>)->ApiResult<Response>{
    let q=s.qr.lock().map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    let (text,until)=q.as_ref().filter(|(_,t)|*t>Instant::now()).ok_or(StatusCode::NOT_FOUND)?;
    let _=until;
    let code=QrCode::new(text.as_bytes()).map_err(|_|StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok(([(header::CONTENT_TYPE,"image/svg+xml"),(header::CACHE_CONTROL,"no-store"),(header::CONTENT_SECURITY_POLICY,"default-src 'none'")],code.render::<svg::Color>().min_dimensions(320,320).build()).into_response())
}
async fn home()->Response {
    ([(header::CACHE_CONTROL,"no-store"),(header::CONTENT_SECURITY_POLICY,"default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src blob:; base-uri 'none'; frame-ancestors 'none'; form-action 'none'"),(header::X_CONTENT_TYPE_OPTIONS,"nosniff"),(header::REFERRER_POLICY,"no-referrer")],Html(include_str!("../operator/index.html"))).into_response()
}
async fn script()->Response{ ([(header::CONTENT_TYPE,"application/javascript"),(header::CACHE_CONTROL,"no-store")],include_str!("../operator/operator.js")).into_response() }
async fn style()->Response{ ([(header::CONTENT_TYPE,"text/css"),(header::CACHE_CONTROL,"no-store")],include_str!("../operator/operator.css")).into_response() }
pub fn public_routes()->Router{Router::new().route("/",get(home)).route("/operator.js",get(script)).route("/operator.css",get(style)).route("/healthz",get(||async{"ok"}))}
