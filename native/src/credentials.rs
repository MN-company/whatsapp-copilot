//! Owner-managed integration credentials. Only allowlisted application secrets.
//! Encrypted rows are included in database snapshots; the master key is not.
//! Environment values remain a migration fallback unless explicitly disabled.
use crate::store::Store;
use anyhow::{Result,Context,ensure};
use serde_json::{Value,json};
use diesel::{Connection,RunQueryDsl,sql_query,QueryableByName,SqliteConnection,sql_types::{Text,BigInt}};
use ring::{aead,hmac,rand::{SystemRandom,SecureRandom}};
use base64::{Engine,engine::general_purpose::STANDARD};
use std::{collections::BTreeMap,sync::{OnceLock,RwLock},env::VarError,time::Duration};
const NAMES:&[(&str,&str)]=&[("GEMINI_API_KEY","Gemini"),("OPENROUTER_API_KEY","OpenRouter"),("WACOPILOT_BARK_DEVICE_KEY","Bark"),("ICLOUD_CALENDAR","Calendario iCloud"),("ICLOUD_CONTACTS","Rubrica iCloud"),("GOOGLE_OAUTH","Google OAuth")];
const DOMAIN:&[u8]=b"bea-v18-credential-vault-derive-1";
#[derive(Clone,QueryableByName)]struct Row{
 #[diesel(sql_type=Text)]name:String,
 #[diesel(sql_type=Text)]slot:String,
 #[diesel(sql_type=Text)]ciphertext:String,
 #[diesel(sql_type=BigInt)]revision:i64,
 #[diesel(sql_type=BigInt)]enabled:i64,
}
struct Vault{keys:BTreeMap<String,[u8;32]>,active:Option<String>,rows:RwLock<BTreeMap<String,Row>>}
static VAULT:OnceLock<Vault>=OnceLock::new();
pub(crate) fn allowed(name:&str)->bool{NAMES.iter().any(|(n,_)|*n==name)}
fn apple_pair(name:&str)->bool{matches!(name,"ICLOUD_CALENDAR"|"ICLOUD_CONTACTS")}
pub fn paired(name:&str)->bool{apple_pair(name)||name=="GOOGLE_OAUTH"}
fn legacy_pair(name:&str)->Option<(String,String)>{if name=="GOOGLE_OAUTH"{return Some((std::env::var("GOOGLE_OAUTH_CLIENT_ID").ok()?,std::env::var("GOOGLE_OAUTH_CLIENT_SECRET").ok()?))}Some((std::env::var(format!("{name}_USER")).ok()?,std::env::var(format!("{name}_APP_PASSWORD")).ok()?))}
fn decode_pair(raw:&str)->Result<(String,String)>{let v:Value=serde_json::from_str(raw)?;let u=v["user"].as_str().context("missing account")?;let p=v["password"].as_str().context("missing app password")?;ensure!((3..=320).contains(&u.len())&&u.contains('@')&&u.bytes().all(|b|b.is_ascii_graphic())&&(8..=256).contains(&p.len())&&p.bytes().all(|b|b.is_ascii_graphic()),"invalid iCloud credentials");Ok((u.to_owned(),p.to_owned()))}
pub fn encode_pair(user:&str,password:&str)->Result<String>{let s=json!({"user":user.trim(),"password":password}).to_string();decode_pair(&s)?;Ok(s)}
fn decode_named(name:&str,raw:&str)->Result<(String,String)>{if name!="GOOGLE_OAUTH"{return decode_pair(raw)}let v:Value=serde_json::from_str(raw)?;let id=v["user"].as_str().context("missing client id")?;let secret=v["password"].as_str().context("missing client secret")?;ensure!(id.len()<=320&&id.ends_with(".apps.googleusercontent.com")&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b".-_".contains(&b))&&(8..=512).contains(&secret.len())&&secret.bytes().all(|b|b.is_ascii_graphic()),"invalid OAuth client");Ok((id.to_owned(),secret.to_owned()))}
pub fn encode_named(name:&str,user:&str,password:&str)->Result<String>{ensure!(paired(name),"unsupported account");let s=json!({"user":user.trim(),"password":password}).to_string();decode_named(name,&s)?;Ok(s)}
pub fn revision(name:&str)->i64{VAULT.get().and_then(|v|v.rows.read().ok()).and_then(|r|r.get(name).map(|row|row.revision)).unwrap_or(0)}
pub fn pair(name:&str)->Result<(String,String)>{ensure!(paired(name),"unsupported account");if let Some(v)=VAULT.get(){let rows=v.rows.read().map_err(|_|anyhow::anyhow!("vault unavailable"))?;if let Some(r)=rows.get(name){let key=v.keys.get(&r.slot).context("vault unavailable")?;return decode_named(name,&open(key,r)?);}}legacy_pair(name).context("account not configured")}
fn legacy_configured(name:&str)->bool{if paired(name){legacy_pair(name).is_some_and(|(u,p)|!u.is_empty()&&!p.is_empty())}else{std::env::var(name).is_ok_and(|x|!x.is_empty())}}
pub fn dashboard_managed(name:&str)->bool{VAULT.get().and_then(|v|v.rows.read().ok()).and_then(|r|r.get(name).map(|row|row.enabled==1)).unwrap_or(false)}
pub fn init(c:&mut SqliteConnection)->Result<()>{
 sql_query("CREATE TABLE IF NOT EXISTS v18_credentials(name TEXT PRIMARY KEY,slot TEXT NOT NULL,ciphertext TEXT NOT NULL,revision INTEGER NOT NULL,enabled INTEGER NOT NULL CHECK(enabled IN(0,1)))").execute(c)?;
 sql_query("CREATE TABLE IF NOT EXISTS v18_credential_identity(name TEXT PRIMARY KEY,account_digest TEXT NOT NULL)").execute(c)?;Ok(())
}
fn derive(raw:&str)->Result<[u8;32]>{
 ensure!(raw.len()==64&&raw.bytes().all(|b|b.is_ascii_hexdigit()),"invalid vault master key");
 let mut key=[0u8;32];for(i,b)in key.iter_mut().enumerate(){*b=u8::from_str_radix(&raw[i*2..i*2+2],16)?;}
 let k=hmac::Key::new(hmac::HMAC_SHA256,&key);Ok(hmac::sign(&k,DOMAIN).as_ref().try_into()?)
}
fn aad(name:&str,slot:&str,revision:i64)->Vec<u8>{format!("bea-v18-credential:1:{name}:{slot}:{revision}").into_bytes()}
fn seal(key:&[u8;32],name:&str,slot:&str,rev:i64,secret:&str)->Result<String>{
 let key=aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM,key).map_err(|_|anyhow::anyhow!("vault encryption unavailable"))?);
 let mut nonce=[0u8;12];SystemRandom::new().fill(&mut nonce).map_err(|_|anyhow::anyhow!("vault nonce unavailable"))?;
 let mut body=secret.as_bytes().to_vec();key.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce),aead::Aad::from(aad(name,slot,rev)),&mut body).map_err(|_|anyhow::anyhow!("vault encryption unavailable"))?;
 let mut out=nonce.to_vec();out.extend(body);Ok(STANDARD.encode(out))
}
fn open(key:&[u8;32],r:&Row)->Result<String>{
 ensure!(r.enabled==1&&r.ciphertext.len()<=48_000,"credential unavailable");
 let mut raw=STANDARD.decode(&r.ciphertext).map_err(|_|anyhow::anyhow!("credential unavailable"))?;
 ensure!(raw.len()>=28,"credential unavailable");
 let nonce:[u8;12]=raw[..12].try_into()?;let mut body=raw.split_off(12);
 let key=aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM,key).map_err(|_|anyhow::anyhow!("credential unavailable"))?);
 let plain=key.open_in_place(aead::Nonce::assume_unique_for_key(nonce),aead::Aad::from(aad(&r.name,&r.slot,r.revision)),&mut body).map_err(|_|anyhow::anyhow!("credential unavailable"))?;
 Ok(std::str::from_utf8(plain)?.to_owned())
}
pub fn load(st:&Store)->Result<()>{
 let mut keys=BTreeMap::new();let mut active=None;
 for name in ["V18_VAULT_KEY","V12_BACKUP_KEY_V2","V12_BACKUP_KEY"]{
  if let Ok(raw)=std::env::var(name){let key=derive(&raw)?;keys.insert(name.to_owned(),key);if active.is_none(){active=Some(name.to_owned());}}
 }
 let mut c=st.read()?;let rows=sql_query("SELECT name,slot,ciphertext,revision,enabled FROM v18_credentials").load::<Row>(&mut *c)?.into_iter().map(|r|(r.name.clone(),r)).collect();
 VAULT.set(Vault{keys,active,rows:RwLock::new(rows)}).map_err(|_|anyhow::anyhow!("vault already initialized"))
}
pub fn var(name:&str)->std::result::Result<String,VarError>{
 if allowed(name){if let Some(v)=VAULT.get(){let rows=v.rows.read().map_err(|_|VarError::NotPresent)?;if let Some(r)=rows.get(name){
  if r.enabled!=1{return Err(VarError::NotPresent)}
  return v.keys.get(&r.slot).and_then(|k|open(k,r).ok()).ok_or(VarError::NotPresent)
 }}}
 std::env::var(name)
}
pub fn status()->Value{
 let v=VAULT.get();let rows=v.and_then(|v|v.rows.read().ok());
 let services=NAMES.iter().map(|(name,label)|{
  let r=rows.as_ref().and_then(|r|r.get(*name));
  let source=match r{Some(r) if r.enabled==0=>"disabled",Some(_)=>"dashboard",None if legacy_configured(name)=>"server",_=>"missing"};
  let configured=match r{Some(r) if r.enabled==1=>v.and_then(|v|v.keys.get(&r.slot)).is_some_and(|k|open(k,r).is_ok()),Some(_)=>false,None=>source=="server"};
  json!({"name":name,"label":label,"source":source,"configured":configured,"paired":paired(name),"revision":r.map(|r|r.revision).unwrap_or(0)})
 }).collect::<Vec<_>>();
 json!({"vault_ready":v.is_some_and(|v|v.active.is_some()),"services":services,"secrets_returned":false,"requires_owner_password":false,"requires_owner_session":true})
}
fn valid(name:&str,value:&str)->bool{
 if paired(name){return decode_named(name,value).is_ok()}
 allowed(name)&&value.len()>=8&&value.len()<=4096&&value.bytes().all(|b|b.is_ascii_graphic())&&(name!="WACOPILOT_BARK_DEVICE_KEY"||(value.len()<=256&&value.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')))
}
pub async fn verify(name:&str,value:&str)->Result<Value>{
 ensure!(valid(name,value),"invalid credential");
 ensure!(!paired(name),"paired credential verification requires service transport");
 // Bark's ordinary test button sends an explicitly requested notification;
 // saving the key does not send one or claim device delivery was verified.
 if name=="WACOPILOT_BARK_DEVICE_KEY"{return Ok(json!({"verified":false,"format_valid":true,"network_test_required":true}))}
 let client=reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(4)).timeout(Duration::from_secs(10)).build().map_err(|_|anyhow::anyhow!("connection unavailable"))?;
 let request=match name{
  "GEMINI_API_KEY"=>client.get("https://generativelanguage.googleapis.com/v1beta/models?pageSize=1").header("x-goog-api-key",value),
  "OPENROUTER_API_KEY"=>client.get("https://openrouter.ai/api/v1/key").bearer_auth(value),
  _=>anyhow::bail!("unsupported credential")
 };
 let response=request.send().await.map_err(|_|anyhow::anyhow!("connection unavailable"))?;
 ensure!(response.status().is_success(),"credential verification failed");
 Ok(json!({"verified":true,"inference_performed":false}))
}
pub(crate) fn save(st:&Store,name:&str,value:Option<&str>,expected:i64,owner:&crate::dashboard::OwnerSession<'_>)->Result<Value>{
 ensure!(allowed(name)&&value.is_none_or(|v|valid(name,v)),"invalid credential");
 let v=VAULT.get().context("vault unavailable")?;
 let slot=v.active.as_ref().context("vault master key unavailable")?;
 let key=v.keys.get(slot).context("vault master key unavailable")?;
 let revision=expected.checked_add(1).context("invalid revision")?;
 let ciphertext=match value{Some(x)=>seal(key,name,slot,revision,x)?,None=>String::new()};
 let row=Row{name:name.into(),slot:slot.clone(),ciphertext,revision,enabled:i64::from(value.is_some())};
 // DB lock serializes writes; publish to the read-only cache before releasing
 // it. Request lookups never acquire the DB lock.
 let mut c=st.0.lock()?;let mut rows=v.rows.write().map_err(|_|anyhow::anyhow!("vault unavailable"))?;
 c.transaction::<_,anyhow::Error,_>(|c|{
  owner.require(c)?;
  let old=sql_query("SELECT name,slot,ciphertext,revision,enabled FROM v18_credentials WHERE name=?").bind::<Text,_>(name).load::<Row>(c)?.pop();
  ensure!(old.as_ref().map(|r|r.revision).unwrap_or(0)==expected,"credential revision conflict");
  if apple_pair(name){bind_identity(c,name,value,old.as_ref(),&v.keys)?;}
  sql_query("INSERT INTO v18_credentials(name,slot,ciphertext,revision,enabled) VALUES(?,?,?,?,?) ON CONFLICT(name) DO UPDATE SET slot=excluded.slot,ciphertext=excluded.ciphertext,revision=excluded.revision,enabled=excluded.enabled").bind::<Text,_>(&row.name).bind::<Text,_>(&row.slot).bind::<Text,_>(&row.ciphertext).bind::<BigInt,_>(row.revision).bind::<BigInt,_>(row.enabled).execute(c)?;
  sql_query("INSERT INTO activity(kind,record_id,state,created_ms) VALUES('connection',?,?,?)").bind::<Text,_>(name).bind::<Text,_>(if value.is_some(){"credential_updated"}else{"credential_disabled"}).bind::<BigInt,_>(chrono::Utc::now().timestamp_millis()).execute(c)?;Ok(())
 })?;
 rows.insert(name.into(),row);drop(rows);drop(c);Ok(status())
}
#[cfg(test)]mod tests{use super::*;
 #[test]fn cipher_binds_service_revision_and_key(){let k=derive(&"11".repeat(32)).unwrap();let key2=derive(&"22".repeat(32)).unwrap();let secret="fixture-not-a-real-credential";let mut r=Row{name:"OPENROUTER_API_KEY".into(),slot:"fixture".into(),revision:1,enabled:1,ciphertext:seal(&k,"OPENROUTER_API_KEY","fixture",1,secret).unwrap()};assert_ne!(r.ciphertext,secret);assert_eq!(open(&k,&r).unwrap(),secret);assert!(open(&key2,&r).is_err());r.revision=2;assert!(open(&k,&r).is_err());r.revision=1;r.name="GEMINI_API_KEY".into();assert!(open(&k,&r).is_err());}
 #[test]fn allowlist_blocks_infrastructure_keys(){assert!(valid("OPENROUTER_API_KEY","fixture-credential"));assert!(!valid("V12_OPERATOR_TOKEN","fixture-credential"));assert!(!valid("V12_BACKUP_KEY","fixture-credential"));assert!(!valid("OPENROUTER_API_KEY","fixture\ncredential"));}
 #[test]fn encryption_nonce_unique_and_storage_no_plaintext(){let k=derive(&"33".repeat(32)).unwrap();let value="fixture-not-real";let a=seal(&k,"GEMINI_API_KEY","fixture",1,value).unwrap();let b=seal(&k,"GEMINI_API_KEY","fixture",1,value).unwrap();assert_ne!(a,b);let st=Store::open(std::path::Path::new(":memory:")).unwrap();let mut c=st.0.lock().unwrap();sql_query("INSERT INTO v18_credentials VALUES(?,?,?,?,1)").bind::<Text,_>("GEMINI_API_KEY").bind::<Text,_>("fixture").bind::<Text,_>(&a).bind::<BigInt,_>(1).execute(&mut *c).unwrap();let r=sql_query("SELECT name,slot,ciphertext,revision,enabled FROM v18_credentials").get_result::<Row>(&mut *c).unwrap();assert!(!r.ciphertext.contains(value));assert_eq!(open(&k,&r).unwrap(),value);}
}

