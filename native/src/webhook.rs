//! Bounded, opt-in webhook outbox. Only metadata of newly stored, live inbound
//! messages in explicitly granted chats; no text, media or credentials in payloads.
use crate::store::Store;
use diesel::{prelude::*,sql_query,sql_types::{Text,BigInt,Integer}};
use serde_json::{json,Value};
use sha2::{Sha256,Digest};
use std::{sync::Arc,time::Duration};
use ring::hmac;
use anyhow::{Result,ensure,Context};
use std::{path::{Path,PathBuf},io::{Read,Write},os::unix::fs::{OpenOptionsExt,MetadataExt,PermissionsExt,DirBuilderExt}};

const MAX_PENDING:i64=1000;
const MAX_ATTEMPTS:i32=8;
fn public_ip(ip:std::net::IpAddr)->bool{
    use std::net::IpAddr;
    match ip{
        IpAddr::V4(v)=>{
            let [a,b,c,_]=v.octets();
            !(a==0||a==10||a==127||a>=224
            ||(a==100&&(64..=127).contains(&b))||(a==169&&b==254)
            ||(a==172&&(16..=31).contains(&b))||(a==192&&b==168)
            ||(a==192&&b==0&&(c==0||c==2))||(a==192&&b==88&&c==99)
            ||(a==198&&(b==18||b==19))||(a==198&&b==51&&c==100)
            ||(a==203&&b==0&&c==113))
        },
        IpAddr::V6(v)=>{
            let s=v.segments();
            // Only native global unicast; exclude transition, documentation and
            // protocol-assignment ranges. Mapped, ULA, link-local and multicast fail.
            s[0]&0xe000==0x2000
            &&!(s[0]==0x2001&&s[1]<0x0200)
            &&!(s[0]==0x2001&&s[1]==0x0db8)
            &&s[0]!=0x2002&&s[0]!=0x3fff
        }
    }
}
fn valid_destination(url:&reqwest::Url)->bool{
    if url.scheme()!="https"||!url.username().is_empty()||url.password().is_some()||url.fragment().is_some()||url.query().is_some(){return false}
    let Some(host)=url.host_str()else{return false};
    let host=host.trim_matches(|c|c=='['||c==']');
    if let Ok(ip)=host.parse::<std::net::IpAddr>(){return public_ip(ip)}
    let h=host.trim_end_matches('.').to_ascii_lowercase();
    h.contains('.')&&!["localhost","local","internal","localdomain","home.arpa","invalid","test","onion"].iter().any(|suffix|h==*suffix||h.ends_with(&format!(".{suffix}")))
}
fn checked_addresses(addrs:Vec<std::net::SocketAddr>)->Result<Vec<std::net::SocketAddr>>{
    ensure!(!addrs.is_empty()&&addrs.len()<=32&&addrs.iter().all(|a|public_ip(a.ip())),"unsafe webhook destination");
    Ok(addrs)
}
async fn pinned_client(url:&reqwest::Url)->Result<reqwest::Client>{
    ensure!(valid_destination(url),"unsafe webhook destination");
    let host=url.host_str().context("missing webhook host")?;
    let port=url.port_or_known_default().context("missing webhook port")?;
    let mut builder=reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(10)).pool_max_idle_per_host(0);
    // IP literals have already been checked; DNS names are resolved once and
    // pinned in the client (normal TLS certificate validation remains active).
    if host.trim_matches(|c|c=='['||c==']').parse::<std::net::IpAddr>().is_err(){
        let addrs=tokio::time::timeout(Duration::from_secs(3),tokio::net::lookup_host((host,port))).await??.collect::<Vec<_>>();
        let addrs=checked_addresses(addrs)?;
        builder=builder.resolve_to_addrs(host,&addrs);
    }
    Ok(builder.build()?)
}
struct Config{url:reqwest::Url,destination:String,key:String,grants:String,integrator:Option<String>}
fn config()->Option<Config>{
    if std::env::var("V15_WEBHOOK_ENABLED").as_deref()!=Ok("1"){return None}
    let url=reqwest::Url::parse(&std::env::var("V15_WEBHOOK_URL").ok()?).ok()?;
    if !valid_destination(&url){return None}
    let key=std::env::var("V15_WEBHOOK_SECRET").ok()?;
    if !(32..=512).contains(&key.len())||!key.bytes().all(|b|b.is_ascii_graphic()){return None}
    let destination=format!("{:x}",Sha256::digest(url.as_str().as_bytes()));
    let grants=std::env::var("V15_WEBHOOK_ALLOWED_CHATS").unwrap_or_default();
    Some(Config{url,destination,key,grants,integrator:None})
}
#[derive(serde::Deserialize,serde::Serialize,Clone)]
#[serde(deny_unknown_fields)]
struct ManagedConfig{id:String,url:String,secret:String,chats:Vec<String>,#[serde(default)] revision:Option<String>}
fn managed_configs(raw:&str,root:&std::path::Path,now:i64)->Vec<Config>{
    if raw.len()>64*1024{return vec![]}
    let Ok(rows)=serde_json::from_str::<Vec<ManagedConfig>>(raw)else{return vec![]};
    if rows.len()>16{return vec![]}
    let mut ids=std::collections::HashSet::new();
    if rows.iter().any(|r|!ids.insert(r.id.as_str())){return vec![]}
    rows.into_iter().filter_map(|r|{
        let url=reqwest::Url::parse(&r.url).ok()?;
        if !valid_destination(&url)||r.url.len()>2048||!(32..=512).contains(&r.secret.len())||!r.secret.bytes().all(|b|b.is_ascii_graphic())||r.chats.len()>100{return None}
        let granted=crate::integrators::webhook_grants(root,&r.id,now)?;
        if r.chats.is_empty()||r.chats.iter().any(|j|!granted.contains(j)){return None}
        let destination=if let Some(revision)=&r.revision{format!("{:x}",Sha256::digest(format!("managed:{}:{}:{revision}",r.id,url.as_str()).as_bytes()))}else{managed_destination(&r.id,&url)};
        Some(Config{url,destination,key:r.secret,grants:r.chats.join(","),integrator:Some(r.id)})
    }).collect()
}
fn managed_destination(id:&str,url:&reqwest::Url)->String{
    format!("{:x}",Sha256::digest(format!("managed:{id}:{}",url.as_str()).as_bytes()))
}
// A private file takes precedence over legacy environment configuration. Empty
// is authoritative; a malformed file fails closed, never falls back to env.
fn config_dir(root:&Path,create:bool)->Result<PathBuf>{
    let dir=root.join("webhooks");
    if create{match std::fs::DirBuilder::new().mode(0o700).create(&dir){Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{},Err(e)=>return Err(e.into())}}
    let m=std::fs::symlink_metadata(&dir)?;
    ensure!(m.is_dir()&&m.mode()&0o077==0,"invalid webhook directory");Ok(dir)
}
fn raw_managed(root:&Path,legacy:Option<&str>)->Result<String>{
    let path=root.join("webhooks/config.json");
    match std::fs::symlink_metadata(root.join("webhooks")){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(legacy.unwrap_or("[]").into()),
        Err(e)=>return Err(e.into()),Ok(_)=>{config_dir(root,false)?;}
    }
    let file=match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(&path){
        Ok(f)=>f,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>return Ok(legacy.unwrap_or("[]").into()),Err(e)=>return Err(e.into())
    };
    let m=file.metadata()?;ensure!(m.is_file()&&m.mode()&0o077==0&&m.len()<=64*1024,"invalid webhook file");
    let mut raw=String::new();file.take(64*1024+1).read_to_string(&mut raw)?;
    ensure!(raw.len()<=64*1024,"webhook configuration too large");Ok(raw)
}
fn persist_managed(dir:&Path,rows:&[ManagedConfig])->Result<()>{
    let raw=serde_json::to_vec(rows)?;
    ensure!(raw.len()<=64*1024&&rows.len()<=16,"webhook configuration capacity");
    let mut tmp=tempfile::NamedTempFile::new_in(dir)?;
    tmp.as_file().set_permissions(std::fs::Permissions::from_mode(0o600))?;
    tmp.write_all(&raw)?;tmp.as_file().sync_all()?;
    tmp.persist(dir.join("config.json")).map_err(|e|e.error)?;
    std::fs::File::open(dir)?.sync_all()?;Ok(())
}
fn random_secret()->Result<String>{
    use ring::rand::{SystemRandom,SecureRandom};
    let mut bytes=[0u8;32];SystemRandom::new().fill(&mut bytes).map_err(|_|anyhow::anyhow!("random generator unavailable"))?;
    Ok(bytes.iter().map(|b|format!("{b:02x}")).collect())
}
fn admin_inner(root:&Path,a:&Value,now:i64,legacy:Option<&str>)->Result<Value>{
    let action=a["action"].as_str().context("missing webhook action")?;
    ensure!(matches!(action,"integrator_webhook_list"|"integrator_webhook_save"|"integrator_webhook_remove"),"invalid webhook action");
    if action!="integrator_webhook_list"{ensure!(a["confirmed"]==true,"explicit confirmation required");}
    let dir=config_dir(root,true)?;
    let lock=std::fs::OpenOptions::new().read(true).write(true).create(true).mode(0o600).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(dir.join(".admin.lock"))?;
    let m=lock.metadata()?;ensure!(m.is_file()&&m.mode()&0o077==0,"invalid webhook lock");
    fs2::FileExt::try_lock_exclusive(&lock).map_err(|_|anyhow::anyhow!("webhook management busy"))?;
    let raw=raw_managed(root,legacy)?;
    ensure!(raw.len()<=64*1024,"webhook configuration too large");
    let mut rows:Vec<ManagedConfig>=serde_json::from_str(&raw).context("invalid existing webhook configuration")?;
    ensure!(rows.len()<=16,"webhook configuration capacity");
    if action=="integrator_webhook_list"{
        let active=managed_configs(&raw,root,now);
        return Ok(json!({"items":rows.iter().map(|r|json!({"id":r.id,"url":r.url,"chats":r.chats,"active":active.iter().any(|c|c.integrator.as_deref()==Some(r.id.as_str()))})).collect::<Vec<_>>(),"enabled":std::env::var("V15_WEBHOOK_ENABLED").as_deref()==Ok("1")&&std::env::var("V15_REST_INTEGRATORS").as_deref()==Ok("1")}));
    }
    let id=a["id"].as_str().filter(|v|v.len()==16&&v.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))).context("invalid integration identity")?;
    rows.retain(|r|r.id!=id);
    if action=="integrator_webhook_remove"{persist_managed(&dir,&rows)?;return Ok(json!({"removed":true,"id":id}))}
    let url=a["url"].as_str().filter(|v|v.len()<=2048).context("HTTPS endpoint required")?;
    let chats:Vec<String>=serde_json::from_value(a["chats"].clone())?;
    let secret=random_secret()?;
    let row=ManagedConfig{id:id.into(),url:url.into(),secret:secret.clone(),chats,revision:Some(random_secret()?)};
    ensure!(managed_configs(&serde_json::to_string(&vec![row.clone()])?,root,now).len()==1,"invalid destination or chat grant");
    rows.push(row);persist_managed(&dir,&rows)?;
    Ok(json!({"id":id,"saved":true,"signing_secret":secret,"shown_once":true}))
}
pub(crate) fn admin(root:&Path,a:&Value,now:i64)->Result<Value>{
    admin_inner(root,a,now,std::env::var("V15_WEBHOOK_INTEGRATORS_JSON").ok().as_deref())
}
fn configs()->Vec<Config>{
    let mut out=config().into_iter().collect::<Vec<_>>();
    if std::env::var("V15_REST_INTEGRATORS").as_deref()==Ok("1")&&std::env::var("V15_WEBHOOK_ENABLED").as_deref()==Ok("1"){
        if let Ok(root)=std::env::var("V12_STATE_DIR"){
            let root=Path::new(&root);
            if let Ok(raw)=raw_managed(root,std::env::var("V15_WEBHOOK_INTEGRATORS_JSON").ok().as_deref()){
                out.extend(managed_configs(&raw,root,chrono::Utc::now().timestamp()));
            }
        }
    }
    out
}
fn granted(grants:&str,chat:&str)->bool{
    !chat.is_empty()&&grants.split(',').map(str::trim).any(|x|x==chat)
}
pub(crate) fn init(c:&mut SqliteConnection)->QueryResult<()>{
    sql_query("CREATE TABLE IF NOT EXISTS webhook_outbox(event_id TEXT PRIMARY KEY,destination TEXT NOT NULL,chat TEXT NOT NULL,message_id TEXT NOT NULL,created_ms INTEGER NOT NULL,attempts INTEGER NOT NULL DEFAULT 0,next_ms INTEGER NOT NULL,state TEXT NOT NULL DEFAULT 'pending',UNIQUE(destination,chat,message_id))").execute(c)?;
    sql_query("CREATE INDEX IF NOT EXISTS webhook_due ON webhook_outbox(destination,state,next_ms)").execute(c)?;
    sql_query("CREATE TABLE IF NOT EXISTS webhook_counters(name TEXT PRIMARY KEY,n INTEGER NOT NULL)").execute(c)?;
    Ok(())
}
#[derive(QueryableByName)]struct Count{#[diesel(sql_type=BigInt)]n:i64}
fn increment(c:&mut SqliteConnection,name:&str)->QueryResult<()>{
    sql_query("INSERT INTO webhook_counters(name,n) VALUES(?,1) ON CONFLICT(name) DO UPDATE SET n=n+1").bind::<Text,_>(name).execute(c)?;Ok(())
}
fn enqueue(c:&mut SqliteConnection,destination:&str,chat:&str,id:&str,now:i64)->QueryResult<()>{
    let count=sql_query("SELECT COUNT(*) AS n FROM webhook_outbox WHERE state='pending'").get_result::<Count>(c)?.n;
    if count>=MAX_PENDING{return increment(c,"capacity_dropped")}
    sql_query("INSERT OR IGNORE INTO webhook_outbox(event_id,destination,chat,message_id,created_ms,next_ms) VALUES(lower(hex(randomblob(16))),?,?,?,?,?)")
        .bind::<Text,_>(destination).bind::<Text,_>(chat).bind::<Text,_>(id).bind::<BigInt,_>(now).bind::<BigInt,_>(now).execute(c)?;
    Ok(())
}
pub(crate) fn enqueue_live(c:&mut SqliteConnection,chat:&str,id:&str)->QueryResult<()>{
    for cfg in configs(){
        if granted(&cfg.grants,chat){enqueue(c,&cfg.destination,chat,id,chrono::Utc::now().timestamp_millis())?;}
    }
    Ok(())
}
#[derive(QueryableByName)]
struct Event{
    #[diesel(sql_type=Text)]event_id:String,
    #[diesel(sql_type=Text)]chat:String,
    #[diesel(sql_type=Text)]message_id:String,
    #[diesel(sql_type=BigInt)]created_ms:i64,
    #[diesel(sql_type=Integer)]attempts:i32,
}
fn due(st:&Store,destination:&str,now:i64)->Result<Option<Event>>{
    let mut c=st.read()?;
    Ok(sql_query("SELECT event_id,chat,message_id,created_ms,attempts FROM webhook_outbox WHERE destination=? AND state='pending' AND next_ms<=? ORDER BY next_ms,event_id LIMIT 1")
        .bind::<Text,_>(destination).bind::<BigInt,_>(now).get_result::<Event>(&mut *c).optional()?)
}
fn payload(e:&Event)->Value{
    json!({"event_id":e.event_id,"type":"message.received","chat":e.chat,"message_id":e.message_id,"created_at_ms":e.created_ms})
}
fn signature(key:&str,ts:i64,body:&[u8])->String{
    let mut context=hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256,key.as_bytes()));
    context.update(ts.to_string().as_bytes());context.update(b".");context.update(body);
    context.sign().as_ref().iter().map(|b|format!("{b:02x}")).collect()
}
fn retry_delay(attempt:i32)->i64{(5i64*2i64.pow(attempt.clamp(0,8) as u32)).min(900)}
fn finish(st:&Store,e:&Event,success:bool,revoked:bool,now:i64)->Result<()>{
    let mut c=st.0.lock()?;
    c.transaction::<_,anyhow::Error,_>(|c|{
        if success{
            sql_query("DELETE FROM webhook_outbox WHERE event_id=?").bind::<Text,_>(&e.event_id).execute(c)?;
            increment(c,"delivered")?;
        }else if revoked||e.attempts+1>=MAX_ATTEMPTS{
            sql_query("UPDATE webhook_outbox SET state='dead',attempts=attempts+1 WHERE event_id=?").bind::<Text,_>(&e.event_id).execute(c)?;
            increment(c,if revoked{"revoked"}else{"exhausted"})?;
            sql_query("DELETE FROM webhook_outbox WHERE state='dead' AND event_id NOT IN (SELECT event_id FROM webhook_outbox WHERE state='dead' ORDER BY created_ms DESC,event_id DESC LIMIT 100)").execute(c)?;
        }else{
            sql_query("UPDATE webhook_outbox SET attempts=attempts+1,next_ms=? WHERE event_id=?")
                .bind::<BigInt,_>(now+retry_delay(e.attempts)*1000).bind::<Text,_>(&e.event_id).execute(c)?;
            increment(c,"retried")?;
        }
        Ok(())
    })
}
pub async fn run(store:Arc<Store>){
    if std::env::var("V15_WEBHOOK_ENABLED").as_deref()!=Ok("1"){return}

    let mut cursor=0usize;
    let mut prior:Option<Vec<String>>=None;
    loop{
        let configs=configs();
        let mut destinations=configs.iter().map(|c|c.destination.clone()).collect::<Vec<_>>();
        destinations.sort();
        if prior.as_ref()!=Some(&destinations){
            let st=store.clone();let live=destinations.clone();
            if matches!(tokio::task::spawn_blocking(move||retire_removed(&st,&live)).await,Ok(Ok(()))){prior=Some(destinations);}
        }
        if configs.is_empty(){tokio::time::sleep(Duration::from_secs(2)).await;continue}
        let st=store.clone();
        let n=configs.len();
        let ordered=(0..n).map(|i|configs[(cursor+i)%n].destination.clone()).collect::<Vec<_>>();
        let event=tokio::task::spawn_blocking(move||->Result<Option<(String,Event)>>{
            for dest in ordered{if let Some(e)=due(&st,&dest,chrono::Utc::now().timestamp_millis())?{return Ok(Some((dest,e)))}}
            Ok(None)
        }).await;
        let Ok(Ok(Some((dest,e))))=event else{tokio::time::sleep(Duration::from_secs(2)).await;continue};
        cursor=(configs.iter().position(|c|c.destination==dest).unwrap_or(0)+1)%n;
        // Re-read the live owner configuration and active key record immediately
        // before dispatch, including expiry, revocation and exact-chat grants.
        let cfg=self::configs().into_iter().find(|c|c.destination==dest);
        let revoked=cfg.as_ref().is_none_or(|c|!granted(&c.grants,&e.chat));
        let mut delivered=false;
        if let Some(cfg)=cfg.filter(|_|!revoked){
            let body=payload(&e).to_string();
            let ts=chrono::Utc::now().timestamp();
            let sig=signature(&cfg.key,ts,body.as_bytes());
            if let Ok(client)=pinned_client(&cfg.url).await{
            // DNS resolution awaited: check live grant once more before egress.
            if self::configs().into_iter().any(|c|c.destination==dest&&c.url==cfg.url&&c.key==cfg.key&&granted(&c.grants,&e.chat)){
            delivered=client.post(cfg.url.clone()).header("content-type","application/json")
                .header("x-bea-event-id",&e.event_id).header("x-bea-timestamp",ts.to_string())
                .header("x-bea-signature",format!("v1={sig}")).body(body).send().await
                .is_ok_and(|r|r.status().is_success());
            }}
        }
        let st=store.clone();
        let finished=tokio::task::spawn_blocking(move||finish(&st,&e,delivered,revoked,chrono::Utc::now().timestamp_millis())).await;
        // A crash between remote acceptance and commit may replay the same event ID.
        if !matches!(finished,Ok(Ok(()))){tokio::time::sleep(Duration::from_secs(5)).await;}
        else{tokio::time::sleep(Duration::from_millis(100)).await;}
    }
}
fn retire_removed(st:&Store,active:&[String])->Result<()>{
    #[derive(QueryableByName)]struct Dest{#[diesel(sql_type=Text)]destination:String}
    let mut c=st.0.lock()?;
    c.transaction::<_,anyhow::Error,_>(|c|{
        let rows=sql_query("SELECT DISTINCT destination FROM webhook_outbox WHERE state='pending'").load::<Dest>(c)?;
        for row in rows{if !active.contains(&row.destination){
            sql_query("UPDATE webhook_outbox SET state='dead' WHERE destination=? AND state='pending'").bind::<Text,_>(&row.destination).execute(c)?;
            increment(c,"revoked")?;
        }}
        sql_query("DELETE FROM webhook_outbox WHERE state='dead' AND event_id NOT IN (SELECT event_id FROM webhook_outbox WHERE state='dead' ORDER BY created_ms DESC,event_id DESC LIMIT 100)").execute(c)?;
        Ok(())
    })
}
pub(crate) fn integrator_status(st:&Store,id:&str)->Result<Value>{
    let cfg=configs().into_iter().find(|c|c.integrator.as_deref()==Some(id));
    let Some(cfg)=cfg else{return Ok(json!({"configured":false,"pending":0,"dead":0,"delivery_semantics":"at_least_once","scope":"integration"}))};
    let mut c=st.read()?;
    let pending=sql_query("SELECT COUNT(*) AS n FROM webhook_outbox WHERE destination=? AND state='pending'").bind::<Text,_>(&cfg.destination).get_result::<Count>(&mut *c)?.n;
    let dead=sql_query("SELECT COUNT(*) AS n FROM webhook_outbox WHERE destination=? AND state='dead'").bind::<Text,_>(&cfg.destination).get_result::<Count>(&mut *c)?.n;
    Ok(json!({"configured":true,"pending":pending,"dead":dead,"delivery_semantics":"at_least_once","scope":"integration"}))
}
pub fn status(st:&Store)->Result<Value>{
    #[derive(QueryableByName)]struct Counter{#[diesel(sql_type=Text)]name:String,#[diesel(sql_type=BigInt)]n:i64}
    let mut c=st.read()?;
    let pending=sql_query("SELECT COUNT(*) AS n FROM webhook_outbox WHERE state='pending'").get_result::<Count>(&mut *c)?.n;
    let dead=sql_query("SELECT COUNT(*) AS n FROM webhook_outbox WHERE state='dead'").get_result::<Count>(&mut *c)?.n;
    let counts=sql_query("SELECT name,n FROM webhook_counters").load::<Counter>(&mut *c)?;
    let counters=counts.into_iter().map(|row|(row.name,json!(row.n))).collect::<serde_json::Map<String,Value>>();
    Ok(json!({"configured":!configs().is_empty(),"pending":pending,"dead":dead,"counters":counters,"delivery_semantics":"at_least_once"}))
}

