//! Encrypted off-volume snapshots. The S3 bucket never receives plaintext databases.
use crate::backup;
use anyhow::{Context,Result,ensure,bail};
use ring::{aead,hmac,rand::{SecureRandom,SystemRandom}};
use serde_json::{Value,json};
use sha2::{Sha256,Digest};
use std::{path::{Path,PathBuf},fs::{self,OpenOptions},io::Write,os::unix::fs::{OpenOptionsExt,PermissionsExt},time::Duration};

const MAGIC:&[u8]=b"WACOPILOT-ENC1";
const MAX:usize=64*1024*1024;
const FILES:[&str;2]=["copilot-rust.db","whatsapp-rust.db"];
const SLOTS:[&str;2]=["v12/snapshot-a.enc","v12/snapshot-b.enc"];

fn hex(v:&[u8])->String{v.iter().map(|x|format!("{x:02x}")).collect()}
fn hash(v:&[u8])->String{hex(&Sha256::digest(v))}
fn read_key(name:&str)->Result<[u8;32]>{
    let s=std::env::var(name).context("external encryption key missing")?;
    ensure!(s.len()==64&&s.bytes().all(|b|b.is_ascii_hexdigit()),"invalid encryption key");
    let mut k=[0u8;32];for (i,b) in k.iter_mut().enumerate(){*b=u8::from_str_radix(&s[i*2..i*2+2],16)?;}Ok(k)
}
fn key()->Result<[u8;32]>{if std::env::var_os("V12_BACKUP_KEY_V2").is_some(){read_key("V12_BACKUP_KEY_V2")}else{read_key("V12_BACKUP_KEY")}}
fn key_generation()->&'static str{if std::env::var_os("V12_BACKUP_KEY_V2").is_some(){"v2"}else{"v1"}}
fn restore_decrypt(data:Vec<u8>,active:&[u8;32],legacy:Option<&[u8;32]>)->Result<Vec<u8>>{match decrypt(data.clone(),active){Ok(v)=>Ok(v),Err(e)=>match legacy{Some(k)=>decrypt(data,k),None=>Err(e)}}}
fn encrypt(mut plain:Vec<u8>,key:&[u8;32])->Result<Vec<u8>>{
    ensure!(plain.len()<=MAX,"backup size limit");
    let cipher=aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM,key).map_err(|_|anyhow::anyhow!("cipher key"))?);
    let mut nonce=[0u8;12];SystemRandom::new().fill(&mut nonce).map_err(|_|anyhow::anyhow!("nonce generation"))?;
    cipher.seal_in_place_append_tag(aead::Nonce::assume_unique_for_key(nonce),aead::Aad::from(MAGIC),&mut plain).map_err(|_|anyhow::anyhow!("encryption failure"))?;
    let mut out=Vec::with_capacity(MAGIC.len()+12+plain.len());out.extend(MAGIC);out.extend(nonce);out.extend(plain);Ok(out)
}
fn decrypt(mut data:Vec<u8>,key:&[u8;32])->Result<Vec<u8>>{
    ensure!(data.starts_with(MAGIC)&&data.len()>=MAGIC.len()+12+16&&data.len()<=MAX+64,"invalid encrypted archive");
    let nonce:[u8;12]=data[MAGIC.len()..MAGIC.len()+12].try_into()?;
    let mut body=data.split_off(MAGIC.len()+12);
    let cipher=aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM,key).map_err(|_|anyhow::anyhow!("cipher key"))?);
    let len=cipher.open_in_place(aead::Nonce::assume_unique_for_key(nonce),aead::Aad::from(MAGIC),&mut body).map_err(|_|anyhow::anyhow!("backup authentication failed"))?.len();
    body.truncate(len);Ok(body)
}
fn manifest(root:&Path,v:&Value)->Result<Vec<u8>>{
    let snap=v["snapshot"].as_str().context("missing local snapshot")?;
    ensure!(snap.starts_with("snapshot-")&&snap.len()>9&&snap[9..].bytes().all(|b|b.is_ascii_digit()),"snapshot name");
    let meta=json!({"snapshot":snap,"created_at":v["created_at"],"files":v["files"],"format":1});
    let metadata=serde_json::to_vec(&meta)?;
    ensure!(metadata.len()<=16384,"metadata limit");
    let mut out=Vec::new();out.extend((metadata.len()as u32).to_be_bytes());out.extend(metadata);
    for n in FILES{
        let dir=root.join("backups");
        ensure!(fs::symlink_metadata(&dir)?.file_type().is_dir()&&fs::symlink_metadata(dir.join(snap))?.file_type().is_dir(),"invalid snapshot directory");
        let p=dir.join(snap).join(n);
        let file=OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(p)?;
        let metadata=file.metadata()?;let size=metadata.len();
        ensure!(metadata.is_file()&&size<=MAX as u64&&out.len().saturating_add(size as usize).saturating_add(8)<=MAX,"backup size limit");
        use std::io::Read;
        let mut bytes=Vec::new();file.take(size+1).read_to_end(&mut bytes)?;
        ensure!(bytes.len()as u64==size,"snapshot changed");
        let f=v["files"].as_array().context("manifest files")?.iter().find(|f|f["name"]==n).context("manifest file")?;
        ensure!(f["bytes"].as_u64()==Some(size)&&f["sha256"].as_str()==Some(hash(&bytes).as_str()),"snapshot hash mismatch");
        out.extend(size.to_be_bytes());out.extend(bytes);
    }
    Ok(out)
}
fn take<'a>(b:&'a[u8],i:&mut usize,n:usize)->Result<&'a[u8]>{
    let end=i.checked_add(n).context("archive range")?;
    let result=b.get(*i..end).context("truncated archive")?;*i=end;Ok(result)
}
fn unpack(b:&[u8])->Result<(Value,[&[u8];2])>{
    ensure!(b.len()<=MAX,"archive size limit");
    let mut i=0usize;let n=u32::from_be_bytes(take(b,&mut i,4)?.try_into()?)as usize;
    ensure!(n<=16384,"metadata limit");let v:Value=serde_json::from_slice(take(b,&mut i,n)?)?;
    ensure!(v["format"]==1&&v["created_at"].as_str().and_then(|s|chrono::DateTime::parse_from_rfc3339(s).ok()).is_some(),"invalid archive metadata");
    let mut files:[&[u8];2]=[&[],&[]];
    let entries=v["files"].as_array().context("file manifest")?;
    ensure!(entries.len()==2,"invalid file count");
    for (j,name) in FILES.iter().enumerate(){
        let size=u64::from_be_bytes(take(b,&mut i,8)?.try_into()?);
        ensure!(size<=MAX as u64,"file size");
        let data=take(b,&mut i,size as usize)?;
        let f=entries.iter().find(|f|f["name"]==*name).context("file missing")?;
        ensure!(f["bytes"].as_u64()==Some(size)&&f["sha256"].as_str()==Some(hash(data).as_str()),"file hash mismatch");
        files[j]=data;
    }
    ensure!(i==b.len(),"unexpected archive suffix");
    Ok((v,files))
}
fn write_private(p:&Path,data:&[u8])->Result<()>{
    let mut f=OpenOptions::new().create_new(true).write(true).mode(0o600).open(p)?;
    f.write_all(data)?;f.sync_all()?;Ok(())
}
fn restore_archive(b:&[u8],dest:&Path)->Result<Value>{
    let (meta,files)=unpack(b)?;
    fs::create_dir(dest)?;fs::set_permissions(dest,fs::Permissions::from_mode(0o700))?;
    let result=(||->Result<Value>{
        for (i,n) in FILES.iter().enumerate(){let p=dest.join(n);write_private(&p,files[i])?;backup::verify(&p)?;}
        let drill=dest.join("schema-drill.db");fs::copy(dest.join(FILES[0]),&drill)?;
        let restored=crate::store::Store::open(&drill)?;let (messages,chats)=restored.counts()?;let _=restored.v18_cost_status()?;let _=restored.v18_price_status()?;let _=crate::command_engine::extension_status(&restored)?;let _=crate::coordination::list(&restored)?;drop(restored);backup::verify(&drill)?;
        for suffix in ["","-wal","-shm"]{let _=fs::remove_file(dest.join(format!("schema-drill.db{suffix}")));}
        Ok(json!({"snapshot":meta["snapshot"],"created_at":meta["created_at"],"restored_messages":messages,"restored_chats":chats,"application_restore_tested":true,"session_database_integrity_verified":true,"session_connected":false}))
    })();
    if result.is_err(){let _=fs::remove_dir_all(dest);}result
}

