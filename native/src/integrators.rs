//! Scoped integration identities for a single WhatsApp owner.
//! Owner-controlled files store only token digests; read on each admission for revocation.
use crate::store::Store;
use diesel::{prelude::*,sql_query,sql_types::{Text,BigInt}};
use serde::{Deserialize,Serialize};
use serde_json::{Value,json};
use sha2::{Sha256,Digest};
use std::{path::Path,io::Read,os::unix::fs::{OpenOptionsExt,MetadataExt}};
use subtle::ConstantTimeEq;
use anyhow::{Result,ensure};

const MAX_CONFIG:u64=32*1024;
const SCOPES:[&str;7]=["status","messages:read","messages:send","media:read","media:send","webhooks:status","usage"];
#[derive(Clone,Debug)]
pub(crate) struct Principal{
    pub id:String,pub grants:Vec<String>,pub scopes:Vec<String>,pub daily_limit:i64,pub managed:bool,
}
impl Principal{
    pub fn allows(&self,scope:&str)->bool{self.scopes.iter().any(|s|s==scope)}
    pub fn chat(&self,chat:&str)->bool{self.grants.iter().any(|s|s==chat)}
}
#[derive(Deserialize,Serialize)]
#[serde(deny_unknown_fields)]
struct Record{digest:String,enabled:bool,scopes:Vec<String>,chats:Vec<String>,daily_limit:i64,expires_unix:Option<i64>}
fn hex(s:&str,n:usize)->bool{s.len()==n&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))}
fn digest(s:&str)->String{format!("{:x}",Sha256::digest(s.as_bytes()))}
fn valid_id(id:&str)->bool{hex(id,16)}
fn parse_token(raw:&str)->Option<(&str,&str)>{
    let (id,secret)=raw.strip_prefix("bea_")?.split_once('.')?;
    (valid_id(id)&&hex(secret,64)).then_some((id,secret))
}
fn valid_record(r:&Record,now:i64)->bool{
    r.enabled&&hex(&r.digest,64)&&(1..=100_000).contains(&r.daily_limit)
        &&r.scopes.len()<=SCOPES.len()&&r.scopes.iter().all(|v|SCOPES.contains(&v.as_str()))
        &&r.chats.len()<=100&&r.chats.iter().all(|v|v.len()<=128&&super::rest_api::canonical_chat(v).as_deref()==Some(v.as_str()))
        &&r.expires_unix.is_none_or(|t|t>now)
}
fn private_directory(root:&Path,create:bool)->Result<std::path::PathBuf>{
    use std::os::unix::fs::DirBuilderExt;
    let dir=root.join("rest-integrators");
    if create{
        match std::fs::DirBuilder::new().mode(0o700).create(&dir){
            Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.into())
        }
    }
    let dm=std::fs::symlink_metadata(&dir)?;
    ensure!(dm.is_dir()&&dm.mode()&0o077==0,"invalid integration directory");
    Ok(dir)
}
fn read_record(dir:&Path,id:&str)->Result<Record>{
    ensure!(valid_id(id),"invalid integration identity");
    let file=std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(dir.join(format!("{id}.json")))?;
    let meta=file.metadata()?;
    ensure!(meta.is_file()&&meta.mode()&0o077==0&&meta.len()<=MAX_CONFIG,"invalid integration record");
    let mut bytes=Vec::new();file.take(MAX_CONFIG+1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64<=MAX_CONFIG,"invalid integration record");
    Ok(serde_json::from_slice(&bytes)?)
}
pub(crate) fn authenticate(root:&Path,raw:&str,now:i64)->Option<Principal>{
    let (id,_)=parse_token(raw)?;
    let dir=private_directory(root,false).ok()?;
    let r=read_record(&dir,id).ok()?;
    if !valid_record(&r,now)||!bool::from(digest(raw).as_bytes().ct_eq(r.digest.as_bytes())){return None}
    Some(Principal{id:id.into(),grants:r.chats,scopes:r.scopes,daily_limit:r.daily_limit,managed:true})
}
// Webhooks are separately owner-configured and may expose only exact chats
// readable by the currently active integration. No bearer token is needed by
// this internal admission check; revocation/expiry is re-read from disk.
pub(crate) fn webhook_grants(root:&Path,id:&str,now:i64)->Option<Vec<String>>{
    let dir=private_directory(root,false).ok()?;
    let r=read_record(&dir,id).ok()?;
    if !valid_record(&r,now)||!r.scopes.iter().any(|s|s=="messages:read")||!r.scopes.iter().any(|s|s=="webhooks:status"){return None}
    Some(r.chats)
}
// Owner-only management. Same private record format and flock as the CLI.
// Tokens appear only in the create/rotate response, never in the listing.
fn random_hex<const N:usize>()->Result<String>{
    use ring::rand::{SecureRandom,SystemRandom};
    let mut bytes=[0u8;N];
    SystemRandom::new().fill(&mut bytes).map_err(|_|anyhow::anyhow!("random generator unavailable"))?;
    Ok(bytes.iter().map(|b|format!("{b:02x}")).collect())
}
fn write_record(dir:&Path,id:&str,r:&Record)->Result<()>{
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    ensure!(valid_id(id),"invalid integration identity");
    let payload=serde_json::to_vec(r)?;
    ensure!(payload.len() as u64<=MAX_CONFIG,"integration record too large");
    let mut tmp=tempfile::NamedTempFile::new_in(dir)?;
    tmp.as_file().set_permissions(std::fs::Permissions::from_mode(0o600))?;
    tmp.write_all(&payload)?;tmp.as_file().sync_all()?;
    tmp.persist(dir.join(format!("{id}.json"))).map_err(|e|e.error)?;
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}
fn ids(dir:&Path)->Result<Vec<String>>{
    let mut ids=Vec::new();
    for item in std::fs::read_dir(dir)?{
        let item=item?;let name=item.file_name();
        if let Some(id)=name.to_str().and_then(|n|n.strip_suffix(".json")).filter(|id|valid_id(id)){
            ensure!(ids.len()<100,"integration record capacity");
            ids.push(id.to_owned());
        }
    }
    ids.sort();Ok(ids)
}
// Guardian reads and validates the registry; malformed entries stay fail-closed.
// Expired tokens cannot be used even before this maintenance cycle.
pub(crate) fn guardian_health(root:&Path,now:i64)->Result<Value>{
    let configured=std::env::var("V15_REST_INTEGRATORS").as_deref()==Ok("1");
    let dir=match private_directory(root,false){Ok(d)=>d,Err(e) if !configured&&!root.join("rest-integrators").exists()=>return Ok(json!({"configured":false,"valid":0,"expired":0,"revoked":0,"invalid":0})),Err(e)=>return Err(e)};
    let(mut valid,mut expired,mut revoked,mut invalid)=(0,0,0,0);
    for id in ids(&dir)?{match read_record(&dir,&id){
        Ok(r) if !r.enabled=>revoked+=1,
        Ok(r) if r.expires_unix.is_some_and(|t|t<=now)=>expired+=1,
        Ok(r) if valid_record(&r,now)&&(!r.scopes.iter().any(|scope|scope.starts_with("messages:")||scope.starts_with("media:"))||!r.chats.is_empty())=>valid+=1,
        _=>invalid+=1,
    }}
    Ok(json!({"configured":configured,"valid":valid,"expired":expired,"revoked":revoked,"invalid":invalid,"secrets_returned":false}))
}
pub(crate) fn admin(root:&Path,a:&Value,now:i64)->Result<Value>{
    use anyhow::Context;
    let action=a["action"].as_str().context("missing integration action")?;
    ensure!(matches!(action,"integrator_list"|"integrator_create"|"integrator_rotate"|"integrator_revoke"),"invalid integration action");
    if action!="integrator_list"{ensure!(a["confirmed"]==true,"explicit confirmation required")}
    let dir=private_directory(root,true)?;
    let lock=std::fs::OpenOptions::new().read(true).write(true).create(true).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(dir.join(".admin.lock"))?;
    let meta=lock.metadata()?;
    ensure!(meta.is_file()&&meta.mode()&0o077==0,"invalid integration lock");
    fs2::FileExt::try_lock_exclusive(&lock).map_err(|_|anyhow::anyhow!("integration management busy"))?;
    let configured=std::env::var("V15_REST_INTEGRATORS").as_deref()==Ok("1");
    if action=="integrator_list"{
        let mut rows=Vec::new();
        for id in ids(&dir)?{
            let r=read_record(&dir,&id)?;
            rows.push(json!({"id":id,"enabled":r.enabled,"expired":r.expires_unix.is_some_and(|t|t<=now),"scopes":r.scopes,"chats":r.chats,"daily_limit":r.daily_limit,"expires_unix":r.expires_unix}));
        }
        return Ok(json!({"configured":configured,"items":rows,"scope_options":SCOPES,"tokens_returned":false}))
    }
    if action=="integrator_create"{
        ensure!(ids(&dir)?.len()<100,"integration record capacity");
        let scopes:Vec<String>=serde_json::from_value(a["scopes"].clone())?;
        let chats:Vec<String>=serde_json::from_value(a["chats"].clone())?;
        let days=a["days"].as_i64().filter(|v|(1..=365).contains(v)).context("invalid integration expiry")?;
        let daily_limit=a["daily_limit"].as_i64().context("invalid quota")?;
        let id=random_hex::<8>()?;
        ensure!(!dir.join(format!("{id}.json")).exists(),"integration identity collision");
        let token=format!("bea_{id}.{}",random_hex::<32>()?);
        let mut scopes=scopes;scopes.sort();scopes.dedup();
        let mut chats=chats;chats.sort();chats.dedup();
        let r=Record{digest:digest(&token),enabled:true,scopes,chats,daily_limit,expires_unix:Some(now+days*86400)};
        ensure!(!r.scopes.is_empty()&&valid_record(&r,now),"invalid integration permissions");
        ensure!(!r.scopes.iter().any(|scope|scope.starts_with("messages:")||scope.starts_with("media:"))||!r.chats.is_empty(),"exact chat grants required");
        write_record(&dir,&id,&r)?;
        return Ok(json!({"id":id,"token":token,"shown_once":true,"configured":configured}))
    }
    let id=a["id"].as_str().filter(|s|valid_id(s)).context("invalid integration identity")?;
    let mut r=read_record(&dir,id)?;
    if action=="integrator_revoke"{
        r.enabled=false;write_record(&dir,id,&r)?;
        return Ok(json!({"id":id,"revoked":true}))
    }
    ensure!(valid_record(&r,now),"integration revoked or expired");
    let token=format!("bea_{id}.{}",random_hex::<32>()?);r.digest=digest(&token);
    write_record(&dir,id,&r)?;
    Ok(json!({"id":id,"token":token,"shown_once":true,"configured":configured}))
}
pub(crate) fn init(c:&mut SqliteConnection)->QueryResult<()>{
    sql_query("CREATE TABLE IF NOT EXISTS rest_usage(integrator TEXT NOT NULL,day INTEGER NOT NULL,scope TEXT NOT NULL,n INTEGER NOT NULL,PRIMARY KEY(integrator,day,scope))").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS rest_usage_day ON rest_usage(day)").execute(c)?;
    Ok(())
}
#[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}
fn total(c:&mut SqliteConnection,id:&str,day:i64)->QueryResult<i64>{
    Ok(sql_query("SELECT COALESCE(SUM(n),0) AS n FROM rest_usage WHERE integrator=? AND day=?")
       .bind::<Text,_>(id).bind::<BigInt,_>(day).get_result::<Count>(c)?.n)
}
pub(crate) fn reserve(st:&Store,p:&Principal,scope:&str,day:i64)->Result<bool>{
    ensure!(p.managed&&valid_id(&p.id)&&SCOPES.contains(&scope),"invalid integration identity");
    let mut c=st.0.lock()?;
    c.transaction::<_,anyhow::Error,_>(|c|{
        if total(c,&p.id,day)? >= p.daily_limit{return Ok(false)}
        sql_query("INSERT INTO rest_usage(integrator,day,scope,n) VALUES(?,?,?,1) ON CONFLICT(integrator,day,scope) DO UPDATE SET n=n+1")
            .bind::<Text,_>(&p.id).bind::<BigInt,_>(day).bind::<Text,_>(scope).execute(c)?;
        sql_query("DELETE FROM rest_usage WHERE day<?").bind::<BigInt,_>(day-90).execute(c)?;
        Ok(true)
    })
}
pub(crate) fn usage(st:&Store,p:&Principal,day:i64)->Result<Value>{
    #[derive(QueryableByName)]struct Row{#[diesel(sql_type=Text)]scope:String,#[diesel(sql_type=BigInt)]n:i64}
    let mut c=st.read()?;
    let rows=sql_query("SELECT scope,n FROM rest_usage WHERE integrator=? AND day=? ORDER BY scope")
        .bind::<Text,_>(&p.id).bind::<BigInt,_>(day).load::<Row>(&mut *c)?;
    let count=rows.iter().map(|r|r.n).sum::<i64>();
    Ok(json!({"integration_id":p.id,"utc_day":day,"requests_admitted":count,"daily_limit":p.daily_limit,"remaining":(p.daily_limit-count).max(0),
       "by_scope":rows.into_iter().map(|r|json!({"scope":r.scope,"requests":r.n})).collect::<Vec<_>>(),"billing_verified":false}))
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn token_shape(){
        let token=format!("bea_{}.{}","a".repeat(16),"b".repeat(64));
        assert!(parse_token(&token).is_some());
        assert!(parse_token("bea_../../x.secret").is_none());
        assert!(parse_token(&format!("bea_{}.{}","a".repeat(16),"B".repeat(64))).is_none());
    }
    #[test]fn quota_isolated(){
        let st=Store::open(Path::new(":memory:")).unwrap();
        let mut p=Principal{id:"a".repeat(16),grants:vec![],scopes:vec!["status".into()],daily_limit:2,managed:true};
        assert!(reserve(&st,&p,"status",100).unwrap());
        assert!(reserve(&st,&p,"status",100).unwrap());
        assert!(!reserve(&st,&p,"status",100).unwrap());
        assert_eq!(usage(&st,&p,100).unwrap()["requests_admitted"],2);
        p.id="b".repeat(16);assert!(reserve(&st,&p,"status",100).unwrap());
        assert_eq!(usage(&st,&p,100).unwrap()["requests_admitted"],1);
        assert!(reserve(&st,&p,"status",101).unwrap());
    }
    #[test]fn revocation_and_expiry(){
        use std::os::unix::fs::PermissionsExt;
        let temp=tempfile::tempdir().unwrap();
        let dir=temp.path().join("rest-integrators");std::fs::create_dir(&dir).unwrap();
        std::fs::set_permissions(&dir,std::fs::Permissions::from_mode(0o700)).unwrap();
        let id="c".repeat(16);let token=format!("bea_{id}.{}","d".repeat(64));let path=dir.join(format!("{id}.json"));
        let mut r=json!({"digest":digest(&token),"enabled":true,"scopes":["status"],"chats":[],"daily_limit":10,"expires_unix":200});
        let write=|v:&Value|{std::fs::write(&path,v.to_string()).unwrap();std::fs::set_permissions(&path,std::fs::Permissions::from_mode(0o600)).unwrap();};
        write(&r);assert!(authenticate(temp.path(),&token,100).is_some());assert!(authenticate(temp.path(),&token,200).is_none());
        r["enabled"]=json!(false);write(&r);assert!(authenticate(temp.path(),&token,100).is_none());
    }
}