#[cfg(test)]mod tests{
    use super::*;
    #[test]fn exact_scope_and_signature(){
        assert!(granted("123@s.whatsapp.net, 456@g.us","123@s.whatsapp.net"));
        assert!(!granted("*","123@s.whatsapp.net"));
        let a=signature("fixture-key",10,b"hello");
        assert_eq!(a.len(),64);
        assert_ne!(a,signature("fixture-key",11,b"hello"));
        assert_ne!(a,signature("fixture-key",10,b"changed"));
        assert_eq!(retry_delay(0),5);assert!(retry_delay(100)<=900);
    }
    #[test]fn outbox_deduplicates_and_retries(){
        let st=Store::open(std::path::Path::new(":memory:")).unwrap();
        {let mut c=st.0.lock().unwrap();enqueue(&mut c,"fixture","chat","msg",1000).unwrap();enqueue(&mut c,"fixture","chat","msg",1000).unwrap();}
        assert_eq!(status(&st).unwrap()["pending"],1);
        let e=due(&st,"fixture",1000).unwrap().unwrap();
        assert!(due(&st,"other",1000).unwrap().is_none());
        let id=e.event_id.clone();
        finish(&st,&e,false,false,1000).unwrap();
        assert!(due(&st,"fixture",5999).unwrap().is_none());
        let e=due(&st,"fixture",6000).unwrap().unwrap();
        assert_eq!(e.event_id,id);assert_eq!(e.attempts,1);
        finish(&st,&e,true,false,6000).unwrap();
        assert_eq!(status(&st).unwrap()["pending"],0);
        assert_eq!(status(&st).unwrap()["counters"]["delivered"],1);
    }
}