struct S3{host:String,region:String,access:String,secret:String,client:reqwest::Client}
fn hmac_bytes(key:&[u8],data:&[u8])->Vec<u8>{hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256,key),data).as_ref().to_vec()}
fn signature(secret:&str,region:&str,date:&str,string_to_sign:&str)->String{
    let k_date=hmac_bytes(format!("AWS4{secret}").as_bytes(),date.as_bytes());
    let k_region=hmac_bytes(&k_date,region.as_bytes());
    let k_service=hmac_bytes(&k_region,b"s3");
    let signing=hmac_bytes(&k_service,b"aws4_request");
    hex(&hmac_bytes(&signing,string_to_sign.as_bytes()))
}
impl S3{
    fn configured()->bool{std::env::var("V12_BACKUP_S3_BUCKET").is_ok()}
    fn new()->Result<Self>{
        let endpoint=std::env::var("V12_BACKUP_S3_ENDPOINT")?;
        ensure!(endpoint.trim_end_matches('/')=="https://t3.storageapi.dev","unexpected S3 endpoint");
        let bucket=std::env::var("V12_BACKUP_S3_BUCKET")?;
        ensure!((3..=63).contains(&bucket.len())&&bucket.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'-'),"invalid bucket");
        let region=std::env::var("V12_BACKUP_S3_REGION")?;
        ensure!(!region.is_empty()&&region.len()<=32&&region.bytes().all(|b|b.is_ascii_lowercase()||b.is_ascii_digit()||b==b'-'),"invalid region");
        let access=std::env::var("V12_BACKUP_S3_ACCESS_KEY")?;
        let secret=std::env::var("V12_BACKUP_S3_SECRET_KEY")?;
        ensure!(!access.is_empty()&&!secret.is_empty()&&access.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_'),"invalid S3 credentials");
        Ok(Self{host:format!("{bucket}.t3.storageapi.dev"),region,access,secret,client:reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(8)).timeout(Duration::from_secs(90)).build()?})
    }
    async fn request(&self,method:&str,slot:usize,body:Vec<u8>)->Result<reqwest::Response>{
        let path=format!("/{}",SLOTS.get(slot).context("invalid backup slot")?);
        let date=chrono::Utc::now();let day=date.format("%Y%m%d").to_string();let stamp=date.format("%Y%m%dT%H%M%SZ").to_string();
        let body_hash=hash(&body);let headers="host;x-amz-content-sha256;x-amz-date";
        let canonical=format!("{method}\n{path}\n\nhost:{}\nx-amz-content-sha256:{body_hash}\nx-amz-date:{stamp}\n\n{headers}\n{body_hash}",self.host);
        let scope=format!("{day}/{}/s3/aws4_request",self.region);
        let signed=format!("AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",hash(canonical.as_bytes()));
        let sig=signature(&self.secret,&self.region,&day,&signed);
        let auth=format!("AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={headers}, Signature={sig}",self.access);
        let req=self.client.request(reqwest::Method::from_bytes(method.as_bytes())?,format!("https://{}{path}",self.host))
            .header("Host",&self.host).header("x-amz-content-sha256",&body_hash).header("x-amz-date",stamp).header("Authorization",auth);
        Ok(if method=="PUT"{req.header("Content-Type","application/octet-stream").body(body).send().await?}else{req.send().await?})
    }
    async fn get(&self,slot:usize)->Result<Option<Vec<u8>>>{
        let mut r=self.request("GET",slot,Vec::new()).await?;
        if r.status()==reqwest::StatusCode::NOT_FOUND{return Ok(None)}
        ensure!(r.status().is_success(),"S3 read failed");
        ensure!(r.content_length().is_none_or(|n|n<=(MAX+64)as u64),"remote size limit");
        let mut out=Vec::new();while let Some(chunk)=r.chunk().await?{ensure!(out.len()+chunk.len()<=MAX+64,"remote size limit");out.extend(chunk);}Ok(Some(out))
    }
}
fn proof(root:&Path)->Option<Value>{
    use std::io::Read;
    let dir=root.join("backups");
    if !fs::symlink_metadata(&dir).ok()?.file_type().is_dir(){return None}
    let file=OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(dir.join("external.json")).ok()?;
    let m=file.metadata().ok()?;
    if !m.is_file()||m.len()>16384{return None}
    let mut raw=Vec::new();file.take(16385).read_to_end(&mut raw).ok()?;
    if raw.len()>16384||raw.len() as u64!=m.len(){return None}
    let v:Value=serde_json::from_slice(&raw).ok()?;
    if v["verified"]!=true||v["application_restore_tested"]!=true||v["slot"].as_u64().is_none_or(|x|x>=2)||v["ciphertext_sha256"].as_str().is_none_or(|x|x.len()!=64||!x.bytes().all(|b|b.is_ascii_hexdigit()))||v["created_at"].as_str().and_then(|x|chrono::DateTime::parse_from_rfc3339(x).ok()).is_none()||v["verified_at"].as_str().and_then(|x|chrono::DateTime::parse_from_rfc3339(x).ok()).is_none(){return None}
    Some(v)
}
pub fn decorate(root:&Path,v:&mut Value){
    v["external_configured"]=json!(S3::configured());
    if let Some(p)=proof(root){
        v["off_volume"]=json!(p["verified"]==true);
        v["external_restore_tested"]=p["application_restore_tested"].clone();
        v["external_snapshot"]=p["snapshot"].clone();v["external_verified_at"]=p["verified_at"].clone();v["external_created_at"]=p["created_at"].clone();
        v["external_matches_local"]=json!(p["snapshot"]==v["snapshot"]);
        v["external_restored_messages"]=p["restored_messages"].clone();
        v["external_key_generation"]=p["key_generation"].clone();
        v["external_active_key_verified"]=json!(p["key_generation"]==key_generation());
    }
}
fn verify_protected(data:&[u8],proof:&Value,active:&[u8;32],legacy:Option<&[u8;32]>)->Result<()>{
    ensure!(proof["ciphertext_sha256"].as_str()==Some(hash(data).as_str()),"protected remote backup changed");
    let plain=restore_decrypt(data.to_vec(),active,legacy)?;
    let (meta,_)=unpack(&plain)?;
    ensure!(meta["snapshot"]==proof["snapshot"]&&meta["created_at"]==proof["created_at"],"protected backup proof mismatch");
    Ok(())
}
static EXTERNAL_SYNC_LOCK:tokio::sync::Mutex<()>=tokio::sync::Mutex::const_new(());
pub async fn sync(root:&Path)->Result<()>{
    let _guard=EXTERNAL_SYNC_LOCK.lock().await;
    if !S3::configured(){return Ok(())}
    let local=backup::status(root)?;
    ensure!(local["verified_copy_present"]==true&&local["application_restore_tested"]==true,"local restore proof required");
    let prior=proof(root);
    let s3=S3::new()?;let k=key()?;
    let legacy=if key_generation()=="v2"{read_key("V12_BACKUP_KEY").ok()}else{None};
    // A cached proof is not evidence that the remote object still exists.
    // Authenticate the protected recovery point before any subsequent write.
    if let Some(p)=prior.as_ref().filter(|p|p["verified"]==true){
        let protected=p["slot"].as_u64().filter(|n|*n<2).context("invalid protected backup slot")? as usize;
        let data=s3.get(protected).await?.context("protected remote backup missing; manual recovery required")?;
        verify_protected(&data,p,&k,legacy.as_ref())?;
        if p["snapshot"]==local["snapshot"]&&p["key_generation"]==key_generation(){return Ok(())}
    }
    // If the local proof is absent, inspect both remote slots before choosing
    // a destination. Never overwrite an unreadable or sole authenticated backup.
    let slot=if let Some(slot)=prior.as_ref().filter(|p|p["verified"]==true).and_then(|p|p["slot"].as_u64()).filter(|n|*n<2){1-slot as usize}else{
        let legacy=if key_generation()=="v2"{read_key("V12_BACKUP_KEY").ok()}else{None};
        let mut stamps=[None,None];
        for i in 0..2{
            if let Some(data)=s3.get(i).await?{
                let plain=restore_decrypt(data,&k,legacy.as_ref())?;
                let (meta,_)=unpack(&plain)?;
                stamps[i]=Some(chrono::DateTime::parse_from_rfc3339(meta["created_at"].as_str().context("missing remote backup timestamp")?)?);
            }
        }
        match (&stamps[0],&stamps[1]){(None,_)=>0,(_,None)=>1,(Some(a),Some(b))=>if a<=b{0}else{1}}
    };
    let packed=manifest(root,&local)?;
    // Read the alternate slot before writing. If a previous PUT succeeded but
    // acknowledgement/verification failed, authenticate and adopt that exact snapshot.
    let remote=s3.get(slot).await?;
    // Never silently overwrite an object whose authenticity cannot be established.
    if let Some(data)=remote.as_ref(){let plain=restore_decrypt(data.clone(),&k,legacy.as_ref())?;let _=unpack(&plain)?;}
    let matching=remote.as_ref().and_then(|v|decrypt(v.clone(),&k).ok()).is_some_and(|plain|plain==packed);
    let (unpacked,digest)=if matching{
        let downloaded=remote.context("remote backup missing")?;
        let digest=hash(&downloaded);(decrypt(downloaded,&k)?,digest)
    }else{
        let sealed=encrypt(packed,&k)?;let digest=hash(&sealed);
        let r=s3.request("PUT",slot,sealed).await?;ensure!(r.status().is_success(),"S3 upload failed");
        let downloaded=s3.get(slot).await?.context("uploaded backup missing")?;
        ensure!(hash(&downloaded)==digest,"uploaded object hash mismatch");
        (decrypt(downloaded,&k)?,digest)
    };
    let dest=std::env::temp_dir().join(format!("v12-external-drill-{:032x}",rand::random::<u128>()));
    let result=restore_archive(&unpacked,&dest);
    let _=fs::remove_dir_all(&dest);
    let mut p=result?;p["verified"]=json!(true);p["slot"]=json!(slot);p["verified_at"]=json!(chrono::Utc::now().to_rfc3339());p["ciphertext_sha256"]=json!(digest);p["encryption"]=json!("AES-256-GCM");p["key_generation"]=json!(key_generation());
    let path=root.join("backups/external.json");let tmp=root.join("backups/external.tmp");
    let _=fs::remove_file(&tmp);write_private(&tmp,&serde_json::to_vec(&p)?)?;fs::rename(tmp,path)?;
    fs::File::open(root.join("backups"))?.sync_all()?;
    println!("v13: encrypted off-volume backup restored and verified");
    Ok(())
}
fn restore_destination(dest:PathBuf)->Result<PathBuf>{
    ensure!(!dest.exists(),"restore destination must not exist");
    let parent=dest.parent().context("restore parent")?.canonicalize()?;
    if let Ok(root)=std::env::var("V12_STATE_DIR"){
        let root=Path::new(&root);
        let canonical=root.canonicalize().unwrap_or_else(|_|root.to_path_buf());
        ensure!(!parent.starts_with(&canonical),"restore outside live state");
    }
    ensure!(!parent.starts_with("/legacy")&&!parent.starts_with("/data/store")&&!parent.starts_with("/data/state")&&!parent.starts_with("/data/voice-auth"),"restore outside legacy state");
    Ok(parent.join(dest.file_name().context("restore destination")?))
}
/// Restore a separately retained encrypted object without contacting S3 or WhatsApp.
pub fn restore_file(source:&Path,dest:PathBuf)->Result<Value>{
    let active=key()?;
    let legacy=if key_generation()=="v2"{read_key("V12_BACKUP_KEY").ok()}else{None};
    restore_file_with_keys(source,dest,&active,legacy.as_ref())
}
fn restore_file_with_keys(source:&Path,dest:PathBuf,active:&[u8;32],legacy:Option<&[u8;32]>)->Result<Value>{
    use std::io::Read;
    let dest=restore_destination(dest)?;
    let f=OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK).open(source)?;
    let meta=f.metadata()?;
    ensure!(meta.is_file()&&meta.len()<=((MAX+64) as u64),"invalid offline archive");
    let mut sealed=Vec::new();
    f.take((MAX+65) as u64).read_to_end(&mut sealed)?;
    ensure!(sealed.len()<=MAX+64&&sealed.len() as u64==meta.len(),"offline archive size changed");
    let plain=restore_decrypt(sealed,active,legacy)?;
    restore_archive(&plain,&dest)
}
type RecoveryCandidate=(chrono::DateTime<chrono::FixedOffset>,usize,Vec<u8>);
fn restore_candidates(mut candidates:Vec<RecoveryCandidate>,dest:&Path)->Result<Value>{
    ensure!(!candidates.is_empty(),"no authenticated external backup");
    candidates.sort_by(|a,b|b.0.cmp(&a.0));
    let mut rejected=0;
    for (_,slot,plain) in candidates{
        match restore_archive(&plain,dest){
            Ok(mut v)=>{v["restored_slot"]=json!(slot);v["newer_candidates_rejected"]=json!(rejected);return Ok(v)}
            Err(_)=>{
                // Never remove or reuse a destination we cannot prove empty.
                ensure!(!dest.exists(),"restore destination unavailable after failed attempt");
                rejected+=1;
            }
        }
    }
    bail!("no authenticated external backup passed application restore")
}
pub async fn restore_latest(dest:PathBuf)->Result<Value>{
    let dest=restore_destination(dest)?;
    let s3=S3::new()?;let k=key()?;let legacy=if key_generation()=="v2"{read_key("V12_BACKUP_KEY").ok()}else{None};
    let mut candidates=Vec::with_capacity(2);
    for slot in 0..2{
        if let Ok(Some(v))=s3.get(slot).await{
            if let Ok(plain)=restore_decrypt(v,&k,legacy.as_ref()){
                if let Ok((meta,_))=unpack(&plain){
                    if let Some(t)=meta["created_at"].as_str().and_then(|s|chrono::DateTime::parse_from_rfc3339(s).ok()){
                        candidates.push((t,slot,plain));
                    }
                }
            }
        }
    }
    restore_candidates(candidates,&dest)
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn cipher_tamper_and_wrong_key(){
        let k=[7u8;32];let data=encrypt(b"fixture".to_vec(),&k).unwrap();
        assert_eq!(decrypt(data.clone(),&k).unwrap(),b"fixture");
        assert!(decrypt(data.clone(),&[8u8;32]).is_err());
        let mut bad=data;let n=bad.len()-1;bad[n]^=1;assert!(decrypt(bad,&k).is_err());
    }
    #[test]fn archive_bounds_and_hash(){
        let files=[b"one".as_slice(),b"two".as_slice()];
        let meta=json!({"format":1,"created_at":"2026-12-01T10:00:00Z","files":FILES.iter().zip(files).map(|(n,b)|json!({"name":n,"bytes":b.len(),"sha256":hash(b)})).collect::<Vec<_>>()});
        let m=serde_json::to_vec(&meta).unwrap();let mut b=Vec::new();b.extend((m.len()as u32).to_be_bytes());b.extend(m);for f in files{b.extend((f.len()as u64).to_be_bytes());b.extend(f);}
        assert_eq!(unpack(&b).unwrap().1,files);b.push(0);assert!(unpack(&b).is_err());
    }
}