#[cfg(test)]mod dashboard_admin_tests{use super::*;
#[test]fn owner_admin_lifecycle_never_lists_secrets(){let root=tempfile::tempdir().unwrap();let at=100;let create=json!({"action":"integrator_create","confirmed":true,"scopes":["status","messages:read"],"chats":["123@lid"],"days":30,"daily_limit":50});let mut denied=create.clone();denied["confirmed"]=json!(false);assert!(admin(root.path(),&denied,at).is_err());let mut denied=create.clone();denied["chats"]=json!(["*"]);assert!(admin(root.path(),&denied,at).is_err());let v=admin(root.path(),&create,at).unwrap();let id=v["id"].as_str().unwrap();let token=v["token"].as_str().unwrap();assert!(authenticate(root.path(),token,at).unwrap().chat("123@lid"));let listed=admin(root.path(),&json!({"action":"integrator_list"}),at).unwrap();assert_eq!(listed["items"][0]["id"],id);assert!(!listed.to_string().contains(token));assert!(!listed.to_string().contains(&digest(token)));let rotated=admin(root.path(),&json!({"action":"integrator_rotate","confirmed":true,"id":id}),at).unwrap();let next=rotated["token"].as_str().unwrap();assert!(authenticate(root.path(),token,at).is_none());assert!(authenticate(root.path(),next,at).is_some());admin(root.path(),&json!({"action":"integrator_revoke","confirmed":true,"id":id}),at).unwrap();assert!(authenticate(root.path(),next,at).is_none());assert!(admin(root.path(),&json!({"action":"integrator_rotate","confirmed":true,"id":id}),at).is_err());}}
