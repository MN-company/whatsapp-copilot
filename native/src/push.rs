//! Empty-payload RFC 8030/8292 Web Push. The service worker renders a generic notification.
use crate::{App,store::Store};
use anyhow::{Result,Context,ensure};
use serde_json::{Value,json};
use std::{sync::{Arc,atomic::{AtomicBool,AtomicU64,Ordering}},time::Duration};
use reqwest::{Client,Url};
use base64::{Engine as _,engine::general_purpose::URL_SAFE_NO_PAD as B64};
use p256::ecdsa::{SigningKey,Signature,signature::Signer};
use diesel::{RunQueryDsl,sql_query,QueryableByName,Connection};
use diesel::sql_types::{Text,BigInt};
fn now()->i64{chrono::Utc::now().timestamp()}
static RUNNING:AtomicBool=AtomicBool::new(false);
static ACCEPTED:AtomicU64=AtomicU64::new(0);
static REJECTED:AtomicU64=AtomicU64::new(0);
struct Running;impl Drop for Running{fn drop(&mut self){RUNNING.store(false,Ordering::Release);}}
pub fn status(st:&Store)->Value{let count=st.push_endpoints().map(|v|v.len()).ok();json!({"worker_running":RUNNING.load(Ordering::Acquire),"registered_devices":count,"provider_accepted":ACCEPTED.load(Ordering::Relaxed),"provider_rejected_or_failed":REJECTED.load(Ordering::Relaxed),"device_delivery_verified":false})}
#[derive(QueryableByName)]struct TextRow{#[diesel(sql_type=Text)]value:String}
#[derive(QueryableByName)]struct Number{#[diesel(sql_type=BigInt)]value:i64}
fn endpoint(raw:&str)->Result<Url>{
    ensure!(raw.len()<=2048,"endpoint limit");let u=Url::parse(raw)?;
    let host=u.host_str().context("missing host")?;
    let allowed=matches!(host,"fcm.googleapis.com"|"updates.push.services.mozilla.com"|"web.push.apple.com"|"push.apple.com"|"notify.windows.com")||host.ends_with(".push.apple.com")||host.ends_with(".notify.windows.com");
    ensure!(allowed&&u.scheme()=="https"&&u.port_or_known_default()==Some(443)&&u.username().is_empty()&&u.password().is_none()&&u.fragment().is_none()&&u.path()!="/","unsupported push endpoint");
    Ok(u)
}
fn key(st:&Store)->Result<SigningKey>{
    let mut c=st.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
    c.transaction::<SigningKey,anyhow::Error,_>(|c|{
        let rows=sql_query("SELECT value FROM settings WHERE key='push_vapid_key'").load::<TextRow>(c)?;
        if let Some(r)=rows.first(){return Ok(SigningKey::from_slice(&B64.decode(&r.value)?)?)}
        let k=loop{if let Ok(k)=SigningKey::from_slice(&rand::random::<[u8;32]>()){break k}};
        sql_query("INSERT INTO settings(key,value) VALUES('push_vapid_key',?)").bind::<Text,_>(B64.encode(k.to_bytes())).execute(c)?;Ok(k)
    })
}
fn public(k:&SigningKey)->String{B64.encode(k.verifying_key().to_sec1_point(false).as_bytes())}
fn vapid(k:&SigningKey,u:&Url)->Result<String>{
    let subject=std::env::var("V12_PUSH_SUBJECT").unwrap_or_else(|_|"https://github.com/MN-company/whatsapp-copilot".into());
    ensure!(subject.starts_with("https://")||subject.starts_with("mailto:"),"invalid VAPID subject");
    let claims=json!({"aud":u.origin().ascii_serialization(),"exp":now()+3600,"sub":subject});
    let token=format!("{}.{}",B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#),B64.encode(claims.to_string()));
    let signature:Signature=k.sign(token.as_bytes());
    Ok(format!("vapid t={}.{}, k={}",token,B64.encode(signature.to_bytes()),public(k)))
}
fn table(c:&mut diesel::SqliteConnection)->Result<()>{sql_query("CREATE TABLE IF NOT EXISTS push_subscriptions(endpoint TEXT PRIMARY KEY,created INTEGER NOT NULL)").execute(c)?;sql_query("CREATE TABLE IF NOT EXISTS v18_push_cursor(id INTEGER PRIMARY KEY CHECK(id=1),seq INTEGER NOT NULL)").execute(c)?;Ok(())}
fn activity_max(c:&mut diesel::SqliteConnection)->Result<i64>{Ok(sql_query("SELECT COALESCE(MAX(seq),0) AS value FROM activity WHERE kind IN ('autopilot','notification')").get_result::<Number>(c)?.value)}
fn baseline(c:&mut diesel::SqliteConnection)->Result<()> {let seq=activity_max(c)?;sql_query("INSERT OR IGNORE INTO v18_push_cursor(id,seq) VALUES(1,?)").bind::<BigInt,_>(seq).execute(c)?;Ok(())}
impl Store{
    fn push_register(&self,u:&Url)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        table(&mut c)?;c.transaction::<(),anyhow::Error,_>(|c|{
            baseline(c)?;
            if sql_query("SELECT COUNT(*) AS value FROM push_subscriptions").get_result::<Number>(c)?.value==0{let seq=activity_max(c)?;sql_query("UPDATE v18_push_cursor SET seq=? WHERE id=1").bind::<BigInt,_>(seq).execute(c)?;}
            sql_query("INSERT OR REPLACE INTO push_subscriptions(endpoint,created) VALUES(?,?)").bind::<Text,_>(u.as_str()).bind::<BigInt,_>(now()).execute(c)?;
            sql_query("DELETE FROM push_subscriptions WHERE endpoint IN(SELECT endpoint FROM push_subscriptions ORDER BY created DESC,rowid DESC LIMIT -1 OFFSET 10)").execute(c)?;Ok(())
        })
    }
    fn push_remove(&self,u:&Url)->Result<()>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;table(&mut c)?;
        sql_query("DELETE FROM push_subscriptions WHERE endpoint=?").bind::<Text,_>(u.as_str()).execute(&mut *c)?;Ok(())
    }
    fn push_endpoints(&self)->Result<Vec<Url>>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;table(&mut c)?;
        Ok(sql_query("SELECT endpoint AS value FROM push_subscriptions LIMIT 10").load::<TextRow>(&mut *c)?.iter().filter_map(|r|endpoint(&r.value).ok()).collect())
    }
    fn init_push_cursor(&self)->Result<()>{let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;table(&mut c)?;c.transaction::<(),anyhow::Error,_>(baseline)}
    fn claim_push_batch(&self,at_ms:i64)->Result<bool>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;table(&mut c)?;
        c.transaction::<bool,anyhow::Error,_>(|c|{baseline(c)?;let last=sql_query("SELECT seq AS value FROM v18_push_cursor WHERE id=1").get_result::<Number>(c)?.value;let latest=activity_max(c)?;if latest<=last{return Ok(false)}
            let fresh=sql_query("SELECT COUNT(*) AS value FROM activity WHERE seq>? AND kind IN ('autopilot','notification') AND created_ms>=? AND created_ms<=?").bind::<BigInt,_>(last).bind::<BigInt,_>(at_ms.saturating_sub(600_000)).bind::<BigInt,_>(at_ms).get_result::<Number>(c)?.value;
            sql_query("UPDATE v18_push_cursor SET seq=? WHERE id=1").bind::<BigInt,_>(latest).execute(c)?;Ok(fresh>0)})
    }
    pub(crate) fn notification_cursor(&self)->Result<i64>{
        let mut c=self.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
        Ok(sql_query("SELECT COALESCE(MAX(seq),0) AS value FROM activity WHERE kind IN ('autopilot','notification')").get_result::<Number>(&mut *c)?.value)
    }
}
async fn deliver(st:&Store,client:&Client,u:&Url)->Result<Value>{
    let k=key(st)?;let auth=vapid(&k,u)?;
    let response=client.post(u.clone()).header("Authorization",auth).header("TTL","60").header("Urgency","normal").header("Content-Length","0").send().await?;
    let status=response.status().as_u16();
    if (200..300).contains(&status){ACCEPTED.fetch_add(1,Ordering::Relaxed);}else{REJECTED.fetch_add(1,Ordering::Relaxed);}
    if matches!(status,404|410){st.push_remove(u)?;}
    Ok(json!({"status":if (200..300).contains(&status){"accepted_by_provider"}else{"provider_rejected"},"http_status":status,"delivery_verified":false}))
}
fn http()->Result<Client>{Ok(Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(8)).build()?)}
pub async fn invoke(s:&App,n:&str,a:&Value)->Result<Value>{
    if n=="push_status"{return Ok(status(&s.store))}
    if n=="push_key"{return Ok(json!({"application_server_key":public(&key(&s.store)?)}))}
    let u=endpoint(a["endpoint"].as_str().context("endpoint required")?)?;
    match n{
        "push_register"=>{s.store.push_register(&u)?;Ok(json!({"ok":true}))}
        "push_device_status"=>Ok(json!({"registered":s.store.push_endpoints()?.contains(&u),"delivery_verified":false})),
        "push_remove"=>{s.store.push_remove(&u)?;Ok(json!({"ok":true}))}
        "push_test"=>{ensure!(s.store.push_endpoints()?.contains(&u),"subscription required");deliver(&s.store,&http()?,&u).await}
        _=>anyhow::bail!("unknown push action")
    }
}
pub async fn run(s:Arc<App>){
    let Ok(client)=http()else{return};
    RUNNING.store(true,Ordering::Release);let _running=Running;
    // First initialization takes a baseline; existing cursor survives restart.
    if s.store.init_push_cursor().is_err(){return}
    loop{
        tokio::time::sleep(Duration::from_secs(60)).await;
        if !matches!(s.store.claim_push_batch(chrono::Utc::now().timestamp_millis()),Ok(true)){continue}
        // A single generic notification per minute, no chat content, no retry.
        if let Ok(urls)=s.store.push_endpoints(){for u in urls{if deliver(&s.store,&client,&u).await.is_err(){REJECTED.fetch_add(1,Ordering::Relaxed);}}}
    }
}
#[cfg(test)]mod tests{use super::*;
#[test]fn allowlist(){assert!(endpoint("https://fcm.googleapis.com/fcm/send/id").is_ok());for x in ["http://fcm.googleapis.com/id","https://fcm.googleapis.com.evil.test/id","https://localhost/a","https://x@web.push.apple.com/id","https://web.push.apple.com:444/id"]{assert!(endpoint(x).is_err());}}
#[test]fn stable_key_and_signature(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let k=key(&st).unwrap();assert_eq!(public(&k),public(&key(&st).unwrap()));assert_eq!(B64.decode(public(&k)).unwrap().len(),65);let jwt=vapid(&k,&endpoint("https://web.push.apple.com/id").unwrap()).unwrap();assert!(jwt.starts_with("vapid t="));}
}