#[cfg(test)]mod rotation_tests{use super::*;#[test]fn previous_key_remains_recoverable(){let a=[1;32];let b=[2;32];let sealed=encrypt(b"old".to_vec(),&a).unwrap();assert_eq!(restore_decrypt(sealed.clone(),&b,Some(&a)).unwrap(),b"old");assert!(restore_decrypt(sealed,&b,None).is_err());}}

#[cfg(test)]
mod protected_slot_tests{
    use super::*;
    #[test]
    fn protected_slot_rejects_tamper_and_mismatched_proof(){
        let files=[b"one".as_slice(),b"two".as_slice()];
        let meta=json!({"snapshot":"snapshot-123","format":1,"created_at":"2026-12-01T10:00:00Z","files":FILES.iter().zip(files).map(|(n,b)|json!({"name":n,"bytes":b.len(),"sha256":hash(b)})).collect::<Vec<_>>()});
        let m=serde_json::to_vec(&meta).unwrap();
        let mut b=Vec::new();b.extend((m.len() as u32).to_be_bytes());b.extend(m);
        for f in files{b.extend((f.len() as u64).to_be_bytes());b.extend(f);}
        let key=[3u8;32];let sealed=encrypt(b,&key).unwrap();
        let mut proof=json!({"ciphertext_sha256":hash(&sealed),"snapshot":meta["snapshot"],"created_at":meta["created_at"]});
        assert!(verify_protected(&sealed,&proof,&key,None).is_ok());
        let mut corrupt=sealed.clone();let last=corrupt.len()-1;corrupt[last]^=1;
        assert!(verify_protected(&corrupt,&proof,&key,None).is_err());
        proof["snapshot"]=json!("snapshot-456");
        assert!(verify_protected(&sealed,&proof,&key,None).is_err());
        assert!(verify_protected(&sealed,&proof,&[4u8;32],None).is_err());
    }
}