#[cfg(test)]mod managed_webhook_tests{use super::*;#[test]fn managed_destination_isolation_and_revocation(){let dir=tempfile::tempdir().unwrap();let now=chrono::Utc::now().timestamp();let a=crate::integrators::admin(dir.path(),&json!({"action":"integrator_create","confirmed":true,"scopes":["messages:read","webhooks:status"],"chats":["123@lid"],"days":1,"daily_limit":100}),now).unwrap();let id=a["id"].as_str().unwrap();let url="https://example.com/hook";let raw=json!([{"id":id,"url":url,"secret":"x".repeat(32),"chats":["123@lid"]}]).to_string();let v=managed_configs(&raw,dir.path(),now);assert_eq!(v.len(),1);assert!(granted(&v[0].grants,"123@lid"));assert!(!granted(&v[0].grants,"456@lid"));let bad=json!([{"id":id,"url":url,"secret":"x".repeat(32),"chats":["456@lid"]}]).to_string();assert!(managed_configs(&bad,dir.path(),now).is_empty());assert_ne!(v[0].destination,managed_destination("1111111111111111",&v[0].url));crate::integrators::admin(dir.path(),&json!({"action":"integrator_revoke","confirmed":true,"id":id}),now).unwrap();assert!(managed_configs(&raw,dir.path(),now).is_empty());}}

