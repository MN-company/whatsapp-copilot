//! Server-side alpha REST SDK. No automatic retries or redirects.
use reqwest::{Client,RequestBuilder,Response,Url};
use serde_json::{Value,json};
use std::{time::Duration,fmt};
pub type Result<T>=std::result::Result<T,Box<dyn std::error::Error+Send+Sync>>;
#[derive(Debug)]
pub struct ApiError{pub status:u16}
impl fmt::Display for ApiError{
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{write!(f,"Bea HTTP {}; reconcile writes before retry",self.status)}
}
impl std::error::Error for ApiError{}
fn validate_status(status:reqwest::StatusCode)->Result<()>{
    if status.is_success(){Ok(())}else{Err(ApiError{status:status.as_u16()}.into())}
}

pub struct BeaClient{base:Url,token:String,http:Client}
impl BeaClient{
    pub fn new(base:&str,token:String)->Result<Self>{
        let base=Url::parse(base)?;
        if base.scheme()!="https"||base.host_str().is_none()||!base.username().is_empty()||base.password().is_some()||base.query().is_some()||base.fragment().is_some()||base.path()!="/"||token.is_empty()||!token.bytes().all(|b|b.is_ascii_graphic()){
            return Err("invalid HTTPS origin or token".into())
        }
        let http=Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(100)).build()?;
        Ok(Self{base,token,http})
    }
    fn request(&self,method:reqwest::Method,path:&str)->RequestBuilder{
        let url=self.base.join(&format!("/api/v1/{path}")).expect("fixed path");
        self.http.request(method,url).bearer_auth(&self.token)
    }
    async fn checked(req:RequestBuilder)->Result<Response>{
        let response=req.send().await.map_err(reqwest::Error::without_url)?;
        validate_status(response.status())?;Ok(response)
    }
    pub async fn status(&self)->Result<Value>{Self::checked(self.request(reqwest::Method::GET,"status")).await?.json().await.map_err(|e|Box::new(e.without_url()) as Box<dyn std::error::Error+Send+Sync>)}
    pub async fn messages(&self,chat:&str,limit:u32)->Result<Value>{
        Self::checked(self.request(reqwest::Method::GET,"messages").query(&[("chat",chat),("limit",&limit.to_string())])).await?.json().await.map_err(|e|Box::new(e.without_url()) as Box<dyn std::error::Error+Send+Sync>)
    }
    pub async fn send_text(&self,recipient:&str,text:&str,request_id:&str)->Result<Value>{
        Self::checked(self.request(reqwest::Method::POST,"messages").json(&json!({"recipient":recipient,"text":text,"request_id":request_id}))).await?.json().await.map_err(|e|Box::new(e.without_url()) as Box<dyn std::error::Error+Send+Sync>)
    }
    /// Consume response chunks, not a fully buffered attachment.
    pub async fn download(&self,chat:&str,message_id:&str)->Result<Response>{
        Self::checked(self.request(reqwest::Method::GET,"media").query(&[("chat",chat),("message_id",message_id)])).await
    }
    /// Pass a streaming reqwest Body for bounded-memory uploads.
    pub async fn send_document(&self,recipient:&str,filename:&str,request_id:&str,body:reqwest::Body)->Result<Value>{
        Self::checked(self.request(reqwest::Method::POST,"media").query(&[("recipient",recipient),("filename",filename),("request_id",request_id)]).header("content-type","application/octet-stream").body(body)).await?.json().await.map_err(|e|Box::new(e.without_url()) as Box<dyn std::error::Error+Send+Sync>)
    }
    pub async fn webhook_status(&self)->Result<Value>{Self::checked(self.request(reqwest::Method::GET,"webhooks/status")).await?.json().await.map_err(|e|Box::new(e.without_url()) as Box<dyn std::error::Error+Send+Sync>)}
    pub async fn usage(&self)->Result<Value>{Self::checked(self.request(reqwest::Method::GET,"usage")).await?.json().await.map_err(|e|Box::new(e.without_url()) as Box<dyn std::error::Error+Send+Sync>)}
    pub async fn openapi(&self)->Result<Value>{Self::checked(self.request(reqwest::Method::GET,"openapi.json")).await?.json().await.map_err(|e|Box::new(e.without_url()) as Box<dyn std::error::Error+Send+Sync>)}
}

#[cfg(test)]mod tests{
    use super::*;
    #[test]fn non_success_includes_redirect(){
        assert!(validate_status(reqwest::StatusCode::OK).is_ok());
        for status in [reqwest::StatusCode::FOUND,reqwest::StatusCode::TOO_MANY_REQUESTS,reqwest::StatusCode::SERVICE_UNAVAILABLE]{
            let error=validate_status(status).unwrap_err();
            assert_eq!(error.downcast_ref::<ApiError>().unwrap().status,status.as_u16());
        }
    }
    #[test]fn unsafe_origin_and_token_are_rejected(){
        for base in ["http://example.test","https://user:pass@example.test","https://example.test/path","https://example.test/?q=1"]{
            assert!(BeaClient::new(base,"fixture".into()).is_err());
        }
        assert!(BeaClient::new("https://example.test","fixture\nsecret".into()).is_err());
    }
}