#[derive(QueryableByName)]struct Identity{#[diesel(sql_type=Text)]account_digest:String}
fn identity_digest(u:&str)->String{crate::store::fingerprint("icloud_identity",&json!({"account":u.trim().to_ascii_lowercase()}))}
fn bind_identity(c:&mut SqliteConnection,name:&str,value:Option<&str>,old:Option<&Row>,keys:&BTreeMap<String,[u8;32]>)->Result<()>{
 // A different Apple account needs an explicit migration of previously cached
 // contacts, calendar selections and pending plans. Do not silently rebind them.
 let stored=sql_query("SELECT account_digest FROM v18_credential_identity WHERE name=?").bind::<Text,_>(name).load::<Identity>(c)?.pop().map(|r|r.account_digest);
 let previous=stored.or_else(||old.and_then(|r|keys.get(&r.slot).and_then(|k|open(k,r).ok()).and_then(|s|decode_pair(&s).ok()).map(|(u,_)|identity_digest(&u)))).or_else(||std::env::var(format!("{name}_USER")).ok().filter(|u|!u.is_empty()).map(|u|identity_digest(&u)));
 let next=value.map(decode_pair).transpose()?.map(|(u,_)|identity_digest(&u));
 if let (Some(a),Some(b))=(&previous,&next){ensure!(a==b,"icloud account migration required");}
 if let Some(hash)=previous.or(next){sql_query("INSERT OR IGNORE INTO v18_credential_identity(name,account_digest) VALUES(?,?)").bind::<Text,_>(name).bind::<Text,_>(&hash).execute(c)?;}Ok(())
}
#[cfg(test)]mod pair_tests{use super::*;#[test]fn paired_bundle_is_atomic_and_identity_survives_disconnect(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let mut c=st.0.lock().unwrap();let keys=BTreeMap::new();let a=encode_pair("fixture@example.invalid","fixture-app-password").unwrap();let b=encode_pair("different@example.invalid","fixture-app-password").unwrap();assert_eq!(decode_pair(&a).unwrap().0,"fixture@example.invalid");bind_identity(&mut c,"ICLOUD_CALENDAR",Some(&a),None,&keys).unwrap();bind_identity(&mut c,"ICLOUD_CALENDAR",None,None,&keys).unwrap();assert!(bind_identity(&mut c,"ICLOUD_CALENDAR",Some(&b),None,&keys).is_err());assert!(bind_identity(&mut c,"ICLOUD_CALENDAR",Some(&a),None,&keys).is_ok());assert!(encode_pair("invalid","fixture-app-password").is_err());}}

