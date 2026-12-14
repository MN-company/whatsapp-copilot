//! Single-owner WebAuthn. Challenges are server-side, bounded and single-use.
use super::*;
use std::collections::HashMap;
use std::sync::{LazyLock,Mutex};
use std::time::{Duration,Instant};
use webauthn_rs::prelude::{Webauthn,WebauthnBuilder,Url,Uuid,Passkey,PasskeyRegistration,PasskeyAuthentication,RegisterPublicKeyCredential,PublicKeyCredential};

const LIMIT:usize=8;
const CHALLENGE_TTL:Duration=Duration::from_secs(120);
const MAX_PENDING:usize=24;

fn webauthn(origin:&str)->Result<Webauthn>{
    #[cfg(test)]
    if origin=="https://auth-fixture.example.test"{return build(origin)}
    ensure!(std::env::var("WACOPILOT_PASSKEYS").as_deref()==Ok("1"),"passkeys disabled");
    build(origin)
}
fn build(origin:&str)->Result<Webauthn>{
    let url=Url::parse(origin)?;
    ensure!(url.scheme()=="https"&&url.origin().ascii_serialization()==origin,"invalid passkey origin");
    let host=url.host_str().context("missing RP host")?;
    Ok(WebauthnBuilder::new(host,&url)?.rp_name("Bea").timeout(CHALLENGE_TTL).build()?)
}
enum Ceremony{Register(PasskeyRegistration),Authenticate(PasskeyAuthentication),Recover(PasskeyAuthentication)}
struct Pending{at:Instant,origin:String,epoch:String,owner_session:Option<String>,ceremony:Ceremony}
#[derive(Default)]
struct Pool{items:HashMap<String,Pending>}
impl Pool{
    fn prune(&mut self,at:Instant){self.items.retain(|_,p|at.saturating_duration_since(p.at)<CHALLENGE_TTL);}
    fn insert(&mut self,p:Pending)->Result<String>{
        self.prune(p.at);
        ensure!(self.items.len()<MAX_PENDING,"too many pending challenges");
        let id=URL_SAFE_NO_PAD.encode(rand::random::<[u8;32]>());
        self.items.insert(id.clone(),p);Ok(id)
    }
    fn take(&mut self,id:&str,origin:&str,owner_epoch:&str,session:Option<&str>,at:Instant)->Result<Ceremony>{
        self.prune(at);
        ensure!(valid_cookie(id),"invalid challenge id");
        let p=self.items.remove(id).context("challenge expired or used")?;
        ensure!(p.origin==origin&&p.epoch==owner_epoch&&p.owner_session.as_deref()==session,"challenge binding");
        Ok(p.ceremony)
    }
}
static PENDING:LazyLock<Mutex<Pool>>=LazyLock::new(||Mutex::new(Pool::default()));
fn load(st:&Store,origin:&str,k:&str)->Result<(Option<String>,Vec<Passkey>)>{
    let mut c=st.read()?;
    let raw=sql_query("SELECT payload AS value FROM dashboard_passkeys WHERE origin=? AND epoch=?")
        .bind::<Text,_>(origin).bind::<Text,_>(epoch(k)).load::<TextRow>(&mut *c)?.pop().map(|r|r.value);
    let keys=raw.as_deref().map(serde_json::from_str::<Vec<Passkey>>).transpose()?.unwrap_or_default();
    ensure!(keys.len()<=LIMIT,"invalid passkey store");
    Ok((raw,keys))
}
fn save(st:&Store,origin:&str,k:&str,previous:Option<&str>,keys:&[Passkey])->Result<()>{save_with_session(st,origin,k,previous,keys,None)}
fn save_with_session(st:&Store,origin:&str,k:&str,previous:Option<&str>,keys:&[Passkey],session_digest:Option<&str>)->Result<()>{
    ensure!(keys.len()<=LIMIT,"too many passkeys");
    let mut c=st.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
    c.transaction::<(),anyhow::Error,_>(|c|{
        let owner=sql_query("SELECT session_key AS value FROM dashboard_owner WHERE id=1").load::<TextRow>(c)?.pop();
        ensure!(owner.as_ref().map(|r|r.value.as_str())==Some(k),"owner changed");
        let ep=epoch(k);
        if let Some(digest)=session_digest{
            ensure!(!sql_query("SELECT digest AS value FROM dashboard_sessions WHERE digest=? AND origin=? AND epoch=? AND expires>?").bind::<Text,_>(digest).bind::<Text,_>(origin).bind::<Text,_>(&ep).bind::<BigInt,_>(now()).load::<TextRow>(c)?.is_empty(),"session revoked");
        }
        let old=sql_query("SELECT payload AS value FROM dashboard_passkeys WHERE origin=? AND epoch=?")
            .bind::<Text,_>(origin).bind::<Text,_>(&ep).load::<TextRow>(c)?.pop();
        ensure!(old.as_ref().map(|r|r.value.as_str())==previous,"passkeys changed");
        sql_query("INSERT INTO dashboard_passkeys(origin,epoch,payload) VALUES(?,?,?) ON CONFLICT(origin,epoch) DO UPDATE SET payload=excluded.payload")
            .bind::<Text,_>(origin).bind::<Text,_>(&ep).bind::<Text,_>(serde_json::to_string(keys)?).execute(c)?;
        Ok(())
    })
}
pub(super) fn status(st:&Store,origin:&str,account:Option<&OwnerAccount>)->(bool,usize){
    let enabled=webauthn(origin).is_ok();
    let count=if enabled{account.and_then(|a|load(st,origin,&a.session_key).ok()).map(|(_,keys)|keys.len()).unwrap_or(0)}else{0};
    (enabled,count)
}
// An existing UV-verified passkey can reset a forgotten PIN, without
// destroying the very credential used to prove ownership. Other origins
// and all sessions are revoked. Check both account and key-set revisions.
fn rotate_with_passkeys(st:&Store,origin:&str,old:&str,new:&OwnerAccount,previous:Option<&str>,keys:&[Passkey])->Result<()>{
    ensure!(!keys.is_empty()&&keys.len()<=LIMIT,"invalid key set");
    let mut c=st.0.lock().map_err(|_|anyhow::anyhow!("store unavailable"))?;
    c.transaction::<(),anyhow::Error,_>(|c|{
        let old_keys=sql_query("SELECT payload AS value FROM dashboard_passkeys WHERE origin=? AND epoch=?").bind::<Text,_>(origin).bind::<Text,_>(epoch(old)).load::<TextRow>(c)?.pop();
        ensure!(old_keys.as_ref().map(|r|r.value.as_str())==previous,"passkeys changed");
        ensure!(sql_query("UPDATE dashboard_owner SET salt=?,hash=?,session_key=? WHERE id=1 AND session_key=?").bind::<Text,_>(&new.salt).bind::<Text,_>(&new.hash).bind::<Text,_>(&new.session_key).bind::<Text,_>(old).execute(c)?==1,"owner changed");
        sql_query("DELETE FROM dashboard_sessions").execute(c)?;
        sql_query("DELETE FROM dashboard_passkeys").execute(c)?;
        sql_query("DELETE FROM dashboard_recovery_key").execute(c)?;
        sql_query("INSERT INTO dashboard_passkeys(origin,epoch,payload) VALUES(?,?,?)").bind::<Text,_>(origin).bind::<Text,_>(epoch(&new.session_key)).bind::<Text,_>(serde_json::to_string(keys)?).execute(c)?;
        Ok(())
    })
}
fn pending(origin:&str,k:&str,session:Option<String>,ceremony:Ceremony)->Result<String>{
    PENDING.lock().map_err(|_|anyhow::anyhow!("challenge unavailable"))?.insert(Pending{at:Instant::now(),origin:origin.to_owned(),epoch:epoch(k),owner_session:session,ceremony})
}
fn consume(a:&Value,origin:&str,k:&str,session:Option<&str>)->Result<Ceremony>{
    PENDING.lock().map_err(|_|anyhow::anyhow!("challenge unavailable"))?.take(a["challenge_id"].as_str().context("challenge id required")?,origin,&epoch(k),session,Instant::now())
}
async fn reauth(account:&OwnerAccount,a:&Value)->Result<()>{
    let account=account.clone();
    let password=a["password"].as_str().context("password required")?.to_owned();
    ensure!(tokio::task::spawn_blocking(move||verify_password(&account,&password)).await?,"invalid credentials");Ok(())
}
pub(super) async fn handle(s:&App,a:&Value,origin:&str,account:Option<&OwnerAccount>,session:bool,old:Option<&str>)->Result<Response>{
    let w=webauthn(origin)?;
    let account=account.context("owner not configured")?;
    let k=account.session_key.as_str();
    let action=a["action"].as_str().unwrap_or("");
    // Public passkey attempts cannot consume the validated-owner password lane.
    if action.starts_with("passkey_register_"){ensure!(session,"session required");}
    let lane_name=if session{"owner"}else{"passkey"};
    let lane=if session{&AUTH_OWNER_LANE}else{&AUTH_PASSKEY_LANE};
    let mut lane=lane.try_lock().map_err(|_|anyhow::anyhow!("authentication busy"))?;
    lane.retain(|t|t.elapsed()<Duration::from_secs(60));
    ensure!(lane.len()<6,"too many attempts");
    ensure!(s.store.reserve_auth_attempt(lane_name,chrono::Utc::now().timestamp_millis())?,"too many attempts");
    lane.push(Instant::now());
    match action{
        "passkey_register_begin"=>{
            ensure!(session,"session required");reauth(account,a).await?;
            let (_,keys)=load(&s.store,origin,k)?;
            ensure!(keys.len()<LIMIT,"passkey limit");
            let mut uid=[0u8;16];uid.copy_from_slice(&Sha256::digest(format!("bea-owner:{origin}:{k}").as_bytes())[..16]);
            let (options,state)=w.start_passkey_registration(Uuid::from_bytes(uid),"owner","Bea owner",Some(keys.iter().map(|key|key.cred_id().clone()).collect()))?;
            let id=pending(origin,k,Some(digest(old.context("session cookie")?)),Ceremony::Register(state))?;
            Ok(response(StatusCode::OK,json!({"challenge_id":id,"options":options})))
        }
        "passkey_register_finish"=>{
            ensure!(session,"session required");
            let binding=digest(old.context("session cookie")?);
            let Ceremony::Register(state)=consume(a,origin,k,Some(&binding))? else{bail!("wrong challenge kind")};
            let credential:RegisterPublicKeyCredential=serde_json::from_value(a["credential"].clone())?;
            let passkey=w.finish_passkey_registration(&credential,&state)?;
            let (raw,mut keys)=load(&s.store,origin,k)?;
            ensure!(!keys.iter().any(|key|key.cred_id()==passkey.cred_id()),"duplicate credential");
            keys.push(passkey);save_with_session(&s.store,origin,k,raw.as_deref(),&keys,Some(&binding))?;
            let _=s.store.clear_auth_attempts(lane_name);lane.clear();
            Ok(response(StatusCode::OK,json!({"ok":true,"passkey_count":keys.len()})))
        }
        "passkey_login_begin"|"passkey_recover_begin"=>{
            let (_,keys)=load(&s.store,origin,k)?;
            ensure!(!keys.is_empty(),"no passkey");
            let (options,state)=w.start_passkey_authentication(&keys)?;
            let ceremony=if action=="passkey_recover_begin"{Ceremony::Recover(state)}else{Ceremony::Authenticate(state)};
            let id=pending(origin,k,None,ceremony)?;
            Ok(response(StatusCode::OK,json!({"challenge_id":id,"options":options})))
        }
        "passkey_login_finish"|"passkey_recover_finish"=>{
            let recovering=action=="passkey_recover_finish";
            let state=match (recovering,consume(a,origin,k,None)?){
                (true,Ceremony::Recover(state))|(false,Ceremony::Authenticate(state))=>state,
                _=>bail!("wrong challenge kind")
            };
            let credential:PublicKeyCredential=serde_json::from_value(a["credential"].clone())?;
            let result=w.finish_passkey_authentication(&credential,&state)?;
            ensure!(result.user_verified(),"user verification required");
            let (raw,mut keys)=load(&s.store,origin,k)?;
            let key=keys.iter_mut().find(|key|key.cred_id()==result.cred_id()).context("credential revoked")?;
            ensure!(key.update_credential(&result).is_some(),"invalid credential update");
            let next=if recovering{
                let password=a["password"].as_str().context("password required")?.to_owned();
                ensure!(password_valid(&password),"password_length");
                let new=tokio::task::spawn_blocking(move||make_account(&password)).await??;
                rotate_with_passkeys(&s.store,origin,k,&new,raw.as_deref(),&keys)?;
                new.session_key
            }else{save(&s.store,origin,k,raw.as_deref(),&keys)?;k.to_owned()};
            // dashboard_issue verifies the owner epoch inside the write transaction.
            let token=s.store.dashboard_issue(origin,&next,old)?;
            let _=s.store.clear_auth_attempts(lane_name);lane.clear();
            let mut r=response(StatusCode::OK,json!({"ok":true,"expires_in":TTL}));
            r.headers_mut().insert(header::SET_COOKIE,header::HeaderValue::from_str(&format!("{COOKIE}={token}; Max-Age={TTL}; Path=/; Secure; HttpOnly; SameSite=Strict"))?);
            if pin_mode(&next){r.headers_mut().append(header::SET_COOKIE,header::HeaderValue::from_str(&format!("{DEVICE_COOKIE}={}; Max-Age=31536000; Path=/; Secure; HttpOnly; SameSite=Strict",device_token(&next,origin)))?);}
            else{r.headers_mut().append(header::SET_COOKIE,header::HeaderValue::from_static("__Host-copilot_device=; Max-Age=0; Path=/; Secure; HttpOnly; SameSite=Strict"));}
            Ok(r)
        }
        _=>bail!("unknown passkey action")
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn registration(at:Instant)->Pending{
        let origin="https://bea.example.test";
        let (_,state)=build(origin).unwrap().start_passkey_registration(Uuid::from_bytes([1;16]),"owner","Owner",None).unwrap();
        Pending{at,origin:origin.into(),epoch:"epoch".into(),owner_session:Some("session".into()),ceremony:Ceremony::Register(state)}
    }
    #[test]fn secure_origin_only(){
        assert!(build("https://bea.example.test").is_ok());
        assert!(build("http://bea.example.test").is_err());
        assert!(build("https://bea.example.test/path").is_err());
    }
    #[test]fn one_time_and_session_bound(){
        let at=Instant::now();let mut p=Pool::default();
        let id=p.insert(registration(at)).unwrap();
        assert!(p.take(&id,"https://bea.example.test","epoch",Some("wrong"),at).is_err());
        assert!(p.take(&id,"https://bea.example.test","epoch",Some("session"),at).is_err());
        let id=p.insert(registration(at)).unwrap();
        assert!(p.take(&id,"https://bea.example.test","epoch",Some("session"),at).is_ok());
        assert!(p.take(&id,"https://bea.example.test","epoch",Some("session"),at).is_err());
    }
    #[test]fn expired_challenge_and_old_epoch_rejected(){
        let at=Instant::now();let mut p=Pool::default();
        let id=p.insert(registration(at)).unwrap();
        assert!(p.take(&id,"https://bea.example.test","epoch",Some("session"),at+CHALLENGE_TTL).is_err());
        let id=p.insert(registration(at)).unwrap();
        assert!(p.take(&id,"https://bea.example.test","new",Some("session"),at).is_err());
    }
    #[test]fn cryptographic_roundtrip_persistence_and_revocation(){
        use webauthn_authenticator_rs::{WebauthnAuthenticator,softpasskey::SoftPasskey};
        let origin="https://bea.example.test";
        let url=Url::parse(origin).unwrap();
        let w=build(origin).unwrap();
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        let account=make_account("fixture owner long password").unwrap();
        assert!(st.save_owner_account(&account,None).unwrap());
        let k=&account.session_key;
        let mut authenticator=WebauthnAuthenticator::new(SoftPasskey::new(true));
        let (options,state)=w.start_passkey_registration(Uuid::from_bytes([1;16]),"owner","Owner",None).unwrap();
        let response=authenticator.do_registration(url.clone(),options).unwrap();
        let passkey=w.finish_passkey_registration(&response,&state).unwrap();
        save(&st,origin,k,None,&[passkey]).unwrap();
        let (raw,mut keys)=load(&st,origin,k).unwrap();
        let (options,state)=w.start_passkey_authentication(&keys).unwrap();
        let response=authenticator.do_authentication(url,options).unwrap();
        let result=w.finish_passkey_authentication(&response,&state).unwrap();
        assert!(result.user_verified());
        assert!(keys[0].update_credential(&result).is_some());
        save(&st,origin,k,raw.as_deref(),&keys).unwrap();
        let (_,fresh_state)=w.start_passkey_authentication(&keys).unwrap();
        assert!(w.finish_passkey_authentication(&response,&fresh_state).is_err());
        assert!(load(&st,"https://other.example.test",k).unwrap().1.is_empty());
        let session=st.dashboard_issue(origin,k,None).unwrap();
        let replacement=make_account("replacement fixture password").unwrap();
        assert!(st.save_owner_account(&replacement,Some(k)).unwrap());
        assert!(load(&st,origin,k).unwrap().1.is_empty());
        assert!(!st.dashboard_valid(origin,k,Some(&session)).unwrap());
        assert!(st.dashboard_issue(origin,k,None).is_err());
        assert!(save(&st,origin,k,None,&keys).is_err());
    }

}

#[cfg(test)]mod revoked_registration_tests{use super::*;#[test]fn revoked_session_cannot_commit_registration(){let s=Store::open(std::path::Path::new(":memory:")).unwrap();let a=make_account("fixture owner long password").unwrap();assert!(s.save_owner_account(&a,None).unwrap());let origin="https://bea.example.test";let token=s.dashboard_issue(origin,&a.session_key,None).unwrap();s.dashboard_revoke(origin,Some(&token)).unwrap();assert!(save_with_session(&s,origin,&a.session_key,None,&[],Some(&digest(&token))).is_err());}}
