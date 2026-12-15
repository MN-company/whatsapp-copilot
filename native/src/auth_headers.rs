//! Strict, shared HTTP authentication header parsing. Ambiguous credentials fail closed.
use axum::http::{HeaderMap,header};

pub(crate) fn bearer(headers:&HeaderMap)->Option<&str>{
    let mut values=headers.get_all(header::AUTHORIZATION).iter();
    let value=values.next()?.to_str().ok()?;
    if values.next().is_some(){return None}
    let token=value.strip_prefix("Bearer ")?;
    if token.is_empty()||token.len()>4096||!token.bytes().all(|b|b.is_ascii_graphic()&&b!=b','){return None}
    Some(token)
}

pub(crate) fn origin_matches(headers:&HeaderMap,expected:&str,required:bool)->bool{
    let mut values=headers.get_all(header::ORIGIN).iter();
    match values.next(){
        None=>!required,
        Some(value)=>values.next().is_none()&&value.to_str().ok()==Some(expected),
    }
}

pub(crate) fn named_cookie<'a>(headers:&'a HeaderMap,name:&str)->Option<&'a str>{
    let mut found=None;
    for raw in headers.get_all(header::COOKIE).iter(){
        for piece in raw.to_str().ok()?.split(';'){
            let Some((key,value))=piece.trim().split_once('=')else{continue};
            if key==name{
                if found.is_some()||value.is_empty(){return None}
                found=Some(value);
            }
        }
    }
    found
}

#[cfg(test)]
mod tests{
    use super::*;
    use axum::http::HeaderValue;
    #[test]fn ambiguous_authorization_is_denied(){
        let mut h=HeaderMap::new();
        h.insert(header::AUTHORIZATION,HeaderValue::from_static("Bearer fixture-token"));
        assert_eq!(bearer(&h),Some("fixture-token"));
        h.append(header::AUTHORIZATION,HeaderValue::from_static("Bearer other-token"));
        assert_eq!(bearer(&h),None);
        h.insert(header::AUTHORIZATION,HeaderValue::from_static("Bearer one,Bearer two"));
        assert_eq!(bearer(&h),None);
        h.insert(header::AUTHORIZATION,HeaderValue::from_static("Bearer "));
        assert_eq!(bearer(&h),None);
    }
    #[test]fn origin_and_device_cookie_fail_closed(){
        let mut h=HeaderMap::new();
        assert!(origin_matches(&h,"https://owner.example",false));
        assert!(!origin_matches(&h,"https://owner.example",true));
        h.insert(header::ORIGIN,HeaderValue::from_static("https://owner.example"));
        assert!(origin_matches(&h,"https://owner.example",true));
        h.append(header::ORIGIN,HeaderValue::from_static("https://other.example"));
        assert!(!origin_matches(&h,"https://owner.example",false));
        h.insert(header::COOKIE,HeaderValue::from_static("device=fixture; other=ok"));
        assert_eq!(named_cookie(&h,"device"),Some("fixture"));
        h.append(header::COOKIE,HeaderValue::from_static("device=second"));
        assert_eq!(named_cookie(&h,"device"),None);
        h.insert(header::COOKIE,HeaderValue::from_static("device=fixture; device=fixture"));
        assert_eq!(named_cookie(&h,"device"),None);
    }
}