pub fn protect_google_token(value:&Value)->Result<Value>{
 let v=VAULT.get().context("vault unavailable")?;let slot=v.active.as_ref().context("vault key unavailable")?;let key=v.keys.get(slot).context("vault key unavailable")?;
 let plain=value.to_string();ensure!(plain.len()<=32_000,"token size limit");
 Ok(json!({"encrypted":1,"slot":slot,"ciphertext":seal(key,"google_calendar_token",slot,1,&plain)?}))
}
pub fn reveal_google_token(value:&Value)->Result<Value>{
 ensure!(value["encrypted"]==1,"unsupported token format");
 let v=VAULT.get().context("vault unavailable")?;let slot=value["slot"].as_str().context("missing key slot")?;let key=v.keys.get(slot).context("vault key unavailable")?;
 let row=Row{name:"google_calendar_token".into(),slot:slot.into(),ciphertext:value["ciphertext"].as_str().context("missing ciphertext")?.into(),revision:1,enabled:1};
 Ok(serde_json::from_str(&open(key,&row)?)?)
}
#[cfg(test)]mod google_pair_tests{use super::*;#[test]fn google_client_not_apple_identity(){assert!(encode_named("GOOGLE_OAUTH","fixture.apps.googleusercontent.com","fixture-secret").is_ok());assert!(encode_named("GOOGLE_OAUTH","fixture@example.invalid","fixture-secret").is_err());assert!(encode_named("ICLOUD_CALENDAR","fixture.apps.googleusercontent.com","fixture-secret").is_err());}}