#[cfg(test)]
mod independent_restore_tests{
    use super::*;
    use diesel::{Connection,RunQueryDsl,SqliteConnection,sql_query};
    #[test]
    fn encrypted_offline_restore_works_without_s3_and_rejects_tamper(){
        let root=tempfile::tempdir().unwrap();
        for n in FILES{
            let mut c=SqliteConnection::establish(root.path().join(n).to_str().unwrap()).unwrap();
            sql_query("CREATE TABLE fixture(id INTEGER)").execute(&mut c).unwrap();
        }
        let v=backup::create(root.path()).unwrap();
        let k=[9u8;32];
        let packed=manifest(root.path(),&v).unwrap();
        let sealed=encrypt(packed,&k).unwrap();
        let src=root.path().join("archive.enc");
        fs::write(&src,&sealed).unwrap();
        let dest=root.path().join("restore");
        let out=restore_file_with_keys(&src,dest.clone(),&k,None).unwrap();
        assert_eq!(out["application_restore_tested"],true);
        assert_eq!(out["session_connected"],false);
        for n in FILES{backup::verify(&dest.join(n)).unwrap();}
        assert!(restore_file_with_keys(&src,dest,&k,None).is_err());
        let wrong=root.path().join("wrong");
        assert!(restore_file_with_keys(&src,wrong.clone(),&[8u8;32],None).is_err());
        assert!(!wrong.exists());
        let mut tampered=sealed;let last=tampered.len()-1;tampered[last]^=1;
        fs::write(&src,tampered).unwrap();
        let bad=root.path().join("bad");
        assert!(restore_file_with_keys(&src,bad.clone(),&k,None).is_err());
        assert!(!bad.exists());
    }
}