#[cfg(test)]mod vapid_migration_tests{use super::*;
#[test]fn existing_scalar_has_identical_public_key_and_verifiable_signature(){
 let mut secret=[0u8;32];secret[31]=1;let key=SigningKey::from_slice(&secret).unwrap();
 let expected=hex_fixture();assert_eq!(B64.decode(public(&key)).unwrap(),expected);
 let message=b"vapid migration fixture";let sig:Signature=key.sign(message);
 ring::signature::UnparsedPublicKey::new(&ring::signature::ECDSA_P256_SHA256_FIXED,&expected).verify(message,&sig.to_bytes()).unwrap();
}
fn hex_fixture()->Vec<u8>{let s="046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5";(0..s.len()).step_by(2).map(|i|u8::from_str_radix(&s[i..i+2],16).unwrap()).collect()}
}

#[cfg(test)]mod v18_cursor_tests{use super::*;#[test]fn persistent_claim_skips_history_and_never_replays(){let st=Store::open(std::path::Path::new(":memory:")).unwrap();let u=endpoint("https://web.push.apple.com/fixture").unwrap();let t=chrono::Utc::now().timestamp_millis();let insert=|at:i64|{let mut c=st.0.lock().unwrap();sql_query("INSERT INTO activity(kind,record_id,state,created_ms) VALUES('notification','fixture','new',?)").bind::<BigInt,_>(at).execute(&mut *c).unwrap();};insert(t);st.push_register(&u).unwrap();assert!(!st.claim_push_batch(t).unwrap());insert(t);assert!(st.claim_push_batch(t).unwrap());assert!(!st.claim_push_batch(t).unwrap());insert(t-700000);assert!(!st.claim_push_batch(t).unwrap());}}
