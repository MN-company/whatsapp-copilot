//! Recurring per-chat automation windows. Interpret instants in the selected
//! IANA timezone; never infer offsets from a server's local clock.
use chrono::{DateTime,Utc,Datelike,Timelike};
use chrono_tz::Tz;
use serde_json::Value;

struct Window{start:u32,end:u32,zone:Tz,days:u8}
fn minute(s:&str)->Option<u32>{
    if s.len()!=5||s.as_bytes()[2]!=b':'||!s.bytes().enumerate().all(|(i,b)|i==2||b.is_ascii_digit()){return None}
    let h=s[..2].parse::<u32>().ok()?;let m=s[3..].parse::<u32>().ok()?;
    (h<24&&m<60).then_some(h*60+m)
}
fn parse(v:&Value)->Option<Window>{
    let obj=v.as_object()?;
    if obj.len()!=4{return None}
    let start=minute(v["start"].as_str()?)?;let end=minute(v["end"].as_str()?)?;
    if start==end{return None}
    let zone=v["timezone"].as_str()?.parse::<Tz>().ok()?;
    let days=v["days"].as_array()?;
    if days.is_empty()||days.len()>7{return None}
    let mut mask=0u8;
    for d in days{let n=d.as_u64()?;if !(1..=7).contains(&n){return None}let bit=1u8<<(n-1);if mask&bit!=0{return None}mask|=bit;}
    Some(Window{start,end,zone,days:mask})
}
pub fn valid(v:&Value)->bool{v.is_null()||parse(v).is_some()}
pub fn allows(v:&Value,at_ms:i64)->bool{
    if v.is_null(){return true}
    let Some(w)=parse(v) else{return false};
    let Some(utc)=DateTime::<Utc>::from_timestamp_millis(at_ms) else{return false};
    let local=utc.with_timezone(&w.zone);
    let minutes=local.hour()*60+local.minute();
    let day=local.weekday().num_days_from_monday();
    if w.start<w.end{
        (w.days&(1<<day))!=0&&minutes>=w.start&&minutes<w.end
    }else if minutes>=w.start{
        (w.days&(1<<day))!=0
    }else if minutes<w.end{
        (w.days&(1<<((day+6)%7)))!=0
    }else{false}
}
#[cfg(test)]mod tests{
    use super::*;use serde_json::json;
    fn at(s:&str)->i64{DateTime::parse_from_rfc3339(s).unwrap().timestamp_millis()}
    #[test]fn local_time_and_exclusive_end(){
        let w=json!({"start":"09:00","end":"17:00","timezone":"Europe/Rome","days":[1,2,3,4,5]});
        assert!(allows(&w,at("2026-12-01T08:00:00Z")));
        assert!(!allows(&w,at("2026-12-01T16:00:00Z")));
        assert!(allows(&w,at("2026-07-01T07:00:00Z")));
        assert!(!allows(&w,at("2026-12-05T10:00:00Z")));
    }
    #[test]fn overnight_belongs_to_start_day(){
        let w=json!({"start":"22:00","end":"02:00","timezone":"UTC","days":[1]});
        assert!(allows(&w,at("2026-11-30T23:00:00Z")));
        assert!(allows(&w,at("2026-12-01T01:59:00Z")));
        assert!(!allows(&w,at("2026-12-01T02:00:00Z")));
        assert!(!allows(&w,at("2026-12-01T23:00:00Z")));
    }
    #[test]fn invalid_fails_closed(){
        for w in [json!({"start":"24:00","end":"09:00","timezone":"UTC","days":[1]}),json!({"start":"09:00","end":"09:00","timezone":"UTC","days":[1]}),json!({"start":"09:00","end":"10:00","timezone":"bogus","days":[1]}),json!({"start":"09:00","end":"10:00","timezone":"UTC","days":[1,1]})]{assert!(!valid(&w));assert!(!allows(&w,0));}
        assert!(allows(&Value::Null,0));
    }
}