#[cfg(test)]mod restore_fallback_tests{
    use super::*;
    use diesel::{Connection,RunQueryDsl,SqliteConnection,sql_query};
    #[test]fn newest_authenticated_but_unusable_archive_falls_back_to_older(){
        let root=tempfile::tempdir().unwrap();
        for n in FILES{let mut c=SqliteConnection::establish(root.path().join(n).to_str().unwrap()).unwrap();sql_query("CREATE TABLE fixture(id INTEGER)").execute(&mut c).unwrap();}
        let v=backup::create(root.path()).unwrap();
        let good=manifest(root.path(),&v).unwrap();
        let bad_files=[b"not a database".as_slice(),b"not a database".as_slice()];
        let meta=json!({"snapshot":"snapshot-999","format":1,"created_at":"2099-12-01T10:00:00Z","files":FILES.iter().zip(bad_files).map(|(n,b)|json!({"name":n,"bytes":b.len(),"sha256":hash(b)})).collect::<Vec<_>>()});
        let metadata=serde_json::to_vec(&meta).unwrap();let mut bad=Vec::new();bad.extend((metadata.len() as u32).to_be_bytes());bad.extend(metadata);
        for b in bad_files{bad.extend((b.len() as u64).to_be_bytes());bad.extend(b);}
        assert!(unpack(&bad).is_ok());
        let newer=chrono::DateTime::parse_from_rfc3339(meta["created_at"].as_str().unwrap()).unwrap();
        let older=chrono::DateTime::parse_from_rfc3339(v["created_at"].as_str().unwrap()).unwrap();
        let dest=root.path().join("restore");
        let result=restore_candidates(vec![(older,0,good),(newer,1,bad)],&dest).unwrap();
        assert_eq!(result["restored_slot"],0);assert_eq!(result["newer_candidates_rejected"],1);assert_eq!(result["application_restore_tested"],true);
    }
    #[test]fn malformed_or_special_file_proof_is_not_trusted(){
        let root=tempfile::tempdir().unwrap();let dir=root.path().join("backups");fs::create_dir(&dir).unwrap();
        let p=dir.join("external.json");fs::write(&p,vec![b'x';16385]).unwrap();assert!(proof(root.path()).is_none());fs::remove_file(&p).unwrap();
        fs::write(root.path().join("fixture"),b"{}").unwrap();std::os::unix::fs::symlink(root.path().join("fixture"),&p).unwrap();assert!(proof(root.path()).is_none());
    }
}