#[cfg(test)]mod dashboard_webhook_tests{use super::*;#[test]fn owner_config_lifecycle_and_private_secret(){let dir=tempfile::tempdir().unwrap();let now=chrono::Utc::now().timestamp();let a=crate::integrators::admin(dir.path(),&json!({"action":"integrator_create","confirmed":true,"scopes":["messages:read","webhooks:status"],"chats":["123@lid"],"days":1,"daily_limit":100}),now).unwrap();let id=a["id"].as_str().unwrap();let mut request=json!({"action":"integrator_webhook_save","confirmed":false,"id":id,"url":"https://example.com/hook","chats":["123@lid"]});assert!(admin_inner(dir.path(),&request,now,None).is_err());request["confirmed"]=json!(true);let result=admin_inner(dir.path(),&request,now,None).unwrap();let secret=result["signing_secret"].as_str().unwrap();let listed=admin_inner(dir.path(),&json!({"action":"integrator_webhook_list"}),now,None).unwrap();assert!(!listed.to_string().contains(secret));assert_eq!(listed["items"][0]["active"],true);let raw=raw_managed(dir.path(),None).unwrap();let first=managed_configs(&raw,dir.path(),now)[0].destination.clone();let second=admin_inner(dir.path(),&request,now,None).unwrap();assert_ne!(second["signing_secret"],secret);assert_ne!(managed_configs(&raw_managed(dir.path(),None).unwrap(),dir.path(),now)[0].destination,first);assert_eq!(std::fs::metadata(dir.path().join("webhooks/config.json")).unwrap().mode()&0o777,0o600);admin_inner(dir.path(),&json!({"action":"integrator_webhook_remove","confirmed":true,"id":id}),now,None).unwrap();assert_eq!(raw_managed(dir.path(),Some(&raw)).unwrap(),"[]");}}

