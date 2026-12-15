//! Read-only Apple CardDAV. Credentials stay in the service environment.
use crate::{App,store::Store};
use anyhow::{Result,Context,ensure,bail};
use serde_json::{Value,json};
use reqwest::{Client,Url,Method,header};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection,SqliteConnection};use diesel::sql_types::Text;
use std::{sync::{Arc,atomic::{AtomicBool,Ordering}},time::Duration,collections::{BTreeMap,BTreeSet}};
const DAV:&str="DAV:";
const CARD:&str="urn:ietf:params:xml:ns:carddav";
const MAX:usize=8*1024*1024;
static RUNNING:AtomicBool=AtomicBool::new(false);
struct Guard;impl Drop for Guard{fn drop(&mut self){RUNNING.store(false,Ordering::Release)}}
fn configured()->bool{crate::credentials::pair("ICLOUD_CONTACTS").is_ok_and(|(u,p)|!u.trim().is_empty()&&!p.trim().is_empty())}
fn safe(base:&Url,href:&str)->Result<Url>{
    ensure!(href.len()<=2048,"location limit");let u=base.join(href)?;let h=u.host_str().context("missing host")?;
    let apple=h=="contacts.icloud.com"||h.strip_suffix("-contacts.icloud.com").and_then(|v|v.strip_prefix('p')).is_some_and(|v|!v.is_empty()&&v.bytes().all(|b|b.is_ascii_digit()));
    ensure!(apple&&u.scheme()=="https"&&u.port_or_known_default()==Some(443)&&u.username().is_empty()&&u.password().is_none()&&u.query().is_none()&&u.fragment().is_none(),"unexpected CardDAV host");Ok(u)
}
fn parse_xml(body:&str)->Result<roxmltree::Document<'_>>{let upper=body.to_ascii_uppercase();ensure!(body.len()<=MAX&&!upper.contains("<!DOCTYPE")&&!upper.contains("<!ENTITY")&&!body.contains('\0'),"unsafe XML");let doc=roxmltree::Document::parse(body)?;ensure!(tag(doc.root_element(),DAV,"multistatus"),"invalid CardDAV result");Ok(doc)}
fn tag(n:roxmltree::Node<'_,'_>,ns:&str,name:&str)->bool{n.is_element()&&n.tag_name().namespace()==Some(ns)&&n.tag_name().name()==name}
fn child<'a,'b>(n:roxmltree::Node<'a,'b>,ns:&str,name:&str)->Option<roxmltree::Node<'a,'b>>{n.children().find(|x|tag(*x,ns,name))}
fn props<'a,'b>(n:roxmltree::Node<'a,'b>)->impl Iterator<Item=roxmltree::Node<'a,'b>>{n.children().filter(|x|tag(*x,DAV,"propstat")&&child(*x,DAV,"status").and_then(|v|v.text()).is_some_and(|v|v.split_whitespace().nth(1)==Some("200"))).filter_map(|x|child(x,DAV,"prop")).flat_map(|x|x.children().filter(|x|x.is_element()))}
fn href_property(body:&str,ns:&str,name:&str)->Result<String>{let doc=parse_xml(body)?;let mut set=BTreeSet::new();for row in doc.root_element().children().filter(|x|tag(*x,DAV,"response")){for p in props(row){if tag(p,ns,name){if let Some(h)=child(p,DAV,"href").and_then(|x|x.text()){set.insert(h.to_owned());}}}}ensure!(set.len()==1,"missing or ambiguous CardDAV property");set.into_iter().next().context("missing CardDAV property")}
async fn request(c:&Client,user:&str,password:&str,mut u:Url,method:&str,depth:u8,body:&str)->Result<(Url,String)>{
    ensure!(matches!(method,"PROPFIND"|"REPORT"),"read-only CardDAV");
    for _ in 0..4{
        u=safe(&u,u.as_str())?;
        let mut r=c.request(Method::from_bytes(method.as_bytes())?,u.clone()).basic_auth(user,Some(password)).header("Depth",depth.to_string()).header("Content-Type","application/xml; charset=utf-8").body(body.to_owned()).send().await.map_err(|_|anyhow::anyhow!("CardDAV transport failed"))?;
        if matches!(r.status().as_u16(),301|302|307|308){u=safe(&u,r.headers().get(header::LOCATION).context("missing redirect")?.to_str()?)?;continue}
        ensure!(r.status().as_u16()==207,"CardDAV request rejected ({})",r.status().as_u16());
        let mut bytes=Vec::new();while let Some(chunk)=r.chunk().await?{ensure!(bytes.len()+chunk.len()<=MAX,"CardDAV response limit");bytes.extend_from_slice(&chunk)}
        return Ok((u,String::from_utf8(bytes)?))
    }bail!("CardDAV redirect limit")
}
fn unescape(s:&str)->String{let mut out=String::new();let mut it=s.chars();while let Some(c)=it.next(){if c=='\\'{match it.next(){Some('n'|'N')=>out.push(' '),Some(x)=>out.push(x),None=>{}}}else{out.push(c)}}out.trim().to_owned()}
fn normalized_phone(raw:&str)->Option<String>{
    let s=raw.trim().strip_prefix("tel:").unwrap_or(raw.trim());
    if s.is_empty()||!s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'+'|b' '|b'('|b')'|b'-'|b'.'))||s.matches('+').count()>1||s.contains('+')&&!s.starts_with('+'){return None}
    let mut digits=s.chars().filter(char::is_ascii_digit).collect::<String>();
    if s.starts_with('+'){}else if let Some(v)=digits.strip_prefix("00"){digits=v.to_owned()}else{
        // Explicit default region Italy: retain the leading zero of fixed-line numbers.
        if (9..=10).contains(&digits.len())&&digits.starts_with('3')||(6..=11).contains(&digits.len())&&digits.starts_with('0'){digits=format!("39{digits}")}else{return None}
    }
    ((7..=15).contains(&digits.len())&&!digits.starts_with('0')).then_some(digits)
}
fn card(text:&str)->Vec<Value>{
    if text.len()>128*1024{return vec![]}
    let mut lines:Vec<String>=Vec::new();
    for l in text.lines(){let l=l.trim_end_matches('\r');if l.starts_with([' ','\t']){if let Some(last)=lines.last_mut(){last.push_str(&l[1..]);}}else{lines.push(l.to_owned())}}
    if !lines.iter().any(|s|s.eq_ignore_ascii_case("BEGIN:VCARD"))||!lines.iter().any(|s|s.eq_ignore_ascii_case("END:VCARD")){return vec![]}
    let mut name=String::new();let mut structured=String::new();let mut aliases=BTreeSet::new();let mut phones=BTreeMap::<String,String>::new();
    for line in lines{let Some((p,v))=line.split_once(':')else{continue};let field=p.split(';').next().unwrap_or("").rsplit('.').next().unwrap_or("").to_ascii_uppercase();let upper=p.to_ascii_uppercase();
        if upper.contains("ENCODING=QUOTED-PRINTABLE")||upper.contains("ENCODING=B"){continue}
        match field.as_str(){
            "FN"=>name=unescape(v),
            "N"=>{let parts=v.split(';').map(unescape).collect::<Vec<_>>();structured=[parts.get(1).map(String::as_str).unwrap_or(""),parts.first().map(String::as_str).unwrap_or("")].join(" ").trim().to_owned();}
            "NICKNAME"=>{for a in v.split(',').map(unescape).filter(|a|!a.is_empty()&&a.len()<=120){aliases.insert(a);}}
            "TEL"=>{if let Some(pn)=normalized_phone(v){let label=if upper.contains("CELL"){"cellulare"}else if upper.contains("WORK"){"lavoro"}else if upper.contains("HOME"){"casa"}else{"telefono"};phones.insert(pn,label.into());}}
            _=>{}
        }
    }
    if name.is_empty(){name=structured}
    if name.is_empty()||name.len()>240{return vec![]}
    phones.into_iter().map(|(pn,label)|json!({"jid":format!("{pn}@s.whatsapp.net"),"name":name,"aliases":aliases,"phone_label":label,"source":"icloud_contacts","nickname":null})).collect()
}
async fn fetch()->Result<(Vec<Value>,usize)>{
    let (user,pass)=crate::credentials::pair("ICLOUD_CONTACTS")?;
    let c=Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(12)).build()?;
    let start=Url::parse("https://contacts.icloud.com/")?;
    let (b,r)=request(&c,&user,&pass,start,"PROPFIND",0,r#"<d:propfind xmlns:d="DAV:"><d:prop><d:current-user-principal/></d:prop></d:propfind>"#).await?;
    let principal=safe(&b,&href_property(&r,DAV,"current-user-principal")?)?;
    let (b,r)=request(&c,&user,&pass,principal,"PROPFIND",0,r#"<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:carddav"><d:prop><c:addressbook-home-set/></d:prop></d:propfind>"#).await?;
    let home=safe(&b,&href_property(&r,CARD,"addressbook-home-set")?)?;
    let (b,r)=request(&c,&user,&pass,home,"PROPFIND",1,r#"<d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/></d:prop></d:propfind>"#).await?;
    let books={let doc=parse_xml(&r)?;let mut books=BTreeSet::new();for row in doc.root_element().children().filter(|x|tag(*x,DAV,"response")){
        if props(row).any(|p|tag(p,DAV,"resourcetype")&&child(p,CARD,"addressbook").is_some()){books.insert(safe(&b,child(row,DAV,"href").and_then(|x|x.text()).context("book URL missing")?)?.to_string());}
    }books};
    ensure!(!books.is_empty()&&books.len()<=12,"address book limit or none found");
    let mut records=Vec::new();let mut skipped=0;
    for url in books{
        let (_,body)=request(&c,&user,&pass,Url::parse(&url)?,"REPORT",1,r#"<c:addressbook-query xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:carddav"><d:prop><c:address-data/></d:prop><c:filter/></c:addressbook-query>"#).await?;
        let doc=parse_xml(&body)?;
        for row in doc.root_element().children().filter(|x|tag(*x,DAV,"response")){
            let text=props(row).find(|p|tag(*p,CARD,"address-data")).and_then(|p|p.text()).context("missing card data")?;
            let parsed=card(text);if parsed.is_empty(){skipped+=1}records.extend(parsed);ensure!(records.len()<=20000,"contact limit");
        }
    }
    records.sort_by_key(|r|(r["jid"].as_str().unwrap_or("").to_owned(),r["name"].as_str().unwrap_or("").to_owned()));records.dedup();Ok((records,skipped))
}
fn table(c:&mut SqliteConnection)->Result<()>{sql_query("CREATE TABLE IF NOT EXISTS icloud_contacts(jid TEXT NOT NULL,name_key TEXT NOT NULL,search_key TEXT NOT NULL,payload TEXT NOT NULL,PRIMARY KEY(jid,name_key))").execute(c)?;sql_query("CREATE INDEX IF NOT EXISTS icloud_contacts_name ON icloud_contacts(name_key)").execute(c)?;Ok(())}
fn replace_snapshot(st:&Store,records:&[Value])->Result<()>{
    let mut c=st.0.lock().map_err(|_|anyhow::anyhow!("contact store unavailable"))?;table(&mut c)?;
    c.transaction::<(),anyhow::Error,_>(|c|{
        sql_query("DELETE FROM icloud_contacts").execute(c)?;
        for r in records{let j=r["jid"].as_str().context("missing contact number")?;let name=r["name"].as_str().context("missing contact name")?.to_lowercase();
            let key=format!("{} {} {}",j,name,r["aliases"].to_string().to_lowercase());
            sql_query("INSERT OR REPLACE INTO icloud_contacts(jid,name_key,search_key,payload) VALUES(?,?,?,?)").bind::<Text,_>(j).bind::<Text,_>(&name).bind::<Text,_>(&key).bind::<Text,_>(r.to_string()).execute(c)?;
        }Ok(())
    })
}
#[derive(QueryableByName)]struct ContactRow{#[diesel(sql_type=Text)]payload:String}
pub fn search(st:&Store,q:Option<&str>)->Result<Vec<Value>>{
    if !configured()||st.dash_setting("icloud_contacts_enabled")?!=true{return Ok(vec![])}
    let q=q.unwrap_or("").trim().to_lowercase();
    let mut c=st.0.lock().map_err(|_|anyhow::anyhow!("contact store unavailable"))?;table(&mut c)?;
    let rows=sql_query("SELECT payload FROM icloud_contacts WHERE (?='' OR instr(search_key,?)>0) ORDER BY CASE WHEN name_key=? THEN 0 ELSE 1 END,name_key,jid LIMIT 101").bind::<Text,_>(&q).bind::<Text,_>(&q).bind::<Text,_>(&q).load::<ContactRow>(&mut *c)?;
    rows.into_iter().map(|r|Ok(serde_json::from_str(&r.payload)?)).collect()
}
pub fn status(st:&Store)->Value{let snapshot=st.dash_setting("icloud_contacts_snapshot").unwrap_or(Value::Null);json!({"configured":configured(),"enabled":st.dash_setting("icloud_contacts_enabled").is_ok_and(|v|v==true),"syncing":RUNNING.load(Ordering::Acquire),"count":snapshot["count"],"last_sync":snapshot["at"],"skipped_cards":snapshot["skipped"],"last_result":st.dash_setting("icloud_contacts_result").unwrap_or(Value::Null),"read_only":true})}
async fn sync(s:&App)->Result<Value>{
    ensure!(configured()&&s.store.dash_setting("icloud_contacts_enabled")?==true,"iCloud contacts not enabled");
    if RUNNING.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err(){return Ok(status(&s.store))}
    let _guard=Guard;
    let result=tokio::time::timeout(Duration::from_secs(90),fetch()).await;
    let now=chrono::Utc::now().timestamp();
    match result{
        Ok(Ok((records,skipped)))=>{if s.store.dash_setting("icloud_contacts_enabled")?==true{replace_snapshot(&s.store,&records)?;s.store.dash_save("icloud_contacts_snapshot",&json!({"count":records.len(),"at":now,"skipped":skipped}))?;s.store.dash_save("icloud_contacts_result",&json!({"ok":true,"at":now}))?;}}
        _=>{s.store.dash_save("icloud_contacts_result",&json!({"ok":false,"at":now,"reason":"CardDAV unavailable; previous snapshot preserved"}))?;}
    }Ok(status(&s.store))
}
pub async fn invoke(s:Arc<App>,n:&str,a:&Value)->Result<Value>{
    match n{
        "icloud_contacts_status"=>Ok(status(&s.store)),
        "icloud_contacts_save"=>{let on=a["enabled"].as_bool().context("enabled required")?;ensure!(!on||configured(),"configure iCloud credentials in Connections");s.store.dash_save("icloud_contacts_enabled",&json!(on))?;if !on{replace_snapshot(&s.store,&[])?;s.store.dash_save("icloud_contacts_snapshot",&Value::Null)?;}Ok(status(&s.store))}
        "icloud_contacts_sync"=>{ensure!(configured()&&s.store.dash_setting("icloud_contacts_enabled")?==true,"contacts disabled");let s2=s.clone();tokio::spawn(async move{let _=sync(&s2).await;});Ok(json!({"requested":true,"status":status(&s.store)}))}
        _=>bail!("unknown contact operation")
    }
}
// Refresh daily; on failed reads preserve the previous snapshot and retry hourly.
fn sync_due(result:&Value,now:i64)->bool{
    let Some(at)=result["at"].as_i64() else{return true};
    let interval=if result["ok"]==true{24*60*60}else{60*60};
    now<at||now.saturating_sub(at)>=interval
}
pub async fn run(s:Arc<App>){
 use crate::guardian::Outcome;
 loop{
  if !s.client_running.load(Ordering::Acquire){return}
  s.guardian.begin("icloud_contacts");
  let now=chrono::Utc::now().timestamp();
  let outcome=if !configured()||!s.store.dash_setting("icloud_contacts_enabled").is_ok_and(|v|v==true){Outcome::Skipped}
   else{
    let v=status(&s.store);
    let fresh=v["last_sync"].as_i64().is_some_and(|t|(0..86400).contains(&now.saturating_sub(t)))&&v["last_result"]["ok"]==true&&!sync_due(&v["last_result"],now);
    if fresh{Outcome::Healthy}else if v["syncing"]==true{Outcome::Skipped}else{
     match sync(&s).await{Ok(v) if v["last_result"]["ok"]==true&&v["last_sync"].as_i64().is_some_and(|t|t>=now)=>Outcome::Healthy,_=>Outcome::Failed}
    }
   };
  // Check consent and freshness each minute; repeat failures indefinitely with backoff.
  let delay=s.guardian.finish_with_delay("icloud_contacts",outcome,Some(60));
  tokio::time::sleep(if outcome==Outcome::Skipped{Duration::from_secs(60)}else{delay}).await;
 }
}
#[cfg(test)]mod tests{use super::*;
#[test]fn phone_normalization(){assert_eq!(normalized_phone("+39 333 123 4567").as_deref(),Some("393331234567"));assert_eq!(normalized_phone("333 123 4567").as_deref(),Some("393331234567"));assert_eq!(normalized_phone("02 12345678").as_deref(),Some("390212345678"));assert_eq!(normalized_phone("0044 20 1234 5678").as_deref(),Some("442012345678"));for bad in ["12","123abc","123+456789","tel:123;ext=4","++393331234567"]{assert!(normalized_phone(bad).is_none());}}
#[test]fn cards_preserve_distinct_numbers_and_names(){let v=card("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Test Person\r\nNICKNAME:T\r\nTEL;TYPE=CELL:+393331234567\r\nTEL;TYPE=WORK:+442012345678\r\nEND:VCARD");assert_eq!(v.len(),2);assert!(v.iter().all(|r|r["name"]=="Test Person"&&r["aliases"][0]=="T"));assert!(card("invalid").is_empty());}
#[test]fn allowed_hosts_and_xml(){let b=Url::parse("https://contacts.icloud.com/").unwrap();assert!(safe(&b,"https://p48-contacts.icloud.com/a/").is_ok());for bad in ["https://contacts.icloud.com.evil.test/a","http://contacts.icloud.com/a","https://user@contacts.icloud.com/a","https://contacts.icloud.com:8443/a"]{assert!(safe(&b,bad).is_err());}assert!(parse_xml("<!DOCTYPE foo><foo/>").is_err());let x=r#"<d:multistatus xmlns:d="DAV:"><d:response><d:propstat><d:prop><d:current-user-principal><d:href>/principal/</d:href></d:current-user-principal></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>"#;assert_eq!(href_property(x,DAV,"current-user-principal").unwrap(),"/principal/");}}

#[cfg(test)]mod sync_schedule_tests{use super::*;
#[test]fn refresh_success_daily_and_failure_hourly(){
 let t=1000000;let ok=json!({"ok":true,"at":t});let failed=json!({"ok":false,"at":t});
 assert!(!sync_due(&ok,t+86399));assert!(sync_due(&ok,t+86400));
 assert!(!sync_due(&failed,t+3599));assert!(sync_due(&failed,t+3600));
 assert!(sync_due(&Value::Null,t));assert!(sync_due(&ok,t-1));
}}

pub async fn verify_credentials(user:&str,password:&str)->Result<Value>{let c=Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(10)).build()?;let start=Url::parse("https://contacts.icloud.com/")?;let (b,r)=request(&c,user,password,start,"PROPFIND",0,r#"<d:propfind xmlns:d="DAV:"><d:prop><d:current-user-principal/></d:prop></d:propfind>"#).await?;let principal=safe(&b,&href_property(&r,DAV,"current-user-principal")?)?;let (b,r)=request(&c,user,password,principal,"PROPFIND",0,r#"<d:propfind xmlns:d="DAV:" xmlns:c="urn:ietf:params:xml:ns:carddav"><d:prop><c:addressbook-home-set/></d:prop></d:propfind>"#).await?;let _=safe(&b,&href_property(&r,CARD,"addressbook-home-set")?)?;Ok(json!({"verified":true,"contacts_downloaded":false,"external_actions_executed":false}))}