#[cfg(test)]mod security_destination_tests{
 use super::*;
 #[test]fn non_public_and_mixed_dns_are_rejected(){
    for ip in ["127.0.0.1","10.0.0.2","100.64.0.1","169.254.169.254","172.16.0.1","192.168.0.1","198.18.0.1","192.0.2.1","::1","::ffff:127.0.0.1","fc00::1","fe80::1","2001:db8::1","2002::1"]{assert!(!public_ip(ip.parse().unwrap()),"{ip}")}
    assert!(public_ip("8.8.8.8".parse().unwrap()));assert!(public_ip("2606:4700::1111".parse().unwrap()));
    assert!(checked_addresses(vec!["8.8.8.8:443".parse().unwrap(),"127.0.0.1:443".parse().unwrap()]).is_err());
    assert!(checked_addresses(vec!["8.8.8.8:443".parse().unwrap()]).is_ok());
    assert!(checked_addresses(vec![]).is_err());
    for u in ["https://127.0.0.1/","https://[::1]/","https://host.railway.internal/","https://localhost/","http://example.com/","https://example.com/?token=x"]{assert!(!valid_destination(&reqwest::Url::parse(u).unwrap()),"{u}")}
    assert!(valid_destination(&reqwest::Url::parse("https://example.com/webhook").unwrap()));
 }
}
